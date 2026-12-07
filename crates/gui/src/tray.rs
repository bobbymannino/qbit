//! The menu bar item showing how many torrents are downloading and uploading.
//!
//! Only on macOS: the other platforms' trays need an event loop gpui doesn't run.

use std::time::Duration;

use gpui_kit::{App, AsyncApp, Global, Task};
use qbittorrent::{Client, Error, Torrent, TorrentState};

use crate::{
    credentials::Credentials,
    format::{format_eta, format_rate},
    notifications::Notifications,
    prefs::Prefs,
    runtime::Tokio,
    session::login,
    windows::{LoginWindow, MainWindow, Session},
};

/// How often the torrents are fetched for the tray icon while the main window is closed.
const WATCH_INTERVAL: Duration = Duration::from_secs(2);

/// How long to wait before logging in again after a failed login, so a bad password
/// can't hammer the server into banning this IP.
const LOGIN_RETRY_INTERVAL: Duration = Duration::from_secs(60);

/// Whether the tray icon is wanted, and the icon itself while it's showing.
#[derive(Default)]
pub struct Tray {
    enabled: bool,
    /// Keeps the icon up to date while the main window is closed.
    watch: Option<Watch>,
    /// Shown once there are torrents to count; gone while logged out or turned off.
    #[cfg(target_os = "macos")]
    icon: Option<icon::Icon>,
    /// Handles clicks on the dropdown's "Open" and "Quit".
    #[cfg(target_os = "macos")]
    _menu_events: Option<Task<()>>,
}

impl Global for Tray {}

/// Fetching the torrents for the tray icon in place of the closed main window.
struct Watch {
    credentials: Credentials,
    /// Logged in, once it is; handed to the main window when it opens again.
    client: Option<Client>,
    /// Stopped when dropped.
    _task: Task<()>,
}

impl Tray {
    /// Whether this platform has a tray icon to turn on.
    pub const SUPPORTED: bool = cfg!(target_os = "macos");

    /// Load whether the tray icon is turned on.
    pub fn init(cx: &mut App) {
        cx.set_global(Self {
            enabled: Self::SUPPORTED && Prefs::load().tray_icon,
            watch: None,
            #[cfg(target_os = "macos")]
            icon: None,
            #[cfg(target_os = "macos")]
            _menu_events: Some(icon::handle_menu_events(cx)),
        });
    }

    /// Whether the tray icon is turned on.
    pub fn is_enabled(cx: &App) -> bool {
        cx.try_global::<Self>().is_some_and(|tray| tray.enabled)
    }

    /// Whether the tray icon is what's keeping the app running, with the main window closed.
    pub fn is_watching(cx: &App) -> bool {
        cx.try_global::<Self>().is_some_and(|tray| tray.watch.is_some())
    }

    /// Turn the tray icon on or off, and remember that for next launch.
    ///
    /// Once on, it appears with the next refresh of the torrents.
    pub fn set_enabled(enabled: bool, cx: &mut App) {
        Prefs::update(|prefs| prefs.tray_icon = enabled);
        let tray = cx.default_global::<Self>();
        tray.enabled = enabled;
        if !enabled {
            tray.watch = None;
            tray.hide();
        }
    }

    /// Count `torrents` in the tray icon, showing it if it's turned on.
    #[cfg_attr(
        not(target_os = "macos"),
        expect(clippy::needless_pass_by_ref_mut, reason = "only macOS has an icon to update")
    )]
    pub fn show(torrents: &[Torrent], cx: &mut App) {
        if !Self::is_enabled(cx) {
            return;
        }
        let title = title(&Counts::of(torrents));
        let rows = rows(torrents);
        #[cfg(target_os = "macos")]
        {
            let tray = cx.default_global::<Self>();
            if tray.icon.is_none() {
                tray.icon = icon::Icon::new();
            }
            if let Some(icon) = &mut tray.icon {
                icon.set_title(&title);
                icon.set_rows(&rows);
            }
        }
        #[cfg(not(target_os = "macos"))]
        let _ = (title, rows);
    }

    /// Remove the tray icon until there are torrents to count again, e.g. after logging out.
    pub fn clear(cx: &mut App) {
        if cx.has_global::<Self>() {
            let tray = cx.global_mut::<Self>();
            tray.watch = None;
            tray.hide();
        }
    }

    /// Keep the tray icon counting the torrents of whoever's logged in with `credentials`
    /// once the main window has closed, if it's turned on, so the app keeps running in
    /// the menu bar.
    ///
    /// Returns whether it did.
    pub fn keep_watching(credentials: Credentials, cx: &mut App) -> bool {
        if !Self::is_enabled(cx) {
            return false;
        }
        let Some(runtime) = Tokio::handle(cx) else { return false };
        let task = cx.spawn({
            let credentials = credentials.clone();
            async move |cx| Self::watch(credentials, runtime, &*cx).await
        });
        cx.global_mut::<Self>().watch = Some(Watch {
            credentials,
            client: None,
            _task: task,
        });
        true
    }

    /// Fetch the torrents into the tray icon every [`WATCH_INTERVAL`], logging in first,
    /// until the watch is dropped.
    #[expect(
        clippy::future_not_send,
        reason = "it runs on gpui's foreground executor, not across threads"
    )]
    async fn watch(credentials: Credentials, runtime: tokio::runtime::Handle, cx: &AsyncApp) {
        let mut client: Option<Client> = None;
        loop {
            let current = if let Some(current) = &client {
                current.clone()
            } else {
                match runtime.spawn(login(credentials.clone())).await {
                    Ok(Ok(logged_in)) => {
                        cx.update(|cx| {
                            if let Some(watch) = &mut cx.global_mut::<Self>().watch {
                                watch.client = Some(logged_in.clone());
                            }
                        });
                        client = Some(logged_in.clone());
                        logged_in
                    }
                    Ok(Err(message)) => {
                        eprintln!("Couldn't log in for the menu bar icon: {message}");
                        cx.background_executor().timer(LOGIN_RETRY_INTERVAL).await;
                        continue;
                    }
                    Err(err) => {
                        eprintln!("Login task failed: {err}");
                        cx.background_executor().timer(LOGIN_RETRY_INTERVAL).await;
                        continue;
                    }
                }
            };

            match runtime.spawn(async move { current.torrents().await }).await {
                Ok(Ok(torrents)) => cx.update(|cx| {
                    Self::show(&torrents, cx);
                    Notifications::observe(&torrents, cx);
                }),
                // The session expired; log in again next time round.
                Ok(Err(Error::NotLoggedIn)) => client = None,
                Ok(Err(err)) => eprintln!("Couldn't refresh the menu bar icon: {err}"),
                Err(err) => eprintln!("Torrent task failed: {err}"),
            }
            cx.background_executor().timer(WATCH_INTERVAL).await;
        }
    }

    /// Bring the main window forward, opening it again if the tray icon is all that's left.
    pub fn open_main_window(cx: &mut App) {
        cx.activate(true);
        if let Some(session) = Session::current(cx) {
            let window = session.window();
            if let Err(err) = window.update(cx, |_, window, _| window.activate_window()) {
                eprintln!("Failed to focus the main window: {err}");
            }
            return;
        }
        if !cx.has_global::<Self>() {
            return;
        }
        let Some(watch) = cx.global_mut::<Self>().watch.take() else { return };
        let Watch {
            credentials, client, ..
        } = watch;
        if let Some(client) = client {
            Self::open_with(cx, credentials, Ok(client));
            return;
        }
        let Some(runtime) = Tokio::handle(cx) else { return };
        cx.spawn(async move |cx| {
            let logged_in = match runtime.spawn(login(credentials.clone())).await {
                Ok(result) => result,
                Err(err) => Err(format!("Login task failed: {err}")),
            };
            cx.update(|cx| Self::open_with(cx, credentials, logged_in));
        })
        .detach();
    }

    /// Open the main window with `client`, or the login window with why there isn't one.
    fn open_with(cx: &mut App, credentials: Credentials, client: Result<Client, String>) {
        let opening = client.map(|client| MainWindow::open(cx, credentials.clone(), client));
        cx.spawn(async move |cx| {
            let message = match opening {
                Ok(opening) => match opening.await {
                    Ok(_) => return,
                    Err(err) => format!("Couldn't open the main window: {err}"),
                },
                Err(message) => message,
            };
            let opening = cx.update(|cx| LoginWindow::open(cx, Some(credentials), true, Some(message.into())));
            if let Err(err) = opening.await {
                eprintln!("Failed to open the login window: {err}");
            }
        })
        .detach();
    }

    #[cfg(target_os = "macos")]
    fn hide(&mut self) {
        self.icon = None;
    }

    #[cfg(not(target_os = "macos"))]
    #[expect(
        clippy::unused_self,
        clippy::needless_pass_by_ref_mut,
        reason = "matches the macOS version, which removes the icon"
    )]
    const fn hide(&mut self) {}
}

/// How many torrents are moving data each way.
#[derive(Debug, Default, PartialEq, Eq)]
struct Counts {
    downloads: usize,
    uploads: usize,
}

impl Counts {
    fn of(torrents: &[Torrent]) -> Self {
        Self {
            downloads: torrents.iter().filter(|torrent| is_download(torrent)).count(),
            uploads: torrents.iter().filter(|torrent| is_upload(torrent)).count(),
        }
    }
}

/// Whether `torrent` is still downloading, or waiting to.
const fn is_download(torrent: &Torrent) -> bool {
    torrent.state.is_downloading()
}

/// Whether `torrent` is seeding to someone right now, as opposed to waiting for peers.
const fn is_upload(torrent: &Torrent) -> bool {
    matches!(torrent.state, TorrentState::Uploading | TorrentState::ForcedUp)
}

/// The text beside the tray icon, e.g. `↓2 ↑5`, leaving out a direction with nothing in it.
fn title(counts: &Counts) -> String {
    let parts = [("↓", counts.downloads), ("↑", counts.uploads)];
    let shown: Vec<String> = parts
        .iter()
        .filter(|(_, count)| *count > 0)
        .map(|(arrow, count)| format!("{arrow}{count}"))
        .collect();
    if shown.is_empty() {
        // Nothing moving; the arrows alone keep the icon findable.
        "⇅".to_owned()
    } else {
        shown.join(" ")
    }
}

/// Longest torrent name shown in the dropdown before it's cut short.
const MAX_NAME_CHARS: usize = 40;

/// How many blocks wide a progress bar in the dropdown is.
const BAR_WIDTH: u8 = 10;

/// A line in the tray icon's dropdown.
// Only drawn on macOS, the one platform with a tray icon.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Debug, PartialEq, Eq)]
enum Row {
    /// A section's name, e.g. "Downloading".
    Heading(&'static str),
    /// A torrent, by hash, and what it's doing.
    Torrent { hash: String, text: String },
    /// A line between sections.
    Separator,
    /// Something to do from the dropdown.
    Action(Action),
}

/// What the dropdown's buttons do, by their menu item IDs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Open,
    Settings,
    CheckForUpdates,
    Quit,
}

// Only used by the dropdown, which only macOS has.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
impl Action {
    /// Every action, in the order the dropdown shows them.
    const ALL: [Self; 4] = [Self::Open, Self::Settings, Self::CheckForUpdates, Self::Quit];

    const fn id(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Settings => "settings",
            Self::CheckForUpdates => "check-for-updates",
            Self::Quit => "quit",
        }
    }

    const fn label(self) -> &'static str {
        match self {
            Self::Open => "Open qBit",
            Self::Settings => "Settings…",
            Self::CheckForUpdates => "Check for Updates…",
            Self::Quit => "Quit qBit",
        }
    }

    fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|action| action.id() == id)
    }
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
impl Row {
    /// What identifies this row between refreshes, so only its text needs changing.
    fn key(&self) -> &str {
        match self {
            Self::Heading(heading) => heading,
            Self::Torrent { hash, .. } => hash,
            Self::Separator => "",
            Self::Action(action) => action.id(),
        }
    }
}

/// The dropdown's lines: each torrent downloading with its progress and ETA, then each uploading.
fn rows(torrents: &[Torrent]) -> Vec<Row> {
    let sorted = |keep: fn(&Torrent) -> bool| {
        let mut kept: Vec<&Torrent> = torrents.iter().filter(|torrent| keep(torrent)).collect();
        kept.sort_by_cached_key(|torrent| torrent.name.to_lowercase());
        kept
    };
    let downloads = sorted(is_download);
    let uploads = sorted(is_upload);

    let mut rows = Vec::new();
    if !downloads.is_empty() {
        rows.push(Row::Heading("Downloading"));
        rows.extend(downloads.into_iter().map(|torrent| Row::Torrent {
            hash: torrent.hash.clone(),
            text: format!(
                "{} {:.0}%  {} — ↓ {} · {} left",
                progress_bar(torrent.progress),
                // Floored, so it only says 100% once it's done.
                (torrent.progress * 100.0).floor(),
                short_name(&torrent.name),
                format_rate(torrent.dlspeed),
                format_eta(torrent.eta)
            ),
        }));
    }
    if !uploads.is_empty() {
        if !rows.is_empty() {
            rows.push(Row::Separator);
        }
        rows.push(Row::Heading("Uploading"));
        rows.extend(uploads.into_iter().map(|torrent| Row::Torrent {
            hash: torrent.hash.clone(),
            text: format!("{} — ↑ {}", short_name(&torrent.name), format_rate(torrent.upspeed)),
        }));
    }
    if rows.is_empty() {
        rows.push(Row::Heading("Nothing downloading or uploading"));
    }
    rows.extend([
        Row::Separator,
        Row::Action(Action::Open),
        Row::Action(Action::Settings),
        Row::Action(Action::CheckForUpdates),
        Row::Separator,
        Row::Action(Action::Quit),
    ]);
    rows
}

/// `progress` (`0.0` to `1.0`) drawn in blocks, e.g. `▰▰▰▱▱▱▱▱▱▱`.
fn progress_bar(progress: f64) -> String {
    let filled = progress * f64::from(BAR_WIDTH);
    (0..BAR_WIDTH)
        .map(|block| if f64::from(block) + 0.5 < filled { '▰' } else { '▱' })
        .collect()
}

/// `name`, cut short with `…` if it's longer than [`MAX_NAME_CHARS`].
fn short_name(name: &str) -> String {
    let mut chars = name.chars();
    let mut short: String = chars.by_ref().take(MAX_NAME_CHARS).collect();
    if chars.next().is_some() {
        short.push('…');
    }
    short
}

#[cfg(target_os = "macos")]
mod icon {
    use std::time::Duration;

    use gpui_kit::{App, Task};
    use tray_icon::{
        TrayIcon, TrayIconBuilder,
        menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    };

    use super::{Action, Row, Tray};
    use crate::{update::Updater, windows::SettingsWindow};

    /// How often clicks in the dropdown are checked for.
    const MENU_EVENT_INTERVAL: Duration = Duration::from_millis(100);

    /// Act on clicks in the dropdown for as long as the returned task lives.
    ///
    /// They arrive on a channel the menu fills from outside gpui, so it's checked
    /// for new ones every [`MENU_EVENT_INTERVAL`].
    pub fn handle_menu_events(cx: &App) -> Task<()> {
        cx.spawn(async move |cx| {
            loop {
                cx.background_executor().timer(MENU_EVENT_INTERVAL).await;
                while let Ok(event) = MenuEvent::receiver().try_recv() {
                    match Action::from_id(event.id().as_ref()) {
                        Some(Action::Open) => cx.update(Tray::open_main_window),
                        Some(Action::Settings) => cx.update(|cx| {
                            cx.activate(true);
                            SettingsWindow::show(cx);
                        }),
                        Some(Action::CheckForUpdates) => cx.update(|cx| {
                            cx.activate(true);
                            SettingsWindow::show_updates(cx);
                            Updater::check(cx);
                        }),
                        Some(Action::Quit) => cx.update(|cx| cx.quit()),
                        None => {}
                    }
                }
            }
        })
    }

    /// The menu bar item, removed when dropped.
    pub struct Icon {
        tray: TrayIcon,
        title: String,
        /// The dropdown's rows by key, with the item showing each.
        rows: Vec<(String, Option<MenuItem>)>,
    }

    impl Icon {
        /// Add an empty item to the menu bar, or `None` (and log why) if it can't be.
        pub fn new() -> Option<Self> {
            match TrayIconBuilder::new().with_tooltip("qBit").build() {
                Ok(tray) => Some(Self {
                    tray,
                    title: String::new(),
                    rows: Vec::new(),
                }),
                Err(err) => {
                    eprintln!("Couldn't add the menu bar icon: {err}");
                    None
                }
            }
        }

        /// Show `title` in the menu bar, if it isn't already.
        pub fn set_title(&mut self, title: &str) {
            if self.title != title {
                self.tray.set_title(Some(title));
                title.clone_into(&mut self.title);
            }
        }

        /// Show `rows` in the dropdown.
        ///
        /// While the same rows are shown (e.g. only progress changed), their text is
        /// updated in place, so an open dropdown keeps up instead of being replaced.
        pub fn set_rows(&mut self, rows: &[Row]) {
            let same =
                self.rows.len() == rows.len() && self.rows.iter().zip(rows).all(|((key, _), row)| key == row.key());
            if same {
                for ((_, item), row) in self.rows.iter().zip(rows) {
                    if let (Some(item), Row::Torrent { text, .. }) = (item, row)
                        && item.text() != *text
                    {
                        item.set_text(text);
                    }
                }
                return;
            }

            let menu = Menu::new();
            let mut shown = Vec::with_capacity(rows.len());
            for row in rows {
                let (appended, item) = match row {
                    Row::Heading(heading) => {
                        let item = MenuItem::new(heading, false, None);
                        (menu.append(&item), None)
                    }
                    // Enabled, so the text isn't greyed out; clicking one does nothing.
                    Row::Torrent { text, .. } => {
                        let item = MenuItem::new(text, true, None);
                        (menu.append(&item), Some(item))
                    }
                    Row::Separator => (menu.append(&PredefinedMenuItem::separator()), None),
                    Row::Action(action) => {
                        let item = MenuItem::with_id(action.id(), action.label(), true, None);
                        (menu.append(&item), None)
                    }
                };
                if let Err(err) = appended {
                    eprintln!("Couldn't add to the menu bar icon's dropdown: {err}");
                }
                shown.push((row.key().to_owned(), item));
            }
            self.tray.set_menu(Some(Box::new(menu)));
            self.rows = shown;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, Counts, MAX_NAME_CHARS, Row, progress_bar, rows, short_name, title};

    #[test]
    fn finds_each_action_by_its_id() {
        for action in Action::ALL {
            assert_eq!(Action::from_id(action.id()), Some(action));
        }
        assert_eq!(Action::from_id("nope"), None);
    }

    #[test]
    fn ends_the_dropdown_with_its_actions() {
        let rows = rows(&[]);
        let actions: Vec<Action> = rows
            .iter()
            .filter_map(|row| match row {
                Row::Action(action) => Some(*action),
                _ => None,
            })
            .collect();
        assert_eq!(actions, Action::ALL);
        assert_eq!(rows.last(), Some(&Row::Action(Action::Quit)));
    }

    #[test]
    fn shows_both_directions() {
        assert_eq!(
            title(&Counts {
                downloads: 2,
                uploads: 5
            }),
            "↓2 ↑5"
        );
    }

    #[test]
    fn hides_a_direction_with_nothing_in_it() {
        assert_eq!(
            title(&Counts {
                downloads: 3,
                uploads: 0
            }),
            "↓3"
        );
        assert_eq!(
            title(&Counts {
                downloads: 0,
                uploads: 1
            }),
            "↑1"
        );
    }

    #[test]
    fn shows_just_the_arrows_when_idle() {
        assert_eq!(title(&Counts::default()), "⇅");
    }

    #[test]
    fn draws_progress_in_blocks() {
        assert_eq!(progress_bar(0.0), "▱▱▱▱▱▱▱▱▱▱");
        assert_eq!(progress_bar(0.34), "▰▰▰▱▱▱▱▱▱▱");
        assert_eq!(progress_bar(1.0), "▰▰▰▰▰▰▰▰▰▰");
    }

    #[test]
    fn cuts_long_names_short() {
        assert_eq!(short_name("Ubuntu"), "Ubuntu");
        let long = "é".repeat(MAX_NAME_CHARS + 5);
        let short = short_name(&long);
        assert_eq!(short.chars().count(), MAX_NAME_CHARS + 1);
        assert!(short.ends_with('…'));
    }
}
