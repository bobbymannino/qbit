use gpui_kit::{application, component::init};

use crate::{
    assets::AppAssets,
    consts::{APP_BUNDLE_ID, APP_TITLE},
    notifications::Notifications,
    runtime::Tokio,
    tray::Tray,
    update::Updater,
    windows::{Session, SettingsWindow},
};

mod add_magnet;
mod assets;
mod consts;
mod credentials;
mod details_panel;
mod format;
mod hotkeys;
mod notifications;
mod prefs;
mod runtime;
mod session;
mod speed_limits;
mod startup;
#[cfg(test)]
mod test_support;
mod theme;
mod torrent_table;
mod tray;
mod update;
mod windows;

/// Run the desktop application.
pub fn run() {
    let app = application().with_assets(AppAssets);
    // Clicking the Dock icon with only the tray icon left opens the main window again.
    app.on_reopen(|cx| {
        if Tray::is_watching(cx) {
            Tray::open_main_window(cx);
        }
    });
    app.run(|cx| {
        // Before any window or notification, so Windows attributes them to the app.
        cx.set_app_identity(APP_BUNDLE_ID, APP_TITLE);
        init(cx);
        hotkeys::init(cx);
        Tray::init(cx);
        Notifications::init(cx);

        if let Err(err) = Tokio::init(cx) {
            eprintln!("Failed to start the async runtime: {err}");
        }

        if let Err(err) = theme::init(cx) {
            eprintln!("Failed to load the Catppuccin theme: {err}");
        }

        // Quit once only the settings window (or nothing) is left, so it doesn't keep the
        // app running after the main window closes, unless the tray icon carries on. Logging in or out opens the next
        // window before closing the old one, so that doesn't count.
        cx.on_window_closed(|cx, closed| {
            // Closing the main window while logged in leaves the app running in the menu
            // bar, if the tray icon is on.
            let session = Session::current(cx).filter(|session| session.window().window_id() == closed);
            if let Some(credentials) = session.map(|session| session.credentials.clone())
                && Tray::keep_watching(credentials, cx)
            {
                return;
            }
            if Tray::is_watching(cx) {
                return;
            }

            let settings = SettingsWindow::handle(cx);
            if cx.windows().iter().all(|handle| Some(*handle) == settings) {
                cx.quit();
            }
        })
        .detach();

        startup::start(cx);
        Updater::check_in_background(cx);
    });
}
