//! linmbc: the window. Profiles and mappings are files the daemon reads; on/off
//! and the live state go over D-Bus to linmbc-daemon (started if missing).

use linmbc_core::profile::profiles_dir;
use linmbc_gui::client::Client;
use linmbc_gui::i18n;
use linmbc_gui::settings::{load_settings, settings_path};
use linmbc_gui::store::ProfileStore;
use linmbc_gui::ui::LinmbcApp;

/// Wayland app id: matches packaging/linmbc.desktop, so the taskbar shows the icon.
const APP_ID: &str = "linmbc";

fn main() -> eframe::Result {
    let path = settings_path();
    let settings = load_settings(&path);
    i18n::set_language(&i18n::resolve(&settings.language, &i18n::system_locale()));
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_app_id(APP_ID)
            .with_title(i18n::tr("app.title"))
            // the button table fits every language at this width (Japanese needs
            // 1083 px, measured with `cargo xtask screenshots` on 2026-12-02)
            .with_inner_size([1100.0, 620.0]),
        ..Default::default()
    };
    eframe::run_native(
        APP_ID,
        options,
        Box::new(move |cc| {
            egui_extras::install_image_loaders(&cc.egui_ctx);
            let ctx = cc.egui_ctx.clone();
            let client = Client::spawn(move || ctx.request_repaint());
            let store = ProfileStore::new(profiles_dir());
            Ok(Box::new(LinmbcApp::new(client, store, settings, path)))
        }),
    )
}
