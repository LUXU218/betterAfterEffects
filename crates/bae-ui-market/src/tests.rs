//! The panel, used as a user does: found, asked, installed, switched off, removed.

use std::fs;
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bae_app::Resources;
use bae_market::catalog::sign;
use bae_market::{Source, Store, enter, pack};
use bae_model::{AuthorId, Stage};
use bae_platform::AppDirs;
use bae_ui::dialog::DialogHost as _;
use bae_ui::panel::PanelRequests;
use bae_ui::{Panel as _, PanelContext, PanelId};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;

use crate::panel::MarketPanel;
use crate::service::Service;

const SEED: [u8; 32] = [7; 32];

/// Serves the files of `folder`.
fn serve(folder: PathBuf) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut lines = BufReader::new(&stream).lines().map_while(Result::ok);
            let first = lines.next().unwrap_or_default();
            let _ = lines.take_while(|l| !l.is_empty()).count();
            let name = first
                .split(' ')
                .nth(1)
                .unwrap_or("/")
                .trim_start_matches('/');
            let (code, body) = match fs::read(folder.join(name)) {
                Ok(body) => ("200 OK", body),
                Err(_) => ("404 Not Found", Vec::new()),
            };
            let head = format!(
                "HTTP/1.1 {code}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = (&stream).write_all(head.as_bytes());
            let _ = (&stream).write_all(&body);
        }
    });
    url
}

pub(crate) struct App {
    pub(crate) panel: MarketPanel,
    resources: Resources,
    stage: Stage,
    author: AuthorId,
    pub(crate) service: Arc<Service>,
    pub(crate) dirs: AppDirs,
}

impl App {
    fn ui(&mut self, ui: &mut egui::Ui) {
        let (id, mut requests) = (PanelId::new(crate::PANEL), PanelRequests::default());
        let mut cx = PanelContext::new(
            &id,
            "Plug-in Market",
            &self.stage,
            &self.author,
            &self.resources,
            &mut requests,
        );
        self.panel.ui(ui, &mut cx);
        crate::Host.ui(ui.ctx(), &mut cx);
    }

    pub(crate) fn store(&self) -> Store {
        Store::new(&self.dirs)
    }
}

/// The market with two of our own plug-ins: one with code, one without.
fn open(root: &Path) -> Harness<'static, App> {
    open_with(root, &["halftone", "stagger"], [1060.0, 720.0], 1.0)
}

pub(crate) fn open_with(
    root: &Path,
    names: &[&str],
    size: [f32; 2],
    scale: f32,
) -> Harness<'static, App> {
    let market = root.join("market");
    let author = Store::new(&AppDirs::under_root(root.join("author")));
    let mut entries = Vec::new();
    for name in names {
        let plugin = Path::new(env!("CARGO_MANIFEST_DIR"));
        let staged = author
            .stage(&plugin.join("../../plugins/market").join(name))
            .unwrap();
        let packed = pack(&staged, &root.join(format!("{name}.baeplugin"))).unwrap();
        let entry = enter(&staged, &packed.file, None, &market, "2026-12-28").unwrap();
        entries.push(serde_json::to_value(entry.listing).unwrap());
    }
    let json = serde_json::json!({
        "format": 1, "number": 1, "published": "2026-12-28", "plugins": entries, "withdrawn": {},
    });
    fs::write(
        market.join("catalog.signed"),
        sign(&json.to_string(), 1, SEED),
    )
    .unwrap();
    let dirs = AppDirs::under_root(root.join("home"));
    let source = Source {
        addresses: vec![format!("{}/catalog.signed", serve(market))],
        keys: vec![bae_update::signature::public_key(SEED)],
    };
    let service = Service::start(&dirs, source, None, |_| {});
    let mut resources = Resources::default();
    resources.insert(service.clone());
    let app = App {
        panel: MarketPanel::new(None),
        resources,
        stage: Stage::new(),
        author: AuthorId::new("user:test").unwrap(),
        service,
        dirs,
    };
    Harness::builder()
        .with_size(size)
        .with_pixels_per_point(scale)
        .with_max_steps(1)
        .build_ui_state(
            |ui, app: &mut App| {
                if !bae_ui::testing::first_pass_installs_fonts(ui.ctx()) {
                    app.ui(ui);
                }
            },
            app,
        )
}

/// Draws until `there` holds: what is asked for is done on other threads.
pub(crate) fn until(
    h: &mut Harness<'static, App>,
    what: &str,
    there: impl Fn(&Harness<'static, App>) -> bool,
) {
    let began = Instant::now();
    loop {
        h.step();
        if there(h) {
            h.step();
            return;
        }
        assert!(began.elapsed() < Duration::from_secs(30), "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub(crate) fn click(h: &mut Harness<'static, App>, label: &str) {
    h.get_by_label(label).click();
    h.step();
    // (What it changed is drawn in the next one.)
    h.step();
}

#[test]
fn one_click_installs_and_what_carries_code_is_asked_about() {
    let root = tempfile::tempdir().unwrap();
    let mut h = open(root.path());
    until(&mut h, "the catalog", |h| {
        h.query_by_label("Install Halftone").is_some()
    });
    click(&mut h, "Install Halftone");
    until(&mut h, "Halftone installed", |h| {
        h.query_by_label("Install Halftone").is_none() && h.state().service.state().jobs.is_empty()
    });
    assert!(h.state().store().get("org.bae.halftone").is_ok());

    // A script: what it could do is said first, and nothing is there until then.
    click(&mut h, "Install Stagger Layers");
    until(&mut h, "the question", |h| {
        h.query_by_label("Allow and Install").is_some()
    });
    assert!(
        h.query_by_label_contains("change the open project")
            .is_some()
    );
    assert!(h.state().store().get("org.bae.stagger").is_err());
    click(&mut h, "Cancel");
    until(&mut h, "no question", |h| {
        h.query_by_label("Install Stagger Layers").is_some()
    });
    assert!(h.state().store().get("org.bae.stagger").is_err());
    click(&mut h, "Install Stagger Layers");
    until(&mut h, "the question again", |h| {
        h.query_by_label("Allow and Install").is_some()
    });
    click(&mut h, "Allow and Install");
    until(&mut h, "Stagger Layers installed", |h| {
        h.state().store().get("org.bae.stagger").is_ok()
            && h.state().service.state().jobs.is_empty()
    });

    // Installed: switched off, then removed with a second click.
    click(&mut h, "Installed");
    until(&mut h, "the list", |h| {
        h.query_by_label("Enabled Halftone").is_some()
    });
    click(&mut h, "Enabled Halftone");
    until(&mut h, "switched off", |h| {
        let there = h.state().store().get("org.bae.halftone");
        there.is_ok_and(|p| !p.enabled)
    });
    click(&mut h, "Remove... Halftone");
    assert!(h.state().store().get("org.bae.halftone").is_ok());
    click(&mut h, "Remove Halftone");
    until(&mut h, "removed", |h| {
        h.state().store().get("org.bae.halftone").is_err()
    });
}

#[test]
fn a_plug_in_is_searched_for_and_looked_at() {
    let root = tempfile::tempdir().unwrap();
    let mut h = open(root.path());
    until(&mut h, "the catalog", |h| {
        h.query_by_label("Halftone").is_some()
    });
    h.state_mut().panel.search = "newspaper".into();
    h.step();
    assert!(h.query_by_label("Halftone").is_some() && h.query_by_label("Stagger Layers").is_none());
    click(&mut h, "Halftone");
    until(&mut h, "its page", |h| {
        h.query_by_label("Report a Problem").is_some()
    });
    assert!(h.query_by_label_contains("it carries no code").is_some());
    click(&mut h, "Back");
    assert!(h.query_by_label("Report a Problem").is_none());
    h.state_mut().panel.search = "no such thing".into();
    h.step();
    assert!(h.query_by_label("Halftone").is_none());
}
