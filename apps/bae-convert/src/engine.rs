//! Core bidirectional conversion and preflight inspection engine.
//!
//! Supported inputs:
//! - `.bae` single-file project, legacy `.bae/` folder, or `project.json` inside one
//! - `.baez` self-contained packaged project (embedded assets & fonts)
//! - `.aep` After Effects binary project (AE 15.0 through AE 26.x)
//! - `.mogrt` Motion Graphics template (unpacked automatically)
//! - `.bae-interchange.json` interchange document
//!
//! Supported outputs:
//! - `.aep` native After Effects binary project (`26.x`, `25.x`, `24.x`, `23.x`)
//! - `.jsx` self-contained ExtendScript rebuild script (AE CC 2018 – AE 2026)
//! - `.bae-interchange.json` readable interchange document
//! - `.bae` single-file BAE project
//! - `.baez` self-contained packaged BAE project (with assets and optional fonts)

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;
use std::time::Instant;

use anyhow::{Context, bail};
use bae_app::AppBuilder;
use bae_effects::registries::ae_effect_lookup;
use bae_host::aep::{self as host_aep, AeRefused, AepSource, Saving};
use bae_host::files as host_files;
use bae_host::view::ViewState;
use bae_i18n::Lang;
use bae_interop_ae::{ImportReport, Interchange, aep, export, jsx, mogrt};
use bae_model::asset::{is_absolute, to_slash};
use bae_model::{AssetFile, AuthorId, PrimPath, Project};
use bae_package::{
    AssetLocation, AssetLocator, CollectOptions, FontFile, FontFinder, FontPolicy, PackOptions,
    PackSource, PackageReader, WriteOptions, collect::collect, commands::write_asset_file,
    open_project,
};
use serde::{Deserialize, Serialize};

use crate::legacy_aep::{self, LegacyTarget};

/// Target After Effects major release for native `.aep` binary output.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum AeVersion {
    #[default]
    V26,
    V25,
    V24,
    V23,
    V22,
    V21,
    V20,
}

impl AeVersion {
    pub const ALL: [AeVersion; 7] = [
        AeVersion::V26,
        AeVersion::V25,
        AeVersion::V24,
        AeVersion::V23,
        AeVersion::V22,
        AeVersion::V21,
        AeVersion::V20,
    ];

    /// Short CLI token (`26.x`, `25.x`, `24.x`, `23.x`, `22.x`, `21.x`, `20.x`).
    pub fn as_str(self) -> &'static str {
        match self {
            AeVersion::V26 => "26.x",
            AeVersion::V25 => "25.x",
            AeVersion::V24 => "24.x",
            AeVersion::V23 => "23.x",
            AeVersion::V22 => "22.x",
            AeVersion::V21 => "18.x",
            AeVersion::V20 => "17.x",
        }
    }

    /// Friendly Chinese label for UI and reports.
    pub fn label_zh(self) -> &'static str {
        match self {
            AeVersion::V26 => "AE 2026 (26.x)",
            AeVersion::V25 => "AE 2025 (25.x)",
            AeVersion::V24 => "AE 2024 (24.x)",
            AeVersion::V23 => "AE 2023 (23.x)",
            AeVersion::V22 => "AE 2022 (22.x)",
            AeVersion::V21 => "AE 2021 (18.x)",
            AeVersion::V20 => "AE 2020 (17.x)",
        }
    }

    /// Parse `26`/`2026`, `25`/`2025`, `24`/`2024`, `23`/`2023`,
    /// `22`/`2022`, `21`/`2021`/`18`/`18.x`, `20`/`2020`/`17`/`17.x`.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "26" | "26.x" | "2026" | "latest" => Some(AeVersion::V26),
            "25" | "25.x" | "2025" => Some(AeVersion::V25),
            "24" | "24.x" | "2024" => Some(AeVersion::V24),
            "23" | "23.x" | "2023" => Some(AeVersion::V23),
            "22" | "22.x" | "2022" => Some(AeVersion::V22),
            "21" | "21.x" | "2021" | "18" | "18.x" => Some(AeVersion::V21),
            "20" | "20.x" | "2020" | "17" | "17.x" => Some(AeVersion::V20),
            _ => None,
        }
    }

    /// Corresponding `bae_interop_ae::aep::Older` target (`None` for 26.x).
    /// Legacy targets (22/21/20) first downgrade to 23.x, then apply
    /// [`crate::legacy_aep::downgrade_from_v23`].
    pub fn older(self) -> Option<aep::Older> {
        match self {
            AeVersion::V26 => None,
            AeVersion::V25 => Some(aep::Older::V25),
            AeVersion::V24 => Some(aep::Older::V24),
            AeVersion::V23 | AeVersion::V22 | AeVersion::V21 | AeVersion::V20 => {
                Some(aep::Older::V23)
            }
        }
    }

    /// Extra legacy RIFX downgrade step for AE 2022 / 2021 / 2020.
    pub fn legacy(self) -> Option<LegacyTarget> {
        match self {
            AeVersion::V22 => Some(LegacyTarget::V22),
            AeVersion::V21 => Some(LegacyTarget::V21),
            AeVersion::V20 => Some(LegacyTarget::V20),
            _ => None,
        }
    }
}

/// Output format for conversion.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TargetFormat {
    /// Native After Effects binary project (`.aep`).
    Aep(AeVersion),
    /// Self-contained ExtendScript rebuild script (`.jsx`, AE CC 2018 – AE 2026).
    Jsx,
    /// Readable BAE/AE interchange JSON (`.bae-interchange.json`).
    Interchange,
    /// Single-file BAE project (`.bae`).
    Bae,
    /// Self-contained BAE package with embedded assets (`.baez`).
    Baez,
}

impl Default for TargetFormat {
    fn default() -> Self {
        TargetFormat::Aep(AeVersion::V26)
    }
}

impl TargetFormat {
    /// File suffix (without leading dot) appended when deriving default output paths.
    pub fn suffix(self) -> &'static str {
        match self {
            TargetFormat::Aep(_) => "aep",
            TargetFormat::Jsx => "jsx",
            TargetFormat::Interchange => "bae-interchange.json",
            TargetFormat::Bae => "bae",
            TargetFormat::Baez => "baez",
        }
    }

    /// Chinese display label.
    pub fn label_zh(self) -> String {
        match self {
            TargetFormat::Aep(v) => format!("After Effects 工程 (.aep · {})", v.label_zh()),
            TargetFormat::Jsx => "AE 全版本重建脚本 (.jsx · CC 2018–2026)".to_owned(),
            TargetFormat::Interchange => "工程交换 JSON (.bae-interchange.json)".to_owned(),
            TargetFormat::Bae => "BAE 单文件工程 (.bae)".to_owned(),
            TargetFormat::Baez => "BAE 自包含打包工程 (.baez)".to_owned(),
        }
    }
}

/// Detected kind of an input project path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum InputKind {
    BaeFile,
    BaeFolder,
    BaezPackage,
    AepProject,
    MogrtTemplate,
    InterchangeJson,
}

impl InputKind {
    pub fn label_zh(self) -> &'static str {
        match self {
            InputKind::BaeFile => "BAE 单文件工程 (.bae)",
            InputKind::BaeFolder => "BAE 工程目录 (.bae/)",
            InputKind::BaezPackage => "BAE 素材打包工程 (.baez)",
            InputKind::AepProject => "After Effects 工程 (.aep)",
            InputKind::MogrtTemplate => "动态图形模板 (.mogrt)",
            InputKind::InterchangeJson => "BAE 交换文件 (.bae-interchange.json)",
        }
    }

    pub fn is_bae_family(self) -> bool {
        matches!(
            self,
            InputKind::BaeFile | InputKind::BaeFolder | InputKind::BaezPackage
        )
    }
}

/// Options controlling a single or batch conversion.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ConvertOptions {
    /// Target format. When `None`, auto-selects `.aep (26.x)` for BAE inputs
    /// and `.bae` for AE inputs.
    pub target: Option<TargetFormat>,
    /// Explicit output file (single input) or output directory (batch/single).
    pub output: Option<PathBuf>,
    /// Allow overwriting an existing output file.
    pub overwrite: bool,
    /// Strict mode: refuse conversion when any feature cannot be represented in
    /// the target AE version instead of omitting incompatible items.
    pub strict: bool,
    /// When converting `.baez` (or a zip `.bae` containing embedded assets) into
    /// AE formats (`.aep` / `.jsx` / `.bae-interchange.json`), extract embedded
    /// assets and fonts beside the output project and rewrite paths to disk.
    pub extract_assets: bool,
    /// When packing `.baez`, exclude assets unused by any composition.
    pub used_only: bool,
    /// When packing `.baez`, embed licensed fonts into the package.
    pub embed_fonts: bool,
    /// Write a companion `<output>.convert-report.txt` beside the output file.
    pub write_report: bool,
}

impl Default for ConvertOptions {
    fn default() -> Self {
        Self {
            target: Some(TargetFormat::Aep(AeVersion::V26)),
            output: None,
            overwrite: false,
            strict: false,
            extract_assets: true,
            used_only: false,
            embed_fonts: false,
            write_report: false,
        }
    }
}

/// Preflight inspection summary of a project.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct InspectReport {
    pub input: PathBuf,
    pub input_kind: InputKind,
    pub file_bytes: u64,
    pub source_ae_version: Option<String>,
    pub target_ae_version: AeVersion,
    pub comps: usize,
    pub layers: usize,
    pub assets_total: usize,
    pub assets_embedded: usize,
    pub assets_missing: usize,
    pub fonts: Vec<String>,
    pub import_warnings: Vec<String>,
    pub unwritable_items: Vec<String>,
    pub older_version_losses: Vec<String>,
    pub notes: Vec<String>,
    pub can_write_cleanly: bool,
    pub recommendation: String,
}

impl InspectReport {
    /// Format a readable Chinese inspection report for CLI or GUI display.
    pub fn format_zh(&self) -> String {
        let mut lines = Vec::new();
        lines.push(format!("工程文件：{}", self.input.display()));
        lines.push(format!(
            "工程类型：{}（{:.2} MiB）",
            self.input_kind.label_zh(),
            self.file_bytes as f64 / (1024.0 * 1024.0)
        ));
        if let Some(ver) = &self.source_ae_version {
            lines.push(format!("源 AE 版本：AE {ver}"));
        }
        lines.push(format!(
            "工程规模：{} 个合成 / {} 个图层 / {} 个素材（内嵌 {}，缺失 {}）",
            self.comps, self.layers, self.assets_total, self.assets_embedded, self.assets_missing
        ));
        if !self.fonts.is_empty() {
            lines.push(format!(
                "使用字体（{} 种）：{}",
                self.fonts.len(),
                self.fonts.join("、")
            ));
        }
        lines.push(format!(
            "目标兼容评估（{}）：{}",
            self.target_ae_version.label_zh(),
            if self.can_write_cleanly {
                "可直接完整转换"
            } else {
                "存在部分不兼容/需降级项"
            }
        ));
        if !self.import_warnings.is_empty() {
            lines.push(format!("读取提醒（{} 项）：", self.import_warnings.len()));
            for w in &self.import_warnings {
                lines.push(format!("  - {w}"));
            }
        }
        if !self.unwritable_items.is_empty() {
            lines.push(format!(
                "AE 无法直接写入的内容（{} 项，非严格模式下将自动跳过）：",
                self.unwritable_items.len()
            ));
            for item in &self.unwritable_items {
                lines.push(format!("  - {item}"));
            }
        }
        if !self.older_version_losses.is_empty() {
            lines.push(format!(
                "降级至 {} 时将移除或替换的特性（{} 项）：",
                self.target_ae_version.label_zh(),
                self.older_version_losses.len()
            ));
            for item in &self.older_version_losses {
                lines.push(format!("  - {item}"));
            }
        }
        for note in &self.notes {
            lines.push(format!("说明：{note}"));
        }
        lines.push(format!("建议：{}", self.recommendation));
        lines.join("\n")
    }
}

/// Result of converting a single project.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ConvertResult {
    pub input: PathBuf,
    pub input_kind: InputKind,
    pub output: PathBuf,
    pub target: TargetFormat,
    pub output_bytes: u64,
    pub elapsed_ms: u64,
    pub extracted_assets: usize,
    pub extracted_assets_dir: Option<PathBuf>,
    pub extracted_fonts: usize,
    pub extracted_fonts_dir: Option<PathBuf>,
    pub relinked_assets: usize,
    pub warnings: Vec<String>,
    pub notes: Vec<String>,
    pub report_file: Option<PathBuf>,
}

impl ConvertResult {
    /// Format a readable Chinese conversion receipt.
    pub fn format_zh(&self) -> String {
        let mut lines = Vec::new();
        lines.push(format!("转换完成（耗时 {} ms）", self.elapsed_ms));
        lines.push(format!(
            "输入：{} [{}]",
            self.input.display(),
            self.input_kind.label_zh()
        ));
        lines.push(format!(
            "输出：{} [{}]（{:.2} KiB）",
            self.output.display(),
            self.target.label_zh(),
            self.output_bytes as f64 / 1024.0
        ));
        if self.extracted_assets > 0
            && let Some(dir) = &self.extracted_assets_dir
        {
            lines.push(format!(
                "已自动解包内嵌素材：{} 个文件 → {}",
                self.extracted_assets,
                dir.display()
            ));
        }
        if self.extracted_fonts > 0
            && let Some(dir) = &self.extracted_fonts_dir
        {
            lines.push(format!(
                "已自动解包内嵌字体：{} 个文件 → {}（如 AE 提示缺字请双击安装）",
                self.extracted_fonts,
                dir.display()
            ));
        }
        if self.relinked_assets > 0 {
            lines.push(format!(
                "已自动修正跨机素材路径：{} 项",
                self.relinked_assets
            ));
        }
        if let Some(report) = &self.report_file {
            lines.push(format!("转换报告文件：{}", report.display()));
        }
        if !self.warnings.is_empty() {
            lines.push(format!("注意事项 / 跳过项（{} 条）：", self.warnings.len()));
            for w in &self.warnings {
                for sub in w.lines() {
                    lines.push(format!("  - {sub}"));
                }
            }
        }
        if !self.notes.is_empty() {
            lines.push("补充说明：".to_owned());
            for n in &self.notes {
                for sub in n.lines() {
                    lines.push(format!("  * {sub}"));
                }
            }
        }
        lines.join("\n")
    }
}

/// System font finder bridged to `bae-package` for `.baez` font embedding.
#[derive(Debug, Default, Clone, Copy)]
struct SystemFontFinder;

impl FontFinder for SystemFontFinder {
    fn find(&self, name: &str) -> Option<FontFile> {
        let (path, index) = bae_text::ask_fonts(|fonts| fonts.font_file(name))?;
        Some(FontFile { path, index })
    }

    fn face_in(&self, font: Vec<u8>, name: &str) -> Option<String> {
        let faces = bae_text::FontSystem::without_system_fonts().register_font_data(font);
        let named = |f: &&bae_text::FontFace| f.postscript_name.eq_ignore_ascii_case(name);
        let by_hand = |f: &&bae_text::FontFace| {
            f.instance
                .as_ref()
                .is_some_and(|i| i.set_by_hand(name).is_some())
        };
        let family = |f: &&bae_text::FontFace| {
            f.family.eq_ignore_ascii_case(name) && f.weight == 400.0 && !f.italic
        };
        let face = faces
            .iter()
            .find(named)
            .or_else(|| faces.iter().find(by_hand))
            .or_else(|| faces.iter().find(family))?;
        Some(match &face.instance {
            Some(instance) => instance.font.clone(),
            None => face.postscript_name.clone(),
        })
    }
}

/// Initialize global effect definitions, Chinese translations, and font finder once.
pub fn init_runtime() {
    static INIT: OnceLock<()> = OnceLock::new();
    INIT.get_or_init(|| {
        bae_host::register_words();
        bae_i18n::set_lang(Lang::Zh);
        let mut builder = AppBuilder::new();
        builder.add_module(bae_effects::EffectsModule);
        let _app = builder.build();
        bae_package::install_font_finder(std::sync::Arc::new(SystemFontFinder));
    });
}

/// Classify a path into a supported input project kind.
pub fn detect_input_kind(path: &Path) -> Option<InputKind> {
    let normalized = host_files::project_path(path);
    if host_files::is_bae_project_dir(&normalized) {
        return Some(InputKind::BaeFolder);
    }
    if normalized.is_dir() {
        return None;
    }
    let name = normalized
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if name.ends_with(".baez") {
        Some(InputKind::BaezPackage)
    } else if name.ends_with(".bae") {
        Some(InputKind::BaeFile)
    } else if name.ends_with(".aep") {
        Some(InputKind::AepProject)
    } else if name.ends_with(".mogrt") {
        Some(InputKind::MogrtTemplate)
    } else if name.ends_with(bae_interop_ae::FILE_SUFFIX) || name.ends_with(".json") {
        if normalized.file_name().is_some_and(|n| n == "project.json") {
            return None;
        }
        Some(InputKind::InterchangeJson)
    } else {
        None
    }
}

/// Expand files and directories into a deduplicated, sorted list of project inputs.
/// Legacy `.bae/` directories are treated as single projects rather than traversed.
pub fn discover_inputs(paths: &[PathBuf]) -> anyhow::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for raw in paths {
        if !raw.exists() {
            bail!("找不到输入路径：{}", raw.display());
        }
        collect_input_path(raw, &mut out, &mut seen)?;
    }
    Ok(out)
}

fn collect_input_path(
    path: &Path,
    out: &mut Vec<PathBuf>,
    seen: &mut BTreeSet<PathBuf>,
) -> anyhow::Result<()> {
    let normalized = host_files::project_path(path);
    if detect_input_kind(&normalized).is_some() {
        let key = fs::canonicalize(&normalized).unwrap_or_else(|_| normalized.clone());
        if seen.insert(key) {
            out.push(normalized);
        }
        return Ok(());
    }
    if !normalized.is_dir() {
        bail!(
            "不支持的文件类型：{}（支持 .bae / .baez / .aep / .mogrt / .bae-interchange.json）",
            path.display()
        );
    }
    let mut entries: Vec<PathBuf> = fs::read_dir(&normalized)
        .with_context(|| format!("无法读取目录：{}", normalized.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    entries.sort();
    for entry in entries {
        let name = entry
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if name.starts_with('.') {
            continue;
        }
        if detect_input_kind(&entry).is_some() {
            let key = fs::canonicalize(&entry).unwrap_or_else(|_| entry.clone());
            if seen.insert(key) {
                out.push(entry);
            }
        } else if entry.is_dir() {
            collect_input_path(&entry, out, seen)?;
        }
    }
    Ok(())
}

/// Loaded project with optional original AE source metadata.
struct LoadedProject {
    kind: InputKind,
    normalized_path: PathBuf,
    project: Project,
    assets: AssetLocator,
    ae_source: Option<AepSource>,
    import_report: Option<ImportReport>,
}

fn load_input(path: &Path) -> anyhow::Result<LoadedProject> {
    init_runtime();
    let normalized = host_files::project_path(path);
    let kind = detect_input_kind(&normalized).ok_or_else(|| {
        anyhow::anyhow!(
            "不支持的输入工程格式：{}（支持 .bae / .baez / .aep / .mogrt / .bae-interchange.json）",
            path.display()
        )
    })?;

    match kind {
        InputKind::AepProject | InputKind::MogrtTemplate => {
            let effects = ae_effect_lookup(&bae_app::Resources::default());
            let (opened, (source, report)) =
                host_aep::load_ae(&normalized, &effects).map_err(|e| {
                    anyhow::anyhow!(bae_host::file_error::describe_open(&normalized, &e))
                })?;
            let assets = AssetLocator::new(normalized.parent().map(Path::to_owned), Vec::new());
            Ok(LoadedProject {
                kind,
                normalized_path: normalized,
                project: opened.project,
                assets,
                ae_source: Some(source),
                import_report: Some(report),
            })
        }
        InputKind::InterchangeJson => {
            let effects = ae_effect_lookup(&bae_app::Resources::default());
            let doc = bae_interop_ae::read_project(&normalized)
                .with_context(|| format!("读取交换文件失败：{}", normalized.display()))?;
            let mut project = Project::new();
            let report =
                bae_interop_ae::open_document_into(&doc, &normalized, &mut project.stage, &effects)
                    .with_context(|| format!("导入交换文件失败：{}", normalized.display()))?;
            let assets = AssetLocator::new(normalized.parent().map(Path::to_owned), Vec::new());
            Ok(LoadedProject {
                kind,
                normalized_path: normalized,
                project,
                assets,
                ae_source: None,
                import_report: Some(report),
            })
        }
        InputKind::BaeFile | InputKind::BaeFolder | InputKind::BaezPackage => {
            let mut opened = open_project(&normalized).map_err(|e| {
                anyhow::anyhow!(bae_host::file_error::describe_open(&normalized, &e.into()))
            })?;
            bae_text::add_project_fonts(opened.font_data());
            let _ = host_files::read_shared(&normalized, &mut opened.project.stage, None);
            opened.project.stage.join_left_twins();
            Ok(LoadedProject {
                kind,
                normalized_path: normalized,
                project: opened.project,
                assets: opened.assets,
                ae_source: None,
                import_report: None,
            })
        }
    }
}

/// Default target format when the user does not specify `--to`.
pub fn default_target_for(kind: InputKind) -> TargetFormat {
    if kind.is_bae_family() {
        TargetFormat::Aep(AeVersion::V26)
    } else {
        TargetFormat::Bae
    }
}

/// Resolve output path for a single input given user options.
pub fn resolve_output_path(
    input: &Path,
    target: TargetFormat,
    explicit: Option<&Path>,
    is_batch: bool,
) -> PathBuf {
    let normalized = host_files::project_path(input);
    let stem = strip_project_stem(&normalized);
    let suffix = target.suffix();
    let default_name = match target {
        TargetFormat::Aep(ver) if ver != AeVersion::V26 => {
            format!("{stem}_{}.{suffix}", ver.as_str())
        }
        _ => format!("{stem}.{suffix}"),
    };

    if let Some(out) = explicit {
        if is_batch || out.is_dir() {
            return out.join(default_name);
        }
        let has_matching_ext = out
            .file_name()
            .map(|n| n.to_string_lossy().to_ascii_lowercase())
            .is_some_and(|n| n.ends_with(&format!(".{suffix}")));
        if has_matching_ext {
            return out.to_owned();
        }
        // Treat explicit path without a recognized extension as a directory in batch or when ending with separator.
        if out.to_string_lossy().ends_with(['/', '\\']) {
            return out.join(default_name);
        }
        let mut os = out.as_os_str().to_owned();
        os.push(".");
        os.push(suffix);
        return PathBuf::from(os);
    }

    let parent = normalized.parent().unwrap_or_else(|| Path::new("."));
    let candidate = parent.join(&default_name);
    if host_files::same_path(&candidate, &normalized) {
        let converted_name = match target {
            TargetFormat::Aep(ver) => format!("{stem}_ae{}.{suffix}", ver.as_str()),
            _ => format!("{stem}_converted.{suffix}"),
        };
        parent.join(converted_name)
    } else {
        candidate
    }
}

fn strip_project_stem(path: &Path) -> String {
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "project".to_owned());
    let lower = file_name.to_ascii_lowercase();
    for ext in [
        ".bae-interchange.json",
        ".baez",
        ".bae",
        ".aep",
        ".mogrt",
        ".json",
    ] {
        if lower.ends_with(ext) && file_name.len() > ext.len() {
            return file_name[..file_name.len() - ext.len()].to_owned();
        }
    }
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "project".to_owned())
}

/// Inspect a project without modifying or writing any files.
pub fn inspect_project(path: &Path, target_ae: AeVersion) -> anyhow::Result<InspectReport> {
    init_runtime();
    let loaded = load_input(path)?;
    let file_bytes = project_disk_size(&loaded.normalized_path);
    let stage = &loaded.project.stage;

    let comps = bae_motion::query::comps(stage);
    let layer_count: usize = comps
        .iter()
        .map(|c| bae_motion::query::comp_layers(stage, c).len())
        .sum();

    let inventory = collect(stage, &CollectOptions::default());
    let mut assets_total = 0usize;
    let mut assets_embedded = 0usize;
    let mut assets_missing = 0usize;
    for asset in &inventory.assets {
        let Some(file) = &asset.file else {
            continue;
        };
        assets_total += 1;
        if file.is_embedded() {
            assets_embedded += 1;
        }
        if loaded.assets.locate(file).is_missing() {
            assets_missing += 1;
        }
    }

    let fonts: Vec<String> = inventory
        .fonts
        .iter()
        .map(|f| f.name.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();

    let mut import_warnings = Vec::new();
    if let Some(report) = &loaded.import_report {
        for entry in &report.entries {
            if !entry.detail.is_empty() {
                import_warnings.push(format!(
                    "{} ({}): {}",
                    entry.location, entry.what, entry.detail
                ));
            }
        }
    }

    // Dry-run export + AEP compatibility check.
    let export_opts = export::ExportOptions {
        project_dir: loaded.project.base_dir().map(Path::to_owned),
        ..Default::default()
    };
    let model = export::export(stage, &export_opts);
    let defs = InspectEffectDefs;

    let mut unwritable_items = Vec::new();
    for item in &model.report.unsupported {
        let what = item
            .attr
            .as_deref()
            .or(item.match_name.as_deref())
            .unwrap_or(&item.code);
        let where_str = item.path.as_deref().unwrap_or("");
        unwritable_items.push(if where_str.is_empty() {
            format!("AE 不支持：{what}")
        } else {
            format!("{where_str}：AE 不支持 {what}")
        });
    }
    for item in aep::unwritable(&model, &defs) {
        unwritable_items.push(item.to_string());
    }
    for item in aep::unread(&model) {
        unwritable_items.push(item.to_string());
    }

    // Check downgrade losses when targeting AE 25..20.
    let mut older_version_losses = Vec::new();
    if let Some(older) = target_ae.older() {
        let cleaned = if unwritable_items.is_empty() {
            model.clone()
        } else {
            aep::without_unwritable(&model, &defs)
        };
        if let Ok(bytes) = aep::encode(&cleaned, &defs)
            && let Ok((older_bytes, lost)) = aep::for_older(&bytes, older)
        {
            for one in lost {
                older_version_losses.push(format!(
                    "{}：{}",
                    one.place,
                    describe_newer_zh(one.what)
                ));
            }
            if let Some(legacy) = target_ae.legacy()
                && let Ok((_, legacy_losses)) = legacy_aep::downgrade_from_v23(&older_bytes, legacy)
            {
                for one in legacy_losses {
                    older_version_losses.push(format!("{}：{}", one.place, one.message));
                }
            }
        }
    }

    let source_ae_version = loaded
        .ae_source
        .as_ref()
        .and_then(|s| s.converted().map(str::to_owned))
        .or_else(|| (loaded.kind == InputKind::AepProject).then(|| "26.x".to_owned()));

    let mut notes = Vec::new();
    if assets_embedded > 0 {
        notes.push(format!(
            "工程包含 {assets_embedded} 个内嵌素材，转为 .aep / .jsx 时工具会自动解包到输出工程旁的 *_assets 目录并重连路径。"
        ));
    }
    if assets_missing > 0 {
        notes.push(format!(
            "有 {assets_missing} 个外部素材当前未在磁盘找到，转换后仍会保留原路径记录，可在 AE 中重新链接。"
        ));
    }

    let can_write_cleanly = unwritable_items.is_empty() && older_version_losses.is_empty();
    let recommendation = if can_write_cleanly {
        format!(
            "可直接无损转为 {} 的 .aep；若对方使用 AE CC 2018 / 2019，请导出 .jsx 重建脚本。",
            target_ae.label_zh()
        )
    } else if !older_version_losses.is_empty() {
        format!(
            "目标 {} 会降级或替换 {} 项高版本特性；若需要完整保留，建议转为 AE 2026 (26.x) 或先另存一份 .bae 备份。",
            target_ae.label_zh(),
            older_version_losses.len()
        )
    } else {
        format!(
            "存在 {} 项 AE 无法直接写入的内容，默认转换会自动跳过并输出可用 .aep；如需排查请查看上方清单。",
            unwritable_items.len()
        )
    };

    Ok(InspectReport {
        input: loaded.normalized_path,
        input_kind: loaded.kind,
        file_bytes,
        source_ae_version,
        target_ae_version: target_ae,
        comps: comps.len(),
        layers: layer_count,
        assets_total,
        assets_embedded,
        assets_missing,
        fonts,
        import_warnings,
        unwritable_items,
        older_version_losses,
        notes,
        can_write_cleanly,
        recommendation,
    })
}

/// Convert a single project according to `options`.
pub fn convert_one(input: &Path, options: &ConvertOptions) -> anyhow::Result<ConvertResult> {
    convert_one_internal(input, options, false)
}

/// Convert multiple inputs, returning `(input, Result<ConvertResult>)` for each
/// and invoking `on_progress(completed, total, current_input)` after each item.
pub fn convert_batch<F>(
    inputs: &[PathBuf],
    options: &ConvertOptions,
    mut on_progress: F,
) -> Vec<(PathBuf, anyhow::Result<ConvertResult>)>
where
    F: FnMut(usize, usize, &Path),
{
    let total = inputs.len();
    let is_batch = total > 1;
    let mut results = Vec::with_capacity(total);
    for (idx, input) in inputs.iter().enumerate() {
        let res = convert_one_internal(input, options, is_batch);
        results.push((input.clone(), res));
        on_progress(idx + 1, total, input);
    }
    results
}

fn convert_one_internal(
    input: &Path,
    options: &ConvertOptions,
    is_batch: bool,
) -> anyhow::Result<ConvertResult> {
    init_runtime();
    let started = Instant::now();
    let mut loaded = load_input(input)?;
    let target = options
        .target
        .unwrap_or_else(|| default_target_for(loaded.kind));
    let output = resolve_output_path(
        &loaded.normalized_path,
        target,
        options.output.as_deref(),
        is_batch,
    );

    // Ensure output parent folder exists.
    let output_dir = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .to_owned();
    fs::create_dir_all(&output_dir)
        .with_context(|| format!("无法创建输出目录：{}", output_dir.display()))?;

    // Guard against clobbering existing files when `--overwrite` is false.
    if output.exists() && !options.overwrite {
        bail!(
            "输出文件已存在：{}（如确认覆盖请启用 --overwrite / 勾选「允许覆盖已有文件」）",
            output.display()
        );
    }
    // Guard against overwriting the source BAE file/folder with itself.
    if host_files::same_path(&output, &loaded.normalized_path)
        && !matches!(target, TargetFormat::Aep(_))
    {
        bail!("输出路径与源工程相同，已阻止覆盖：{}", output.display());
    }

    let mut warnings = Vec::new();
    let mut notes = Vec::new();
    let mut extracted_assets = 0usize;
    let mut extracted_assets_dir = None;
    let mut extracted_fonts = 0usize;
    let mut extracted_fonts_dir = None;
    let mut relinked_assets = 0usize;

    if let Some(report) = &loaded.import_report
        && !report.is_clean()
    {
        for entry in &report.entries {
            if !entry.detail.is_empty() {
                warnings.push(format!(
                    "读取源工程 [{} · {}]: {}",
                    entry.location, entry.what, entry.detail
                ));
            }
        }
    }

    // For AE-facing outputs, extract embedded assets/fonts from `.baez`/zip `.bae`
    // and repair any external asset paths resolved via relative path/mappings.
    if matches!(
        target,
        TargetFormat::Aep(_) | TargetFormat::Jsx | TargetFormat::Interchange
    ) {
        let prep = prepare_assets_for_ae(&mut loaded, &output, options.extract_assets)?;
        extracted_assets = prep.extracted_assets;
        extracted_assets_dir = prep.extracted_assets_dir;
        extracted_fonts = prep.extracted_fonts;
        extracted_fonts_dir = prep.extracted_fonts_dir;
        relinked_assets = prep.relinked_assets;
        notes.extend(prep.notes);
    }

    match target {
        TargetFormat::Aep(version) => {
            if output.exists()
                && options.overwrite
                && !host_files::same_path(&output, &loaded.normalized_path)
            {
                // `save_aep` refuses non-AEP files and makes timestamped backups on
                // existing `.aep`; for explicit overwrite of a non-source target,
                // remove stale file first so conversion output stays clean.
                if output.is_file() {
                    let _ = fs::remove_file(&output);
                }
            }
            let view = ViewState::saved_in(&loaded.project.manifest);
            let saving = Saving {
                stage: &loaded.project.stage,
                base_dir: Some(&output_dir),
                view: view.as_ref(),
            };
            let source_ref = loaded.ae_source.as_ref();
            match version.older() {
                None => {
                    let res = host_aep::write_aep(saving, source_ref, false, &output);
                    match res {
                        Ok((_, write_notes)) => notes.extend(write_notes),
                        Err(err) => {
                            if !options.strict
                                && let Some(refused) = err.downcast_ref::<AeRefused>()
                                && refused.without.is_some()
                            {
                                warnings.push(refused.left_out(true));
                                let (_, write_notes) =
                                    host_aep::write_aep(saving, source_ref, true, &output)
                                        .map_err(|e| {
                                            anyhow::anyhow!(host_files::save_error(&output, &e))
                                        })?;
                                notes.extend(write_notes);
                            } else {
                                return Err(anyhow::anyhow!(host_files::save_error(&output, &err)));
                            }
                        }
                    }
                }
                Some(older) => {
                    // For legacy AE 22/21/20, write an AE 23.x intermediate beside the
                    // target so LUT companions and font records land cleanly, then
                    // rewrite the RIFX chunks in memory and verify before saving.
                    let write_target = if version.legacy().is_some() {
                        let stamp = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_micros())
                            .unwrap_or(0);
                        output_dir.join(format!(".bae-legacy-{}-{stamp}.aep", std::process::id()))
                    } else {
                        output.clone()
                    };
                    let res =
                        host_aep::write_older_copy(saving, source_ref, false, &write_target, older);
                    let write_res = match res {
                        Ok(write_notes) => Ok(write_notes),
                        Err(err) => {
                            if !options.strict
                                && let Some(refused) = err.downcast_ref::<AeRefused>()
                                && refused.without.is_some()
                            {
                                warnings.push(refused.left_out(true));
                                host_aep::write_older_copy(
                                    saving,
                                    source_ref,
                                    true,
                                    &write_target,
                                    older,
                                )
                                .map_err(|e| anyhow::anyhow!(host_files::save_error(&output, &e)))
                            } else {
                                Err(anyhow::anyhow!(host_files::save_error(&output, &err)))
                            }
                        }
                    };
                    let write_notes = match write_res {
                        Ok(n) => n,
                        Err(e) => {
                            if version.legacy().is_some() {
                                let _ = fs::remove_file(&write_target);
                            }
                            return Err(e);
                        }
                    };
                    notes.extend(write_notes);

                    if let Some(legacy) = version.legacy() {
                        let v23_bytes = fs::read(&write_target).with_context(|| {
                            format!("读取中间工程失败：{}", write_target.display())
                        });
                        let _ = fs::remove_file(&write_target);
                        let v23_bytes = v23_bytes?;
                        let (legacy_bytes, legacy_losses) =
                            legacy_aep::downgrade_from_v23(&v23_bytes, legacy)?;
                        if options.strict && !legacy_losses.is_empty() {
                            let details: Vec<String> = legacy_losses
                                .iter()
                                .map(|l| format!("{}：{}", l.place, l.message))
                                .collect();
                            bail!(
                                "严格模式下检测到 {} 不支持项，已中止转换：\n{}",
                                legacy.label_zh(),
                                details.join("\n")
                            );
                        }
                        for loss in legacy_losses {
                            warnings.push(format!("{}：{}", loss.place, loss.message));
                        }
                        // Verify chunk structure and readable roundtrip before writing disk.
                        let _ = aep::read_aep(&legacy_bytes, "legacy.aep")
                            .context("降级后 .aep 完整性回读校验失败")?;
                        aep::save_aep(&output, &legacy_bytes, None).with_context(|| {
                            format!("写入 {} 工程失败：{}", legacy.label_zh(), output.display())
                        })?;
                    }
                }
            }
            // Sanitize non-WAV audio importers (e.g. `.flac`) on 26/25/24/23 outputs too
            // so Windows AE does not reject the entire project on open.
            if version.legacy().is_none() && output.is_file() {
                let raw = fs::read(&output)?;
                let sanitized = legacy_aep::sanitize_importers(&raw)?;
                if sanitized != raw {
                    fs::write(&output, sanitized)
                        .with_context(|| format!("写回修正后的工程失败：{}", output.display()))?;
                }
            }
            notes.push(format!(
                "请使用 {} 或更高版本 After Effects 直接双击打开；如目标电脑为 AE CC 2018 / 2019，请选择导出 .jsx 脚本。",
                version.label_zh()
            ));
        }
        TargetFormat::Jsx => {
            let export_opts = export::ExportOptions {
                output_dir: Some(fs::canonicalize(&output_dir).unwrap_or(output_dir.clone())),
                project_dir: loaded.project.base_dir().map(Path::to_owned),
            };
            let doc = export::export(&loaded.project.stage, &export_opts);
            for item in &doc.report.unsupported {
                let what = item
                    .attr
                    .as_deref()
                    .or(item.match_name.as_deref())
                    .unwrap_or(&item.code);
                warnings.push(format!("脚本未导出的特性：{what}"));
            }
            for skipped in jsx::left_out(&doc) {
                warnings.push(format!(
                    "AE 脚本接口不支持直接创建绘画笔触，已跳过：{skipped}"
                ));
            }
            if options.strict && !warnings.is_empty() {
                bail!(
                    "严格模式下检测到不支持项，已中止 .jsx 导出：\n{}",
                    warnings.join("\n")
                );
            }
            let script = jsx::to_jsx(&doc);
            fs::write(&output, script)
                .with_context(|| format!("写入脚本文件失败：{}", output.display()))?;
            notes.push(
                "在任意版本 After Effects（CC 2018 – 2026）中点击「文件 ▸ 脚本 ▸ 运行脚本文件...」选择此 .jsx 即可一步重建工程。"
                    .to_owned(),
            );
        }
        TargetFormat::Interchange => {
            let export_opts = export::ExportOptions {
                output_dir: Some(fs::canonicalize(&output_dir).unwrap_or(output_dir.clone())),
                project_dir: loaded.project.base_dir().map(Path::to_owned),
            };
            let doc = export::export(&loaded.project.stage, &export_opts);
            for item in &doc.report.unsupported {
                let what = item
                    .attr
                    .as_deref()
                    .or(item.match_name.as_deref())
                    .unwrap_or(&item.code);
                warnings.push(format!("交换文件未映射的特性：{what}"));
            }
            fs::write(&output, doc.to_json(true))
                .with_context(|| format!("写入交换文件失败：{}", output.display()))?;
        }
        TargetFormat::Bae => {
            if let Err(err) = host_aep::leave_ae(&loaded.project.stage)
                && let Some(refused) = err.downcast_ref::<AeRefused>()
            {
                if options.strict {
                    return Err(err);
                }
                warnings.push(refused.text.clone());
            }
            if output.exists() && options.overwrite {
                if output.is_dir() {
                    fs::remove_dir_all(&output)
                        .with_context(|| format!("无法清理旧目录：{}", output.display()))?;
                } else {
                    fs::remove_file(&output)
                        .with_context(|| format!("无法清理旧文件：{}", output.display()))?;
                }
            }
            loaded
                .project
                .save_as(&output)
                .with_context(|| format!("保存 BAE 工程失败：{}", output.display()))?;
        }
        TargetFormat::Baez => {
            let pack_opts = PackOptions {
                include_unused: !options.used_only,
                fonts: if options.embed_fonts {
                    FontPolicy::Embed
                } else {
                    FontPolicy::Record
                },
                ..PackOptions::default()
            };
            let write_opts = WriteOptions {
                overwrite: options.overwrite,
            };
            let report = bae_package::pack(
                &PackSource::project(&loaded.project),
                &output,
                &pack_opts,
                write_opts,
            )
            .with_context(|| format!("打包 .baez 失败：{}", output.display()))?;
            for w in &report.warnings {
                warnings.push(w.message.clone());
            }
            notes.push(format!(
                "已打包 {} 个素材文件，包体总计 {:.2} MiB。",
                report.stats.files,
                report.stats.output_bytes.unwrap_or(0) as f64 / (1024.0 * 1024.0)
            ));
        }
    }

    let output_bytes = project_disk_size(&output);
    let elapsed_ms = started.elapsed().as_millis() as u64;

    let mut result = ConvertResult {
        input: loaded.normalized_path,
        input_kind: loaded.kind,
        output: output.clone(),
        target,
        output_bytes,
        elapsed_ms,
        extracted_assets,
        extracted_assets_dir,
        extracted_fonts,
        extracted_fonts_dir,
        relinked_assets,
        warnings,
        notes,
        report_file: None,
    };

    if options.write_report {
        let report_path = companion_report_path(&output);
        fs::write(&report_path, result.format_zh())
            .with_context(|| format!("写入转换报告失败：{}", report_path.display()))?;
        result.report_file = Some(report_path);
    }

    Ok(result)
}

fn companion_report_path(output: &Path) -> PathBuf {
    let mut os = output.as_os_str().to_owned();
    os.push(".convert-report.txt");
    PathBuf::from(os)
}

struct PreparedAssets {
    extracted_assets: usize,
    extracted_assets_dir: Option<PathBuf>,
    extracted_fonts: usize,
    extracted_fonts_dir: Option<PathBuf>,
    relinked_assets: usize,
    notes: Vec<String>,
}

/// Extract embedded assets/fonts from a `.baez` (or single-file zip `.bae`)
/// next to the output AE project, and normalize external asset references that
/// resolve on this machine so After Effects finds footage immediately.
fn prepare_assets_for_ae(
    loaded: &mut LoadedProject,
    output: &Path,
    extract_embedded: bool,
) -> anyhow::Result<PreparedAssets> {
    let output_dir = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let abs_output_dir =
        clean_display_path(&fs::canonicalize(output_dir).unwrap_or_else(|_| output_dir.to_owned()));
    let stem = strip_project_stem(output);

    let mut extracted_map: HashMap<String, PathBuf> = HashMap::new();
    let mut extracted_assets = 0usize;
    let mut extracted_assets_dir = None;
    let mut extracted_fonts = 0usize;
    let mut extracted_fonts_dir = None;
    let mut notes = Vec::new();

    if extract_embedded
        && loaded.normalized_path.is_file()
        && let Ok(reader) = PackageReader::open(&loaded.normalized_path)
    {
        let asset_entries: Vec<String> = reader
            .entries()
            .filter(|e| e.name.starts_with("assets/") && !e.name.ends_with('/'))
            .map(|e| e.name.clone())
            .collect();
        let font_entries: Vec<String> = reader
            .entries()
            .filter(|e| e.name.starts_with("fonts/") && !e.name.ends_with('/'))
            .map(|e| e.name.clone())
            .collect();

        if !asset_entries.is_empty() {
            let dest_root = abs_output_dir.join(format!("{stem}_assets"));
            for entry in &asset_entries {
                let rel_inside = entry.strip_prefix("assets/").unwrap_or(entry);
                let Some(dest) = safe_join(&dest_root, rel_inside) else {
                    continue;
                };
                reader
                    .extract_entry(entry, &dest)
                    .with_context(|| format!("解包内嵌素材失败：{entry}"))?;
                extracted_map.insert(entry.clone(), dest);
                extracted_assets += 1;
            }
            extracted_assets_dir = Some(dest_root);
        }

        if !font_entries.is_empty() {
            let dest_root = abs_output_dir.join(format!("{stem}_fonts"));
            for entry in &font_entries {
                let rel_inside = entry.strip_prefix("fonts/").unwrap_or(entry);
                let Some(dest) = safe_join(&dest_root, rel_inside) else {
                    continue;
                };
                reader
                    .extract_entry(entry, &dest)
                    .with_context(|| format!("解包内嵌字体失败：{entry}"))?;
                extracted_fonts += 1;
            }
            extracted_fonts_dir = Some(dest_root);
        }
    }

    // Rewrite embedded asset references and repair cross-machine external paths.
    let inventory = collect(&loaded.project.stage, &CollectOptions::default());
    let mut updates: Vec<(PrimPath, AssetFile)> = Vec::new();
    let mut relinked_assets = 0usize;

    for asset in inventory.assets {
        let Some(file) = asset.file else {
            continue;
        };
        if file.is_embedded()
            && let Some(entry) = file.relative.as_deref()
            && let Some(disk_path) = extracted_map.get(entry)
        {
            let abs = fs::canonicalize(disk_path).unwrap_or_else(|_| disk_path.clone());
            let rel = relative_slash(&abs_output_dir, &abs);
            updates.push((
                asset.path,
                AssetFile {
                    relative: rel,
                    original: to_slash(&abs),
                    ..file
                },
            ));
            continue;
        }

        // If `file:original` does not exist on this computer, but AssetLocator
        // resolved the real file via relative path or mappings, update it so AE
        // immediately links to the existing disk path.
        if !file.is_embedded() {
            let orig_exists = is_absolute(&file.original) && Path::new(&file.original).is_file();
            if !orig_exists
                && let AssetLocation::File { path: found, .. } = loaded.assets.locate(&file)
                && found.is_file()
            {
                let abs = fs::canonicalize(&found).unwrap_or(found);
                let rel = relative_slash(&abs_output_dir, &abs);
                updates.push((
                    asset.path,
                    AssetFile {
                        relative: rel,
                        original: to_slash(&abs),
                        ..file
                    },
                ));
                relinked_assets += 1;
            }
        }
    }

    if !updates.is_empty() {
        let author = AuthorId::system();
        loaded
            .project
            .stage
            .transact(&author, "Resolve asset paths for AE export", |tx| {
                for (path, file) in &updates {
                    write_asset_file(tx, path, file)?;
                }
                Ok::<_, bae_model::CommandError>(())
            })
            .context("重写工程素材路径失败")?;
    }

    if !extract_embedded && loaded.kind == InputKind::BaezPackage && extracted_assets == 0 {
        notes.push(
            "已关闭内嵌素材解包：.baez 内的素材未解压到磁盘，AE 打开后可能需要手动重新链接素材。"
                .to_owned(),
        );
    }

    Ok(PreparedAssets {
        extracted_assets,
        extracted_assets_dir,
        extracted_fonts,
        extracted_fonts_dir,
        relinked_assets,
        notes,
    })
}

/// Join a slash-separated archive path beneath `root`, rejecting traversal segments.
fn safe_join(root: &Path, archive_rel: &str) -> Option<PathBuf> {
    let mut out = root.to_path_buf();
    let mut pushed = false;
    for seg in archive_rel.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." || seg.contains('\\') || seg.contains(':') {
            return None;
        }
        out.push(seg);
        pushed = true;
    }
    pushed.then_some(out)
}

fn clean_display_path(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if let Some(share) = raw.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{share}"));
    }
    if let Some(stripped) = raw.strip_prefix(r"\\?\") {
        return PathBuf::from(stripped);
    }
    path.to_path_buf()
}

fn relative_slash(from: &Path, to: &Path) -> Option<String> {
    let from_norm = PathBuf::from(to_slash(from));
    let to_norm = PathBuf::from(to_slash(to));
    if !from_norm.is_absolute() || !to_norm.is_absolute() {
        return None;
    }
    let a: Vec<Component<'_>> = from_norm.components().collect();
    let b: Vec<Component<'_>> = to_norm.components().collect();
    if a.first() != b.first() {
        return None;
    }
    let common = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let mut parts = Vec::new();
    for _ in common..a.len() {
        parts.push("..".to_owned());
    }
    for c in &b[common..] {
        parts.push(c.as_os_str().to_string_lossy().into_owned());
    }
    Some(parts.join("/"))
}

fn project_disk_size(path: &Path) -> u64 {
    if path.is_file() {
        return fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    }
    if path.is_dir() {
        let mut total = 0u64;
        if let Ok(entries) = fs::read_dir(path) {
            for e in entries.flatten() {
                total = total.saturating_add(project_disk_size(&e.path()));
            }
        }
        return total;
    }
    0
}

fn describe_newer_zh(what: aep::Newer) -> &'static str {
    match what {
        aep::Newer::Displacement => "3D 网格置换选项（AE 26+）将被移除",
        aep::Newer::InvertSlice => "3D 网格反转切片（AE 26+）将被移除",
        aep::Newer::Materials => "3D 网格/模型材质（AE 25+）将被移除",
        aep::Newer::MovieColors => "视频自带色彩描述（AE 25+）将改按 Rec.709 Gamma 2.4 指定",
        aep::Newer::ShadowColor => "图层投影颜色（AE 24+）将被移除",
        aep::Newer::EnvironmentLight => "环境光图层（AE 24+）将替换为空占位图层",
        aep::Newer::Model => "3D 模型图层（AE 24+）将替换为空占位图层",
        aep::Newer::Mesh => "参数化 3D 网格图层（AE 26+）将替换为空占位图层",
        aep::Newer::MeshKept => "参数化 3D 网格图层将原样保留（24.x/25.x 兼容度待验证）",
        aep::Newer::Advanced3d => "高级 3D 渲染器（AE 24+）将切换为经典 3D",
    }
}

/// Read-only `EffectDefs` used during preflight inspection.
struct InspectEffectDefs;

impl aep::EffectDefs for InspectEffectDefs {
    fn def(&self, match_name: &str) -> Option<bae_model::EffectDef> {
        let lookup = ae_effect_lookup(&bae_app::Resources::default());
        lookup(match_name)
    }

    fn default_names(&self, match_name: &str) -> Vec<String> {
        bae_effects::registries::global()
            .and_then(|r| r.info(match_name))
            .map(|i| vec![i.name.clone(), i.name_zh.clone()])
            .unwrap_or_default()
    }

    fn as_ae_keeps(
        &self,
        match_name: &str,
        effect: &bae_model::PrimSpec,
    ) -> Vec<(u32, bae_model::Value)> {
        bae_effects::as_ae_keeps(match_name, &|id| {
            let a = effect.attrs.get(&bae_model::effect::param_attr(id))?;
            a.value.clone().filter(|_| a.keyframes.is_empty())
        })
    }
}

/// Helper to check whether `path` is a supported project or directory for GUI drop.
pub fn is_supported_drop(path: &Path) -> bool {
    path.is_dir() || detect_input_kind(path).is_some()
}

/// Keep a reference to `mogrt` helper so templates can be detected directly.
pub fn is_mogrt_file(path: &Path) -> bool {
    mogrt::is_template(path)
}

/// Return a short interchange preview summary for diagnostics.
pub fn summarize_interchange(doc: &Interchange) -> (usize, usize) {
    let comps = doc.root("comps").map_or(0, |c| c.children.len());
    let layers = doc.root("comps").map_or(0, |c| {
        c.children
            .iter()
            .map(|comp| {
                comp.children
                    .iter()
                    .find(|ch| ch.name == "layers")
                    .map_or(0, |l| l.children.len())
            })
            .sum()
    });
    (comps, layers)
}
