//! Window ▸ Plug-in Market: what there is, what is installed, and one click for each of
//! install, update, disable and remove. What is done is `bae-market`'s, on threads of its own
//! ([`Service`]); here it is only shown.

mod ask;
mod cards;
mod details;
mod installed;
mod panel;
mod service;
mod words;

use std::sync::Arc;

use bae_app::{AppBuilder, AppModule};
use bae_ui::dialog::DialogHost;
use bae_ui::{PanelContext, PanelKind};

pub use service::{Changed, Service, State};

/// The panel's id, and its size when it opens the first time.
pub const PANEL: &str = "plugin_market";
pub const SIZE: [f32; 2] = [1060.0, 720.0];

/// Registers the panel and the question before code is installed. The app makes the
/// [`Service`] with [`Service::start`] once it has its folders.
pub struct MarketUiModule;

impl AppModule for MarketUiModule {
    fn name(&self) -> &str {
        "bae-ui-market"
    }

    fn build(&self, app: &mut AppBuilder) {
        bae_market::register_words();
        bae_ui::i18n::register(words::ZH);
        app.register(
            PANEL,
            PanelKind::new("Plug-in Market", |spawn| {
                Box::new(panel::MarketPanel::new(spawn.state))
            }),
        )
        .expect("the plug-in market is registered once");
        app.register_arc::<dyn DialogHost>("bae-ui-market", Arc::new(Host))
            .expect("bae-ui-market registers one dialog host");
    }
}

struct Host;

impl DialogHost for Host {
    fn is_open(&self, resources: &bae_app::Resources) -> bool {
        (resources.get::<Arc<Service>>()).is_some_and(|s| s.state().asked.is_some())
    }

    fn ui(&self, ctx: &egui::Context, cx: &mut PanelContext<'_>) {
        if let Some(service) = cx.resources.get::<Arc<Service>>() {
            ask::ui(ctx, service);
        }
    }
}
