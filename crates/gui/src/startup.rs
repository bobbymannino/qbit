use gpui_kit::{App, SharedString};

use crate::{
    credentials::Credentials,
    runtime::Tokio,
    session::login,
    windows::{LoginWindow, MainWindow},
};

/// Open the first window.
///
/// With saved credentials, log in before showing anything, so a logged-in user goes
/// straight to the [`MainWindow`] without the login form flashing up first. Without
/// them, or if that login fails, show the [`LoginWindow`].
pub fn start(cx: &mut App) {
    let saved = match Credentials::load() {
        Ok(Some(saved)) => saved,
        Ok(None) => return show_login(cx, None, false, None),
        Err(message) => return show_login(cx, None, false, Some(message.into())),
    };

    let Some(runtime) = Tokio::handle(cx) else {
        let message = "The async runtime failed to start".into();
        return show_login(cx, Some(saved), true, Some(message));
    };

    cx.spawn(async move |cx| {
        let result = match runtime.spawn(login(saved.clone())).await {
            Ok(result) => result,
            Err(err) => Err(format!("Login task failed: {err}")),
        };

        let message = match result {
            Ok(client) => match cx.update(|cx| MainWindow::open(cx, saved.clone(), client)).await {
                Ok(_) => return,
                Err(err) => format!("Couldn't open the main window: {err}"),
            },
            Err(message) => message,
        };
        cx.update(|cx| show_login(cx, Some(saved), true, Some(message.into())));
    })
    .detach();
}

/// Show the login form; quit if even that can't open, since there'd be no window at all.
fn show_login(cx: &mut App, prefill: Option<Credentials>, prefill_is_saved: bool, message: Option<SharedString>) {
    let opening = LoginWindow::open(cx, prefill, prefill_is_saved, message);
    cx.spawn(async move |cx| {
        if let Err(err) = opening.await {
            eprintln!("Failed to open the login window: {err}");
            cx.update(|cx| cx.quit());
        }
    })
    .detach();
}
