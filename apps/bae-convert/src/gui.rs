//! Native dark desktop GUI for `bae-convert` (winit + bae-gpu + egui + rfd).
//!
//! Supports drag-and-drop of project files and folders, batch conversion between
//! `.bae`/`.baez` and `.aep` (AE 26/25/24/23) / `.jsx` (CC 2018–2026) / `.bae` /
//! `.baez` / `.bae-interchange.json`, preflight compatibility inspection, and
//! one-click reveal of converted outputs.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use bae_gpu::{
    GpuContext, GpuContextDescriptor, PresentModePreference, SurfaceOptions, WindowSurface, wgpu,
};
use egui::{Color32, RichText, Stroke, Vec2};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::{Window, WindowAttributes, WindowId};

use crate::engine::{
    self, AeVersion, ConvertOptions, ConvertResult, InputKind, InspectReport, TargetFormat,
    convert_one, detect_input_kind, discover_inputs, inspect_project,
};

/// Launch the desktop GUI, optionally pre-populating the queue with `initial_paths`.
pub fn run(initial_paths: Vec<PathBuf>) -> anyhow::Result<()> {
    engine::init_runtime();
    // Warm up system UI fonts concurrently with window & GPU creation.
    bae_ui::theme::prefetch_system_ui_fonts();

    let event_loop = EventLoop::<UserWake>::with_user_event().build()?;
    event_loop.set_control_flow(ControlFlow::Wait);
    let proxy = event_loop.create_proxy();
    let mut app = ConverterApp::new(proxy, initial_paths);
    event_loop.run_app(&mut app)?;
    Ok(())
}

#[derive(Debug, Clone, Copy)]
struct UserWake;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TargetKind {
    Aep,
    Jsx,
    Bae,
    Baez,
    Interchange,
}

#[derive(Clone, Debug)]
enum ItemState {
    Pending,
    Running(&'static str),
    Inspected(InspectReport),
    Converted(ConvertResult),
    Failed(String),
}

struct QueueItem {
    path: PathBuf,
    kind: InputKind,
    state: ItemState,
}

enum WorkerEvent {
    Started {
        index: usize,
        action: &'static str,
    },
    Inspected {
        index: usize,
        result: Result<InspectReport, String>,
    },
    Converted {
        index: usize,
        result: Result<ConvertResult, String>,
    },
    Finished,
}

struct GpuWindow {
    window: Arc<Window>,
    gpu: Arc<GpuContext>,
    surface: WindowSurface,
    egui_ctx: egui::Context,
    egui_state: egui_winit::State,
    renderer: egui_wgpu::Renderer,
}

impl GpuWindow {
    fn new(event_loop: &ActiveEventLoop) -> anyhow::Result<Self> {
        let attrs = WindowAttributes::default()
            .with_title("BAE ↔ AEP 工程转换器")
            .with_inner_size(LogicalSize::new(1020.0, 680.0))
            .with_min_inner_size(LogicalSize::new(780.0, 520.0));
        let window = Arc::new(event_loop.create_window(attrs)?);
        let desc = GpuContextDescriptor {
            label: "bae-convert",
            ..GpuContextDescriptor::default()
        }
        .with_env();
        let (gpu, raw_surface) = GpuContext::new_with_surface(desc, window.clone())?;
        let size = window.inner_size();
        let options = SurfaceOptions {
            present_mode: PresentModePreference::LowLatency,
            ..SurfaceOptions::default()
        };
        let surface = WindowSurface::new(&gpu, raw_surface, size.width, size.height, options)?;
        let egui_ctx = egui::Context::default();
        bae_ui::theme::apply(&egui_ctx);

        let egui_state = egui_winit::State::new(
            egui_ctx.clone(),
            egui::ViewportId::ROOT,
            &*window,
            Some(window.scale_factor() as f32),
            window.theme(),
            Some(gpu.limits().max_texture_dimension_2d as usize),
        );
        let renderer = egui_wgpu::Renderer::new(
            gpu.device(),
            surface.format(),
            egui_wgpu::RendererOptions {
                msaa_samples: 1,
                depth_stencil_format: None,
                dithering: true,
                predictable_texture_filtering: false,
            },
        );
        Ok(Self {
            window,
            gpu,
            surface,
            egui_ctx,
            egui_state,
            renderer,
        })
    }

    fn resize(&mut self, width: u32, height: u32) {
        self.surface.resize(width, height);
    }

    fn paint(&mut self, mut draw_ui: impl FnMut(&mut egui::Ui)) {
        let (width, height) = self.surface.size();
        if width == 0 || height == 0 {
            return;
        }
        let Ok(Some(frame)) = self.surface.acquire() else {
            return;
        };

        let raw_input = self.egui_state.take_egui_input(&self.window);
        let mut full_output = self.egui_ctx.run_ui(raw_input, |ui| {
            draw_ui(ui);
        });
        self.egui_state
            .handle_platform_output(&self.window, full_output.platform_output);

        let pixels_per_point = full_output.pixels_per_point;
        let paint_jobs = self
            .egui_ctx
            .tessellate(full_output.shapes, pixels_per_point);
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [width, height],
            pixels_per_point,
        };

        for (id, images) in full_output.textures_delta.set.drain() {
            for image in &images {
                self.renderer
                    .update_texture(self.gpu.device(), self.gpu.queue(), id, image);
            }
        }

        let mut encoder =
            self.gpu
                .device()
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("bae-convert.ui"),
                });
        let mut commands = self.renderer.update_buffers(
            self.gpu.device(),
            self.gpu.queue(),
            &mut encoder,
            &paint_jobs,
            &screen,
        );
        {
            let mut pass = encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("bae-convert.pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: frame.view(),
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: 0.08,
                                g: 0.08,
                                b: 0.09,
                                a: 1.0,
                            }),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                })
                .forget_lifetime();
            self.renderer.render(&mut pass, &paint_jobs, &screen);
        }
        commands.push(encoder.finish());
        self.gpu.queue().submit(commands);
        frame.present();

        for id in full_output.textures_delta.free.drain() {
            self.renderer.free_texture(&id);
        }
    }
}

struct ConverterApp {
    proxy: EventLoopProxy<UserWake>,
    gfx: Option<GpuWindow>,
    items: Vec<QueueItem>,
    selected: Option<usize>,
    hovering_drop: bool,
    target_kind: TargetKind,
    ae_version: AeVersion,
    output_dir: Option<PathBuf>,
    extract_assets: bool,
    overwrite: bool,
    strict: bool,
    write_report: bool,
    used_only: bool,
    embed_fonts: bool,
    busy: bool,
    progress: (usize, usize),
    status_line: String,
    rx: Option<Receiver<WorkerEvent>>,
}

impl ConverterApp {
    fn new(proxy: EventLoopProxy<UserWake>, initial_paths: Vec<PathBuf>) -> Self {
        let mut app = Self {
            proxy,
            gfx: None,
            items: Vec::new(),
            selected: None,
            hovering_drop: false,
            target_kind: TargetKind::Aep,
            ae_version: AeVersion::V26,
            output_dir: None,
            extract_assets: true,
            overwrite: false,
            strict: false,
            write_report: false,
            used_only: false,
            embed_fonts: false,
            busy: false,
            progress: (0, 0),
            status_line: "将 .bae / .baez / .aep / .mogrt 工程拖入窗口，或点击上方按钮添加。"
                .to_owned(),
            rx: None,
        };
        if !initial_paths.is_empty() {
            app.add_paths(&initial_paths);
        }
        app
    }

    fn current_target(&self) -> TargetFormat {
        match self.target_kind {
            TargetKind::Aep => TargetFormat::Aep(self.ae_version),
            TargetKind::Jsx => TargetFormat::Jsx,
            TargetKind::Bae => TargetFormat::Bae,
            TargetKind::Baez => TargetFormat::Baez,
            TargetKind::Interchange => TargetFormat::Interchange,
        }
    }

    fn add_paths(&mut self, paths: &[PathBuf]) {
        match discover_inputs(paths) {
            Ok(found) => {
                let mut added = 0usize;
                for path in found {
                    if self.items.iter().any(|it| it.path == path) {
                        continue;
                    }
                    if let Some(kind) = detect_input_kind(&path) {
                        self.items.push(QueueItem {
                            path,
                            kind,
                            state: ItemState::Pending,
                        });
                        added += 1;
                    }
                }
                if self.selected.is_none() && !self.items.is_empty() {
                    self.selected = Some(0);
                }
                if added > 0 {
                    // Auto-pick a sensible default direction when adding the very first batch.
                    if self.items.len() == added {
                        let all_ae = self.items.iter().all(|i| !i.kind.is_bae_family());
                        if all_ae {
                            self.target_kind = TargetKind::Bae;
                        } else {
                            self.target_kind = TargetKind::Aep;
                        }
                    }
                    self.status_line =
                        format!("已加入 {added} 个工程，队列共 {} 项。", self.items.len());
                } else {
                    self.status_line = "未发现新的可转换工程（或已在队列中）。".to_owned();
                }
            }
            Err(err) => {
                self.status_line = format!("添加失败：{err}");
            }
        }
    }

    fn start_inspect(&mut self) {
        if self.busy || self.items.is_empty() {
            return;
        }
        let targets: Vec<(usize, PathBuf)> = self
            .items
            .iter()
            .enumerate()
            .map(|(i, it)| (i, it.path.clone()))
            .collect();
        let ae_ver = self.ae_version;
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.busy = true;
        self.progress = (0, targets.len());
        self.status_line = format!("正在预检 {} 个工程的兼容性...", targets.len());
        let proxy = self.proxy.clone();
        thread::spawn(move || {
            for (index, path) in targets {
                send_event(
                    &tx,
                    &proxy,
                    WorkerEvent::Started {
                        index,
                        action: "预检中",
                    },
                );
                let result = inspect_project(&path, ae_ver).map_err(|e| format!("{e:#}"));
                send_event(&tx, &proxy, WorkerEvent::Inspected { index, result });
            }
            send_event(&tx, &proxy, WorkerEvent::Finished);
        });
    }

    fn start_convert(&mut self) {
        if self.busy || self.items.is_empty() {
            return;
        }
        let targets: Vec<(usize, PathBuf)> = self
            .items
            .iter()
            .enumerate()
            .map(|(i, it)| (i, it.path.clone()))
            .collect();
        let options = ConvertOptions {
            target: Some(self.current_target()),
            output: self.output_dir.clone(),
            overwrite: self.overwrite,
            strict: self.strict,
            extract_assets: self.extract_assets,
            used_only: self.used_only,
            embed_fonts: self.embed_fonts,
            write_report: self.write_report,
        };
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.busy = true;
        self.progress = (0, targets.len());
        self.status_line = format!(
            "正在转换为 {}（共 {} 项）...",
            self.current_target().label_zh(),
            targets.len()
        );
        let proxy = self.proxy.clone();
        thread::spawn(move || {
            for (index, path) in targets {
                send_event(
                    &tx,
                    &proxy,
                    WorkerEvent::Started {
                        index,
                        action: "转换中",
                    },
                );
                let result = convert_one(&path, &options).map_err(|e| format!("{e:#}"));
                send_event(&tx, &proxy, WorkerEvent::Converted { index, result });
            }
            send_event(&tx, &proxy, WorkerEvent::Finished);
        });
    }

    fn drain_worker(&mut self) {
        let mut finished = false;
        if let Some(rx) = &self.rx {
            while let Ok(ev) = rx.try_recv() {
                match ev {
                    WorkerEvent::Started { index, action } => {
                        if let Some(item) = self.items.get_mut(index) {
                            item.state = ItemState::Running(action);
                        }
                    }
                    WorkerEvent::Inspected { index, result } => {
                        self.progress.0 += 1;
                        if let Some(item) = self.items.get_mut(index) {
                            item.state = match result {
                                Ok(report) => ItemState::Inspected(report),
                                Err(err) => ItemState::Failed(err),
                            };
                        }
                    }
                    WorkerEvent::Converted { index, result } => {
                        self.progress.0 += 1;
                        if let Some(item) = self.items.get_mut(index) {
                            item.state = match result {
                                Ok(ok) => ItemState::Converted(ok),
                                Err(err) => ItemState::Failed(err),
                            };
                        }
                    }
                    WorkerEvent::Finished => {
                        finished = true;
                    }
                }
            }
        }
        if finished {
            self.busy = false;
            self.rx = None;
            let ok = self
                .items
                .iter()
                .filter(|i| matches!(i.state, ItemState::Converted(_) | ItemState::Inspected(_)))
                .count();
            let err = self
                .items
                .iter()
                .filter(|i| matches!(i.state, ItemState::Failed(_)))
                .count();
            self.status_line = if err == 0 {
                format!("处理完成：共 {ok} 项成功。点击左侧条目可查看完整报告与输出路径。")
            } else {
                format!("处理结束：{ok} 项成功，{err} 项失败。点击左侧条目查看详情。")
            };
        }
    }

    fn draw_ui(&mut self, ui: &mut egui::Ui) {
        self.drain_worker();

        // Top header bar.
        egui::Panel::top("header")
            .frame(
                egui::Frame::new()
                    .fill(Color32::from_rgb(0x1e, 0x22, 0x27))
                    .inner_margin(egui::Margin::symmetric(16, 12))
                    .stroke(Stroke::new(1.0, Color32::from_rgb(0x2e, 0x33, 0x3a))),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new("BAE ↔ AEP 工程双向转换器")
                                .size(18.0)
                                .strong()
                                .color(Color32::from_rgb(0xea, 0xee, 0xf5)),
                        );
                        ui.label(
                            RichText::new(
                                "支持 .bae / .baez 直接转出 AE 2026–2020 原生 .aep 或全版本 .jsx 脚本，以及 .aep / .mogrt 转为 BAE",
                            )
                            .size(12.0)
                            .color(Color32::from_rgb(0x9a, 0xa2, 0xad)),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("v{}", env!("CARGO_PKG_VERSION")))
                                .size(12.0)
                                .color(Color32::from_rgb(0x7c, 0x85, 0x91)),
                        );
                    });
                });
            });

        // Bottom status & progress bar.
        egui::Panel::bottom("status")
            .frame(
                egui::Frame::new()
                    .fill(Color32::from_rgb(0x17, 0x19, 0x1c))
                    .inner_margin(egui::Margin::symmetric(16, 8))
                    .stroke(Stroke::new(1.0, Color32::from_rgb(0x2a, 0x2d, 0x33))),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(&self.status_line)
                            .size(12.0)
                            .color(Color32::from_rgb(0xc8, 0xd0, 0xda)),
                    );
                    if self.busy && self.progress.1 > 0 {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let frac = self.progress.0 as f32 / self.progress.1 as f32;
                            ui.add(
                                egui::ProgressBar::new(frac)
                                    .desired_width(180.0)
                                    .text(format!("{}/{}", self.progress.0, self.progress.1)),
                            );
                        });
                    }
                });
            });

        // Left side: drag-and-drop & project queue.
        egui::Panel::left("queue_panel")
            .default_size(390.0)
            .min_size(300.0)
            .frame(
                egui::Frame::new()
                    .fill(Color32::from_rgb(0x1a, 0x1c, 0x20))
                    .inner_margin(egui::Margin::same(14)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("待处理队列（{}）", self.items.len()))
                            .size(14.0)
                            .strong(),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let clear_btn = ui.add_enabled(
                            !self.busy && !self.items.is_empty(),
                            egui::Button::new("清空"),
                        );
                        if clear_btn.clicked() {
                            self.items.clear();
                            self.selected = None;
                            self.status_line = "队列已清空。".to_owned();
                        }
                        if ui
                            .add_enabled(!self.busy, egui::Button::new("+ 文件夹"))
                            .clicked()
                            && let Some(dir) = rfd::FileDialog::new().pick_folder()
                        {
                            self.add_paths(&[dir]);
                        }
                        if ui
                            .add_enabled(!self.busy, egui::Button::new("+ 添加工程"))
                            .clicked()
                            && let Some(files) = rfd::FileDialog::new()
                                .add_filter(
                                    "BAE / AE 工程",
                                    &["bae", "baez", "aep", "mogrt", "json"],
                                )
                                .pick_files()
                        {
                            self.add_paths(&files);
                        }
                    });
                });

                ui.add_space(8.0);

                // Drop target banner.
                let drop_fill = if self.hovering_drop {
                    Color32::from_rgb(0x1f, 0x35, 0x52)
                } else {
                    Color32::from_rgb(0x14, 0x16, 0x19)
                };
                let drop_stroke = if self.hovering_drop {
                    Stroke::new(1.5, Color32::from_rgb(0x45, 0x99, 0xf7))
                } else {
                    Stroke::new(1.0, Color32::from_rgb(0x32, 0x37, 0x40))
                };
                egui::Frame::new()
                    .fill(drop_fill)
                    .stroke(drop_stroke)
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.vertical_centered(|ui| {
                            let label = if self.hovering_drop {
                                "松开鼠标即可加入转换队列"
                            } else {
                                "把 .bae / .baez / .aep / .mogrt 文件或文件夹拖到这里"
                            };
                            ui.label(RichText::new(label).size(12.5).color(
                                if self.hovering_drop {
                                    Color32::from_rgb(0x90, 0xc8, 0xff)
                                } else {
                                    Color32::from_rgb(0x8c, 0x95, 0xa3)
                                },
                            ));
                        });
                    });

                ui.add_space(10.0);

                // Queue list.
                let mut remove_idx = None;
                egui::ScrollArea::vertical()
                    .id_salt("queue_scroll")
                    .show(ui, |ui| {
                        if self.items.is_empty() {
                            ui.add_space(40.0);
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    RichText::new("暂无工程文件")
                                        .size(14.0)
                                        .color(Color32::from_rgb(0x6e, 0x76, 0x82)),
                                );
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new(
                                        "支持批量拖入整个文件夹，自动识别全部 BAE 与 AE 工程",
                                    )
                                    .size(12.0)
                                    .color(Color32::from_rgb(0x5c, 0x63, 0x6e)),
                                );
                            });
                            return;
                        }

                        for (idx, item) in self.items.iter().enumerate() {
                            let selected = self.selected == Some(idx);
                            let bg = if selected {
                                Color32::from_rgb(0x27, 0x35, 0x49)
                            } else {
                                Color32::from_rgb(0x20, 0x23, 0x28)
                            };
                            let border = if selected {
                                Stroke::new(1.0, Color32::from_rgb(0x40, 0x96, 0xf3))
                            } else {
                                Stroke::new(1.0, Color32::from_rgb(0x2c, 0x30, 0x38))
                            };
                            let resp = egui::Frame::new()
                                .fill(bg)
                                .stroke(border)
                                .corner_radius(5.0)
                                .inner_margin(egui::Margin::symmetric(10, 8))
                                .show(ui, |ui| {
                                    ui.set_min_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        let name = item
                                            .path
                                            .file_name()
                                            .map(|n| n.to_string_lossy().into_owned())
                                            .unwrap_or_else(|| item.path.display().to_string());
                                        ui.label(
                                            RichText::new(name)
                                                .strong()
                                                .size(13.0)
                                                .color(Color32::from_rgb(0xe6, 0xeb, 0xf2)),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if !self.busy
                                                    && ui
                                                        .small_button("×")
                                                        .on_hover_text("从队列移除")
                                                        .clicked()
                                                {
                                                    remove_idx = Some(idx);
                                                }
                                                let (tag, color) = badge_of(&item.state);
                                                ui.label(
                                                    RichText::new(tag).size(11.5).color(color),
                                                );
                                            },
                                        );
                                    });
                                    ui.label(
                                        RichText::new(format!(
                                            "{}  ·  {}",
                                            item.kind.label_zh(),
                                            item.path
                                                .parent()
                                                .map(|p| p.display().to_string())
                                                .unwrap_or_default()
                                        ))
                                        .size(11.0)
                                        .color(Color32::from_rgb(0x88, 0x91, 0x9e)),
                                    );
                                })
                                .response
                                .interact(egui::Sense::click());
                            if resp.clicked() {
                                self.selected = Some(idx);
                            }
                            ui.add_space(6.0);
                        }
                    });
                if let Some(idx) = remove_idx {
                    self.items.remove(idx);
                    self.selected = if self.items.is_empty() {
                        None
                    } else {
                        Some(idx.min(self.items.len() - 1))
                    };
                }
            });

        // Right main panel: settings, actions, and report viewer.
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(Color32::from_rgb(0x16, 0x18, 0x1b))
                    .inner_margin(egui::Margin::same(16)),
            )
            .show(ui, |ui| {
                // Target format section.
                ui.label(RichText::new("1. 选择转换目标").size(14.0).strong());
                ui.add_space(6.0);

                egui::Frame::new()
                    .fill(Color32::from_rgb(0x1d, 0x20, 0x25))
                    .stroke(Stroke::new(1.0, Color32::from_rgb(0x2d, 0x31, 0x39)))
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin::same(12))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.add_enabled_ui(!self.busy, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.selectable_value(
                                    &mut self.target_kind,
                                    TargetKind::Aep,
                                    "After Effects 工程 (.aep)",
                                );
                                ui.selectable_value(
                                    &mut self.target_kind,
                                    TargetKind::Jsx,
                                    "AE 全版本脚本 (.jsx · CC 2018+)",
                                );
                                ui.selectable_value(
                                    &mut self.target_kind,
                                    TargetKind::Bae,
                                    "BAE 单文件 (.bae)",
                                );
                                ui.selectable_value(
                                    &mut self.target_kind,
                                    TargetKind::Baez,
                                    "BAE 素材包 (.baez)",
                                );
                                ui.selectable_value(
                                    &mut self.target_kind,
                                    TargetKind::Interchange,
                                    "交换 JSON",
                                );
                            });

                            if self.target_kind == TargetKind::Aep {
                                ui.add_space(8.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new("目标 AE 版本：")
                                            .size(12.5)
                                            .color(Color32::from_rgb(0xb0, 0xb8, 0xc4)),
                                    );
                                    for ver in AeVersion::ALL {
                                        ui.selectable_value(
                                            &mut self.ae_version,
                                            ver,
                                            ver.label_zh(),
                                        );
                                    }
                                });
                                ui.label(
                                    RichText::new(
                                        "提示：AE 2020 – 2026 均可直接导出原生 .aep 双击打开；若目标为更早版本（CC 2018 / 2019），请切换为「AE 全版本脚本 (.jsx)」。",
                                    )
                                    .size(11.5)
                                    .color(Color32::from_rgb(0x88, 0x92, 0xa0)),
                                );
                            } else if self.target_kind == TargetKind::Jsx {
                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new(
                                        "生成单文件 ExtendScript 重建脚本，兼容 AE CC 2018 – 2026。在 AE 中执行「文件 ▸ 脚本 ▸ 运行脚本文件...」即可一步重建工程。",
                                    )
                                    .size(11.5)
                                    .color(Color32::from_rgb(0x88, 0x92, 0xa0)),
                                );
                            }
                        });
                    });

                ui.add_space(12.0);
                ui.label(RichText::new("2. 输出与素材选项").size(14.0).strong());
                ui.add_space(6.0);

                egui::Frame::new()
                    .fill(Color32::from_rgb(0x1d, 0x20, 0x25))
                    .stroke(Stroke::new(1.0, Color32::from_rgb(0x2d, 0x31, 0x39)))
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin::same(12))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.add_enabled_ui(!self.busy, |ui| {
                            ui.horizontal(|ui| {
                                ui.label("输出目录：");
                                let dir_text = self
                                    .output_dir
                                    .as_ref()
                                    .map(|p| p.display().to_string())
                                    .unwrap_or_else(|| "与源工程同目录（默认）".to_owned());
                                ui.label(
                                    RichText::new(dir_text)
                                        .color(Color32::from_rgb(0x9b, 0xc4, 0xf5)),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if self.output_dir.is_some()
                                            && ui.button("恢复默认").clicked()
                                        {
                                            self.output_dir = None;
                                        }
                                        if ui.button("选择目录...").clicked()
                                            && let Some(dir) = rfd::FileDialog::new().pick_folder()
                                        {
                                            self.output_dir = Some(dir);
                                        }
                                    },
                                );
                            });

                            ui.add_space(6.0);
                            if matches!(
                                self.target_kind,
                                TargetKind::Aep | TargetKind::Jsx | TargetKind::Interchange
                            ) {
                                ui.checkbox(
                                    &mut self.extract_assets,
                                    "自动解包 .baez 内嵌素材与字体到输出目录旁，并自动重连路径（强烈推荐）",
                                );
                            }
                            ui.horizontal_wrapped(|ui| {
                                ui.checkbox(&mut self.overwrite, "允许覆盖同名文件");
                                ui.checkbox(&mut self.strict, "严格模式（遇不兼容项中止）");
                                ui.checkbox(&mut self.write_report, "同时保存 .convert-report.txt");
                            });
                            if self.target_kind == TargetKind::Baez {
                                ui.horizontal_wrapped(|ui| {
                                    ui.checkbox(&mut self.used_only, "仅打包合成使用到的素材");
                                    ui.checkbox(&mut self.embed_fonts, "打包已授权字体文件");
                                });
                            }
                        });
                    });

                ui.add_space(12.0);

                // Action buttons.
                ui.horizontal(|ui| {
                    let can_run = !self.busy && !self.items.is_empty();
                    let convert_btn = egui::Button::new(
                        RichText::new(if self.busy {
                            "正在处理..."
                        } else {
                            "开始转换"
                        })
                        .size(14.0)
                        .strong()
                        .color(Color32::WHITE),
                    )
                    .fill(if can_run {
                        Color32::from_rgb(0x28, 0x73, 0xd8)
                    } else {
                        Color32::from_rgb(0x30, 0x36, 0x40)
                    })
                    .min_size(Vec2::new(140.0, 34.0));
                    if ui.add_enabled(can_run, convert_btn).clicked() {
                        self.start_convert();
                    }

                    let inspect_btn = egui::Button::new(RichText::new("兼容性预检").size(13.5))
                        .min_size(Vec2::new(120.0, 34.0));
                    if ui.add_enabled(can_run, inspect_btn).clicked() {
                        self.start_inspect();
                    }

                    if let Some(sel) = self.selected.and_then(|i| self.items.get(i))
                        && let ItemState::Converted(res) = &sel.state
                    {
                        let reveal_btn =
                            egui::Button::new("打开输出位置").min_size(Vec2::new(110.0, 34.0));
                        if ui.add(reveal_btn).clicked() {
                            reveal_in_file_manager(&res.output);
                        }
                    }
                });

                ui.add_space(12.0);
                ui.label(RichText::new("3. 预检与转换报告").size(14.0).strong());
                ui.add_space(6.0);

                let report_text = self.selected_report_text();
                egui::Frame::new()
                    .fill(Color32::from_rgb(0x11, 0x13, 0x16))
                    .stroke(Stroke::new(1.0, Color32::from_rgb(0x2a, 0x2f, 0x37)))
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin::same(10))
                    .show(ui, |ui| {
                        ui.set_min_size(ui.available_size());
                        egui::ScrollArea::vertical()
                            .id_salt("report_scroll")
                            .show(ui, |ui| {
                                let mut buf = report_text;
                                ui.add(
                                    egui::TextEdit::multiline(&mut buf)
                                        .desired_width(f32::INFINITY)
                                        .frame(egui::Frame::NONE)
                                        .font(egui::TextStyle::Body)
                                        .interactive(true),
                                );
                            });
                    });
            });
    }

    fn selected_report_text(&self) -> String {
        let Some(item) = self.selected.and_then(|i| self.items.get(i)) else {
            return "添加工程文件后，点击「兼容性预检」可提前查看不支持项和降级详情，点击「开始转换」执行转换。".to_owned();
        };
        match &item.state {
            ItemState::Pending => format!(
                "已就绪：{}\n类型：{}\n\n点击「兼容性预检」扫描兼容情况，或直接点击「开始转换」。",
                item.path.display(),
                item.kind.label_zh()
            ),
            ItemState::Running(action) => {
                format!("正在{action}：{} ...", item.path.display())
            }
            ItemState::Inspected(report) => report.format_zh(),
            ItemState::Converted(res) => res.format_zh(),
            ItemState::Failed(err) => {
                format!("处理失败：{}\n\n原因：\n{err}", item.path.display())
            }
        }
    }
}

fn badge_of(state: &ItemState) -> (&'static str, Color32) {
    match state {
        ItemState::Pending => ("待处理", Color32::from_rgb(0x90, 0x98, 0xa5)),
        ItemState::Running(act) => (act, Color32::from_rgb(0x5d, 0xb0, 0xff)),
        ItemState::Inspected(r) if r.can_write_cleanly => {
            ("可完整转换", Color32::from_rgb(0x4c, 0xc7, 0x74))
        }
        ItemState::Inspected(_) => ("有兼容提醒", Color32::from_rgb(0xe8, 0xb3, 0x45)),
        ItemState::Converted(r) if r.warnings.is_empty() => {
            ("转换完成", Color32::from_rgb(0x4c, 0xc7, 0x74))
        }
        ItemState::Converted(_) => ("完成(含提醒)", Color32::from_rgb(0xe8, 0xb3, 0x45)),
        ItemState::Failed(_) => ("失败", Color32::from_rgb(0xf0, 0x62, 0x65)),
    }
}

fn send_event(tx: &Sender<WorkerEvent>, proxy: &EventLoopProxy<UserWake>, ev: WorkerEvent) {
    let _ = tx.send(ev);
    let _ = proxy.send_event(UserWake);
}

fn reveal_in_file_manager(path: &Path) {
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer")
            .arg(format!("/select,{}", path.display()))
            .spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open")
            .arg("-R")
            .arg(path)
            .spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(parent) = path.parent() {
            let _ = std::process::Command::new("xdg-open").arg(parent).spawn();
        }
    }
}

impl ApplicationHandler<UserWake> for ConverterApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gfx.is_some() {
            return;
        }
        match GpuWindow::new(event_loop) {
            Ok(gfx) => {
                gfx.window.request_redraw();
                self.gfx = Some(gfx);
            }
            Err(err) => {
                eprintln!("无法初始化图形窗口：{err:#}");
                event_loop.exit();
            }
        }
    }

    fn user_event(&mut self, _event_loop: &ActiveEventLoop, _event: UserWake) {
        if let Some(gfx) = &self.gfx {
            gfx.window.request_redraw();
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        let Some(gfx) = &mut self.gfx else {
            return;
        };
        let response = gfx.egui_state.on_window_event(&gfx.window, &event);
        if response.repaint {
            gfx.window.request_redraw();
        }
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                gfx.resize(size.width, size.height);
                gfx.window.request_redraw();
            }
            WindowEvent::HoveredFile(_) => {
                self.hovering_drop = true;
                gfx.window.request_redraw();
            }
            WindowEvent::HoveredFileCancelled => {
                self.hovering_drop = false;
                gfx.window.request_redraw();
            }
            WindowEvent::DroppedFile(path) => {
                self.hovering_drop = false;
                if !self.busy {
                    self.add_paths(&[path]);
                }
                if let Some(gfx) = &self.gfx {
                    gfx.window.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => {
                let mut gfx = self.gfx.take().expect("window exists");
                gfx.paint(|ui| self.draw_ui(ui));
                self.gfx = Some(gfx);
            }
            _ => {}
        }
    }
}
