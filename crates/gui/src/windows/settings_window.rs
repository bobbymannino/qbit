use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AppContext as _, Context, Entity, Global, Render, SharedString, Size,
    Subscription, TitlebarOptions, Window, WindowBounds, WindowOptions,
    assets::IconName,
    base::{StyledExt as _, h_flex, v_flex},
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _,
        button::{Button, ButtonVariants as _},
        input::{Input, InputEvent, InputState},
        switch::Switch,
        tab::{Tab, TabBar},
    },
    div,
    prelude::*,
    px,
};

use crate::{
    consts::{APP_ID, APP_TITLE, APP_VERSION, NEW_ISSUE_URL, RELEASES_URL, REPO_URL},
    notifications::Notifications,
    runtime::Tokio,
    speed_limits::{Direction, Limits, SpeedLimits},
    tray::Tray,
    update::{Status, Updater},
    windows::{CurrentSession, LatestTransfer, OpenableWindow, Session, client_title_bar},
};

/// Width of the share ratio limit input.
const SHARE_RATIO_INPUT_WIDTH: f32 = 96.0;

/// Width of the global speed limit inputs, which have room for a `KiB/s` suffix.
const SPEED_LIMIT_INPUT_WIDTH: f32 = 140.0;

/// What the global speed limit inputs are filled in for.
const SPEED_LIMITS_KEY: &str = "global";

/// A tab of the settings window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Category {
    #[default]
    General,
    Transfers,
    Account,
    About,
}

impl Category {
    /// Every category, in tab order.
    const ALL: [Self; 4] = [Self::General, Self::Transfers, Self::Account, Self::About];

    const fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Transfers => "Transfers",
            Self::Account => "Account",
            Self::About => "About",
        }
    }

    /// This category's position in [`Category::ALL`].
    fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|category| *category == self)
            .unwrap_or_default()
    }
}

/// The app's settings, in a tab per category.
pub struct SettingsWindow {
    /// The tab being shown.
    category: Category,
    /// The global download and upload speed limits, as also set from the main window's status bar.
    speed_limits: SpeedLimits,
    share_ratio: ShareRatio,
    _subscriptions: Vec<Subscription>,
}

/// The global share ratio limit, as set in qBittorrent.
struct ShareRatio {
    input: Entity<InputState>,
    /// Whether `current` has been loaded from qBittorrent.
    loaded: bool,
    /// The limit qBittorrent last reported; `None` for no limit.
    current: Option<f64>,
    /// Whether the input should be filled in from `current` on the next render.
    refill: bool,
    /// Whether a new limit is being sent.
    sending: bool,
    /// What went wrong loading or saving the limit, if anything.
    error: Option<SharedString>,
    /// Tells loads apart, so only the latest one (e.g. after logging in again) is kept.
    load_id: u64,
}

/// The open settings window, if any, so there's only ever one.
#[derive(Default)]
struct OpenSettings(Option<AnyWindowHandle>);

/// Whether the settings window is being opened, so asking again meanwhile doesn't open
/// a second one.
#[derive(Default)]
struct OpeningSettings(bool);

impl Global for OpeningSettings {}

impl Global for OpenSettings {}

impl SettingsWindow {
    /// The settings window, if it's open.
    pub fn handle(cx: &App) -> Option<AnyWindowHandle> {
        cx.try_global::<OpenSettings>().and_then(|open| open.0)
    }

    /// Open the settings window; if it's already open, focus it, or close it if it's
    /// already focused. There's only ever one.
    pub fn toggle(cx: &mut App) {
        let close = Self::handle(cx).is_some_and(|handle| cx.active_window() == Some(handle));
        Self::open_or(cx, close);
    }

    /// Open the settings window, or focus it if it's already open.
    pub fn show(cx: &mut App) {
        Self::open_or(cx, false);
    }

    /// Open the settings window on the General tab, where updates are checked for, or
    /// bring it forward and switch to that tab if it's already open.
    // Only the menu bar icon's dropdown, which only macOS has, offers this.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub fn show_updates(cx: &mut App) {
        Self::show(cx);
        let Some(handle) = Self::handle(cx).and_then(|handle| handle.downcast::<Self>()) else {
            return;
        };
        // Deferred like focusing it, in case the window is being updated right now.
        cx.defer(move |cx| {
            if let Err(err) = handle.update(cx, |this, _, cx| this.select(Category::General, cx)) {
                eprintln!("Failed to update the settings window: {err}");
            }
        });
    }

    /// Open the settings window; if it's already open, close it when `close` is set,
    /// otherwise focus it.
    fn open_or(cx: &mut App, close: bool) {
        let Some(handle) = Self::handle(cx) else {
            if cx.try_global::<OpeningSettings>().is_some_and(|opening| opening.0) {
                return;
            }
            cx.set_global(OpeningSettings(true));
            let opening = Self::open_window(cx, Self::new);
            cx.spawn(async move |cx| {
                let opened = opening.await;
                cx.update(|cx| {
                    cx.set_global(OpeningSettings(false));
                    match opened {
                        Ok(handle) => cx.set_global(OpenSettings(Some(handle))),
                        Err(err) => eprintln!("Failed to open the settings window: {err}"),
                    }
                });
            })
            .detach();
            return;
        };

        // Deferred, because a hotkey pressed in the settings window runs while that window
        // is being updated, and it can't be updated again from inside that.
        cx.defer(move |cx| {
            let result = handle.update(cx, |_, window, _| {
                if close {
                    window.remove_window();
                } else {
                    window.activate_window();
                }
            });
            if let Err(err) = result {
                eprintln!("Failed to update the settings window: {err}");
            }
        });
    }

    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Unlimited")
                .validate(|text, _| is_partial_ratio(text))
        });
        let commit_on_enter_or_leave = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                this.commit_share_ratio(cx);
            }
        });

        let speed_limits = SpeedLimits::new(window, cx);
        let commit_speed_limits = speed_limits.subscribe(window, cx, |this: &mut Self, direction, cx| {
            this.commit_speed_limit(direction, cx);
        });

        let mut this = Self {
            category: Category::default(),
            speed_limits,
            share_ratio: ShareRatio {
                input,
                loaded: false,
                current: None,
                refill: false,
                sending: false,
                error: None,
                load_id: 0,
            },
            _subscriptions: [
                // Forget this window in `OpenSettings` once it's gone.
                cx.on_release(|_, cx| cx.set_global(OpenSettings(None))),
                // Redraw when logging in or out, so the account section follows, and
                // load the share ratio limit of whoever is logged in now.
                cx.observe_global::<CurrentSession>(|this, cx| {
                    this.load_share_ratio(cx);
                    cx.notify();
                }),
                // Redraw as an update check or install goes on.
                cx.observe_global::<Updater>(|_, cx| cx.notify()),
                // Redraw when the tray icon is turned on or off.
                cx.observe_global::<Tray>(|_, cx| cx.notify()),
                // Redraw when notifications are turned on or off.
                cx.observe_global::<Notifications>(|_, cx| cx.notify()),
                // Redraw as the main window fetches the global speed limits.
                cx.observe_global::<LatestTransfer>(|_, cx| cx.notify()),
                commit_on_enter_or_leave,
            ]
            .into_iter()
            .chain(commit_speed_limits)
            .collect(),
        };
        this.load_share_ratio(cx);
        this
    }
}

impl OpenableWindow for SettingsWindow {
    fn window_options(cx: &App) -> WindowOptions {
        WindowOptions {
            app_id: Some(APP_ID.into()),
            titlebar: Some(TitlebarOptions {
                title: Some(format!("{APP_TITLE} — Settings").into()),
                ..Default::default()
            }),
            window_bounds: Some(WindowBounds::centered(None, Size::new(px(480.0), px(400.0)), cx)),
            is_resizable: false,
            ..Default::default()
        }
    }
}

impl SettingsWindow {
    /// Who's logged in, with a button to log out; `None` while nobody is.
    fn render_account(cx: &App) -> Option<impl IntoElement> {
        let session = Session::current(cx)?;
        let theme = cx.theme();
        let who = format!("{} on {}", session.credentials.username, session.credentials.host);

        Some(
            h_flex()
                .justify_between()
                .gap_4()
                .child(
                    v_flex()
                        .min_w_0()
                        .gap_1()
                        .child(div().text_sm().font_medium().child("Account"))
                        .child(div().text_sm().text_color(theme.muted_foreground).truncate().child(who)),
                )
                .child(
                    Button::new("log-out")
                        .danger()
                        .label("Log out")
                        .icon(IconName::LogOut)
                        .small()
                        .on_click(|_, _, cx| Session::log_out(cx)),
                ),
        )
    }
}

impl SettingsWindow {
    /// Checking for a newer release, and installing it.
    fn render_updates(cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let status = Updater::status(cx);

        let message: SharedString = match &status {
            Status::Idle => "Check GitHub for a newer version.".into(),
            Status::Checking => "Checking for updates…".into(),
            Status::UpToDate => format!("You're on the latest version, v{APP_VERSION}.").into(),
            Status::Available(release) => format!("v{} is available.", release.version).into(),
            Status::Installing(version) => format!("Downloading and installing v{version}…").into(),
            Status::Failed(message) => message.clone(),
        };

        let check = |label: &'static str| {
            Button::new("check-for-updates")
                .label(label)
                .small()
                .on_click(|_, _, cx| Updater::check(cx))
        };
        let button = match &status {
            Status::Idle => check("Check for updates"),
            Status::UpToDate | Status::Failed(_) => check("Check again"),
            Status::Checking => check("Checking…").loading(true).disabled(true),
            Status::Available(_) => Button::new("install-update")
                .primary()
                .label("Install and restart")
                .small()
                .on_click(|_, _, cx| Updater::install(cx)),
            Status::Installing(_) => Button::new("install-update")
                .primary()
                .label("Installing…")
                .small()
                .loading(true)
                .disabled(true),
        };

        let whats_new = match &status {
            Status::Available(release) => {
                let url = release.url.clone();
                Some(
                    Button::new("whats-new")
                        .link()
                        .label("What's new")
                        .small()
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                )
            }
            _ => None,
        };

        h_flex()
            .justify_between()
            .gap_4()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(div().text_sm().font_medium().child("Updates"))
                    .child(
                        h_flex()
                            .gap_2()
                            .text_sm()
                            .text_color(if matches!(status, Status::Failed(_)) {
                                theme.danger
                            } else {
                                theme.muted_foreground
                            })
                            .child(message)
                            .children(whats_new),
                    ),
            )
            .child(button)
    }
}

impl SettingsWindow {
    /// A switch for the menu bar icon; `None` where there's no tray to put it in.
    fn render_tray(cx: &App) -> Option<impl IntoElement> {
        if !Tray::SUPPORTED {
            return None;
        }
        let theme = cx.theme();

        Some(
            h_flex()
                .justify_between()
                .gap_4()
                .child(
                    v_flex()
                        .min_w_0()
                        .gap_1()
                        .child(div().text_sm().font_medium().child("Menu bar icon"))
                        .child(
                            div()
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .child("Show how many torrents are downloading and uploading."),
                        ),
                )
                .child(
                    Switch::new("tray-icon")
                        .accessibility_label("Menu bar icon")
                        .checked(Tray::is_enabled(cx))
                        .on_change(|checked, _, cx| Tray::set_enabled(*checked, cx)),
                ),
        )
    }
}

impl SettingsWindow {
    /// A switch for notifying when torrents finish downloading or seeding.
    fn render_notifications(cx: &App) -> impl IntoElement {
        let theme = cx.theme();

        h_flex()
            .justify_between()
            .gap_4()
            .child(
                v_flex()
                    .min_w_0()
                    .gap_1()
                    .child(div().text_sm().font_medium().child("Notifications"))
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child("Notify when a torrent finishes downloading, or seeding to its share limit."),
                    ),
            )
            .child(
                Switch::new("notifications")
                    .accessibility_label("Notifications")
                    .checked(Notifications::is_enabled(cx))
                    .on_change(|checked, _, cx| Notifications::set_enabled(*checked, cx)),
            )
    }
}

impl SettingsWindow {
    /// Fetch the logged-in session's share ratio limit; forgets it while nobody is logged in.
    fn load_share_ratio(&mut self, cx: &Context<Self>) {
        let share_ratio = &mut self.share_ratio;
        share_ratio.loaded = false;
        share_ratio.error = None;
        share_ratio.load_id = share_ratio.load_id.wrapping_add(1);
        let id = share_ratio.load_id;
        let (Some(session), Some(runtime)) = (Session::current(cx), Tokio::handle(cx)) else {
            return;
        };

        let client = session.client().clone();
        let request = runtime.spawn(async move { client.preferences().await });
        cx.spawn(async move |this, cx| {
            let loaded = match request.await {
                Ok(Ok(prefs)) => Ok(prefs.share_ratio_limit()),
                Ok(Err(err)) => Err(format!("Couldn't load the share ratio limit: {err}")),
                Err(err) => Err(format!("Loading the share ratio limit failed: {err}")),
            };
            this.update(cx, |this, cx| {
                let share_ratio = &mut this.share_ratio;
                if share_ratio.load_id != id {
                    return;
                }
                match loaded {
                    Ok(limit) => {
                        share_ratio.loaded = true;
                        share_ratio.current = limit;
                        share_ratio.refill = true;
                    }
                    Err(message) => {
                        eprintln!("{message}");
                        share_ratio.error = Some(message.into());
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Send the typed share ratio limit to qBittorrent, if it's valid and has changed.
    fn commit_share_ratio(&mut self, cx: &mut Context<Self>) {
        let share_ratio = &mut self.share_ratio;
        if !share_ratio.loaded || share_ratio.sending {
            return;
        }
        let text = share_ratio.input.read(cx).value();
        let Ok(limit) = parse_ratio(text.trim()) else {
            // Put back what qBittorrent has, e.g. after typing just ".".
            share_ratio.refill = true;
            cx.notify();
            return;
        };
        if format_ratio(limit) == format_ratio(share_ratio.current) {
            return;
        }
        let (Some(session), Some(runtime)) = (Session::current(cx), Tokio::handle(cx)) else {
            return;
        };

        let client = session.client().clone();
        let request = runtime.spawn(async move { client.set_share_ratio_limit(limit).await });
        share_ratio.sending = true;
        share_ratio.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let sent = match request.await {
                Ok(Ok(())) => Ok(()),
                Ok(Err(err)) => Err(format!("Couldn't save the share ratio limit: {err}")),
                Err(err) => Err(format!("Saving the share ratio limit failed: {err}")),
            };
            this.update(cx, |this, cx| {
                let share_ratio = &mut this.share_ratio;
                share_ratio.sending = false;
                match sent {
                    Ok(()) => share_ratio.current = limit,
                    Err(message) => {
                        eprintln!("{message}");
                        share_ratio.error = Some(message.into());
                    }
                }
                // Show the limit as saved, or put the old one back if it wasn't.
                share_ratio.refill = true;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// An input for the global share ratio limit.
    fn render_share_ratio(&mut self, window: &mut Window, cx: &mut App) -> AnyElement {
        let share_ratio = &mut self.share_ratio;
        if share_ratio.refill && share_ratio.loaded {
            share_ratio.refill = false;
            let shown = format_ratio(share_ratio.current);
            share_ratio
                .input
                .update(cx, |input, cx| input.set_value(shown, window, cx));
        }

        let theme = cx.theme();
        let (message, color) = share_ratio.error.as_ref().map_or_else(
            || {
                (
                    "Stop seeding torrents once they've uploaded this many times their size.".into(),
                    theme.muted_foreground,
                )
            },
            |error| (error.clone(), theme.danger),
        );

        h_flex()
            .justify_between()
            .gap_4()
            .child(
                v_flex()
                    .min_w_0()
                    .gap_1()
                    .child(div().text_sm().font_medium().child("Share ratio limit"))
                    .child(div().text_sm().text_color(color).child(message)),
            )
            .child(
                div().flex_none().w(px(SHARE_RATIO_INPUT_WIDTH)).child(
                    Input::new(&share_ratio.input)
                        .small()
                        .disabled(!share_ratio.loaded || share_ratio.sending),
                ),
            )
            .into_any_element()
    }
}

impl SettingsWindow {
    /// Send the typed global `direction` speed limit, if it has changed.
    fn commit_speed_limit(&mut self, direction: Direction, cx: &mut Context<Self>) {
        let Some(current) = LatestTransfer::get(cx).map(Limits::from) else { return };
        let (Some(session), Some(runtime)) = (Session::current(cx), Tokio::handle(cx)) else {
            return;
        };
        let client = session.client().clone();
        let send_limit = |limit| {
            Some(runtime.spawn(async move {
                let result = match direction {
                    Direction::Download => client.set_global_download_limit(limit).await,
                    Direction::Upload => client.set_global_upload_limit(limit).await,
                };
                result
                    .inspect_err(|err| eprintln!("Failed to set the global {direction:?} limit: {err}"))
                    .is_ok()
            }))
        };
        let Some(sent) = self.speed_limits.commit(direction, current, send_limit, cx) else {
            return;
        };

        // Keep the input disabled until qBittorrent has answered.
        cx.notify();
        cx.spawn(async move |this, cx| {
            // A failed request is logged by the task.
            let succeeded = sent.request.await.unwrap_or(false);
            this.update(cx, |this, cx| {
                this.speed_limits.finish(sent.direction, sent.id, succeeded);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Inputs for the total download and upload speed of every torrent.
    fn render_speed_limits(&mut self, window: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
        let loaded = if let Some(current) = LatestTransfer::get(cx).map(Limits::from) {
            self.speed_limits.sync(SPEED_LIMITS_KEY, current, window, cx);
            true
        } else {
            false
        };

        let theme = cx.theme();
        let row = |direction: Direction| {
            let (id, input, title, description) = match direction {
                Direction::Download => (
                    "global-download-limit",
                    &self.speed_limits.download,
                    "Download speed limit",
                    "The most every torrent may download at, together.",
                ),
                Direction::Upload => (
                    "global-upload-limit",
                    &self.speed_limits.upload,
                    "Upload speed limit",
                    "The most every torrent may upload at, together.",
                ),
            };
            h_flex()
                .justify_between()
                .gap_4()
                .child(
                    v_flex()
                        .min_w_0()
                        .gap_1()
                        .child(div().text_sm().font_medium().child(title))
                        .child(div().text_sm().text_color(theme.muted_foreground).child(description)),
                )
                .child(
                    div().flex_none().w(px(SPEED_LIMIT_INPUT_WIDTH)).child(
                        Input::new(input)
                            .id(id)
                            .suffix(div().text_xs().text_color(theme.muted_foreground).child("KiB/s"))
                            .small()
                            .disabled(!loaded || self.speed_limits.is_sending(direction)),
                    ),
                )
        };

        v_flex()
            .gap_6()
            .child(row(Direction::Download))
            .child(row(Direction::Upload))
    }

    /// Speed and share ratio limits; a note while nobody is logged in.
    fn render_transfers(&mut self, window: &mut Window, cx: &mut App) -> AnyElement {
        if Session::current(cx).is_none() {
            return Self::render_note("Log in to change transfer settings.", cx);
        }
        v_flex()
            .gap_6()
            .child(self.render_speed_limits(window, cx))
            .child(self.render_share_ratio(window, cx))
            .into_any_element()
    }
}

/// Whether `text` could be (the start of) a ratio: digits with at most one `.`.
fn is_partial_ratio(text: &str) -> bool {
    text.chars().all(|c| c.is_ascii_digit() || c == '.') && text.matches('.').count() <= 1
}

/// A typed share ratio limit; empty is no limit, and anything that isn't a ratio is an error.
fn parse_ratio(text: &str) -> Result<Option<f64>, ()> {
    if text.is_empty() {
        return Ok(None);
    }
    match text.parse::<f64>() {
        Ok(ratio) if ratio.is_finite() && ratio >= 0.0 => Ok(Some(ratio)),
        _ => Err(()),
    }
}

/// A share ratio limit as shown in the input, to two decimal places at most; empty for none.
fn format_ratio(limit: Option<f64>) -> String {
    limit.map_or_else(String::new, |ratio| {
        let text = format!("{ratio:.2}");
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    })
}

impl SettingsWindow {
    /// Links to open a bug report, feature request or test request on GitHub.
    fn render_feedback(cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        // The bug report form's version and OS fields are filled in from here.
        let bug_report = format!(
            "{NEW_ISSUE_URL}?template=bug_report.yml&version={APP_VERSION}&os={}",
            std::env::consts::OS
        );
        let feature_request = format!("{NEW_ISSUE_URL}?template=feature_request.yml");
        let test_wanted = format!("{NEW_ISSUE_URL}?template=test_wanted.yml");

        let link = |id: &'static str, label: &'static str, url: String| {
            Button::new(id)
                .link()
                .label(label)
                .small()
                .on_click(move |_, _, cx| cx.open_url(&url))
        };

        v_flex()
            .gap_1()
            .child(div().text_sm().font_medium().child("Feedback"))
            .child(
                h_flex()
                    .gap_4()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(link("report-bug", "Report a bug", bug_report))
                    .child(link("request-feature", "Request a feature", feature_request))
                    .child(link("want-test", "Ask for a test", test_wanted)),
            )
    }
}

impl SettingsWindow {
    /// Show `category`'s tab, first saving a share ratio limit typed in the one being left.
    fn select(&mut self, category: Category, cx: &mut Context<Self>) {
        if self.category == category {
            return;
        }
        if self.category == Category::Transfers {
            self.commit_speed_limit(Direction::Download, cx);
            self.commit_speed_limit(Direction::Upload, cx);
            self.commit_share_ratio(cx);
        }
        self.category = category;
        cx.notify();
    }

    /// A tab for each category.
    fn render_tabs(&self, cx: &Context<Self>) -> impl IntoElement {
        let view = cx.entity().downgrade();
        TabBar::new("settings-tabs")
            .underline()
            .px_8()
            .selected_index(self.category.index())
            .children(Category::ALL.map(|category| Tab::new().label(category.label())))
            .on_click(move |index, _, cx| {
                let Some(category) = Category::ALL.get(*index).copied() else { return };
                view.update(cx, |this, cx| this.select(category, cx)).ok();
            })
    }

    /// A muted line of text, for a tab with nothing to show.
    fn render_note(message: &'static str, cx: &App) -> AnyElement {
        div()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(message)
            .into_any_element()
    }

    /// The app's version and links, and ways to give feedback.
    fn render_about(cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let link = |id: &'static str, label: &'static str, url: &'static str| {
            Button::new(id)
                .link()
                .label(label)
                .small()
                .on_click(move |_, _, cx| cx.open_url(url))
        };

        v_flex()
            .gap_6()
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        div()
                            .text_sm()
                            .font_medium()
                            .child(format!("{APP_TITLE} v{APP_VERSION}")),
                    )
                    .child(
                        h_flex()
                            .gap_4()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(link("repo", "GitHub", REPO_URL))
                            .child(link("changelog", "Changelog", RELEASES_URL)),
                    ),
            )
            .child(Self::render_feedback(cx))
    }
}

impl Render for SettingsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.category {
            Category::General => v_flex()
                .gap_6()
                .child(Self::render_updates(cx))
                .children(Self::render_tray(cx))
                .child(Self::render_notifications(cx))
                .into_any_element(),
            Category::Transfers => self.render_transfers(window, cx),
            Category::Account => Self::render_account(cx).map_or_else(
                || Self::render_note("Not logged in.", cx),
                IntoElement::into_any_element,
            ),
            Category::About => Self::render_about(cx).into_any_element(),
        };
        let tabs = self.render_tabs(cx);
        let theme = cx.theme();

        v_flex()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .children(client_title_bar(window, format!("{APP_TITLE} — Settings")))
            .child(div().pt_4().child(tabs))
            .child(
                v_flex()
                    .id("settings-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_8()
                    .child(body),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{format_ratio, is_partial_ratio, parse_ratio};

    #[test]
    fn accepts_digits_and_one_dot_while_typing() {
        for text in ["", "1", "1.", ".5", "12.25"] {
            assert!(is_partial_ratio(text), "{text}");
        }
        for text in ["1..2", "1.2.3", "-1", "2x", "1,5"] {
            assert!(!is_partial_ratio(text), "{text}");
        }
    }

    #[test]
    fn parses_empty_as_no_limit() {
        assert_eq!(parse_ratio(""), Ok(None));
    }

    #[test]
    fn parses_ratios() {
        assert_eq!(parse_ratio("2"), Ok(Some(2.0)));
        assert_eq!(parse_ratio("1.5"), Ok(Some(1.5)));
        assert_eq!(parse_ratio(".5"), Ok(Some(0.5)));
    }

    #[test]
    fn rejects_what_isnt_a_ratio() {
        assert_eq!(parse_ratio("."), Err(()));
        assert_eq!(parse_ratio("-1"), Err(()));
        assert_eq!(parse_ratio("inf"), Err(()));
        assert_eq!(parse_ratio(&"9".repeat(400)), Err(()));
    }

    #[test]
    fn formats_ratios_without_trailing_zeros() {
        assert_eq!(format_ratio(None), "");
        assert_eq!(format_ratio(Some(2.0)), "2");
        assert_eq!(format_ratio(Some(10.0)), "10");
        assert_eq!(format_ratio(Some(1.5)), "1.5");
        assert_eq!(format_ratio(Some(0.0)), "0");
        assert_eq!(format_ratio(Some(1.234)), "1.23");
    }
}

#[cfg(test)]
mod ui_tests {
    use gpui_kit::{AnyWindowHandle, AppContext as _, Entity, TestAppContext, test::TestWindowExt as _};
    use qbittorrent::TransferInfo;

    use super::{Category, SettingsWindow};
    use crate::{
        test_support::{MockQbittorrent, open_window},
        windows::Session,
    };

    /// Whether clicking the `id` input lets the user type in it.
    fn editable(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &'static str) -> bool {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.click(id, cx);
            window.render_frame(cx);
            window.find(id).focused().unwrap_or(false)
        })
        .unwrap()
    }

    /// Show `category`'s tab and render it.
    fn select(cx: &mut TestAppContext, (handle, view): &(AnyWindowHandle, Entity<SettingsWindow>), category: Category) {
        cx.update_window(*handle, |_, window, cx| {
            view.update(cx, |this, cx| this.select(category, cx));
            window.render_frame(cx);
        })
        .unwrap();
    }

    #[test]
    fn indexes_categories_in_tab_order() {
        for (index, category) in Category::ALL.into_iter().enumerate() {
            assert_eq!(category.index(), index);
        }
    }

    #[gpui_kit::test]
    fn renders_every_tab(cx: &mut TestAppContext) {
        let view = open_window(cx, |window, cx| cx.new(|cx| SettingsWindow::new(window, cx)));
        for category in Category::ALL {
            select(cx, &view, category);
            assert_eq!(view.1.read_with(cx, |this, _| this.category), category);
        }
    }

    #[gpui_kit::test]
    fn shows_the_global_speed_limits_in_the_transfers_tab(cx: &mut TestAppContext) {
        let qbittorrent = MockQbittorrent::start();
        let view = open_window(cx, |window, cx| cx.new(|cx| SettingsWindow::new(window, cx)));
        let transfer = TransferInfo {
            dl_info_speed: 0,
            up_info_speed: 0,
            dl_info_data: 0,
            up_info_data: 0,
            dl_rate_limit: 512_000,
            up_rate_limit: 0,
        };
        cx.update(|cx| Session::set_for_tests(cx, qbittorrent.client.clone(), view.0, Some(transfer)));
        select(cx, &view, Category::Transfers);

        cx.update_window(view.0, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("global-download-limit").value(), Some("500"));
            assert_eq!(window.find("global-upload-limit").value(), Some(""));
        })
        .unwrap();
        assert!(editable(cx, view.0, "global-download-limit"));
    }

    #[gpui_kit::test]
    fn disables_the_speed_limits_until_they_are_fetched(cx: &mut TestAppContext) {
        let qbittorrent = MockQbittorrent::start();
        let view = open_window(cx, |window, cx| cx.new(|cx| SettingsWindow::new(window, cx)));
        cx.update(|cx| Session::set_for_tests(cx, qbittorrent.client.clone(), view.0, None));
        select(cx, &view, Category::Transfers);

        assert!(!editable(cx, view.0, "global-download-limit"));
    }
}
