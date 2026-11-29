//! The menu bar item showing how many torrents are downloading and uploading.
//!
//! Only on macOS: the other platforms' trays need an event loop gpui doesn't run.

use gpui_kit::{App, Global};
use qbittorrent::{Torrent, TorrentState};

use crate::{
    format::{format_eta, format_rate},
    prefs::Prefs,
};

/// Whether the tray icon is wanted, and the icon itself while it's showing.
#[derive(Default)]
pub struct Tray {
    enabled: bool,
    /// Shown once there are torrents to count; gone while logged out or turned off.
    #[cfg(target_os = "macos")]
    icon: Option<icon::Icon>,
}

impl Global for Tray {}

impl Tray {
    /// Whether this platform has a tray icon to turn on.
    pub const SUPPORTED: bool = cfg!(target_os = "macos");

    /// Load whether the tray icon is turned on.
    pub fn init(cx: &mut App) {
        cx.set_global(Self {
            enabled: Self::SUPPORTED && Prefs::load().tray_icon,
            #[cfg(target_os = "macos")]
            icon: None,
        });
    }

    /// Whether the tray icon is turned on.
    pub fn is_enabled(cx: &App) -> bool {
        cx.try_global::<Self>().is_some_and(|tray| tray.enabled)
    }

    /// Turn the tray icon on or off, and remember that for next launch.
    ///
    /// Once on, it appears with the next refresh of the torrents.
    pub fn set_enabled(enabled: bool, cx: &mut App) {
        Prefs::update(|prefs| prefs.tray_icon = enabled);
        let tray = cx.default_global::<Self>();
        tray.enabled = enabled;
        if !enabled {
            tray.hide();
        }
    }

    /// Count `torrents` in the tray icon, showing it if it's turned on.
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
            cx.global_mut::<Self>().hide();
        }
    }

    #[cfg(target_os = "macos")]
    fn hide(&mut self) {
        self.icon = None;
    }

    #[cfg(not(target_os = "macos"))]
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
}

impl Row {
    /// What identifies this row between refreshes, so only its text needs changing.
    fn key(&self) -> &str {
        match self {
            Self::Heading(heading) => heading,
            Self::Torrent { hash, .. } => hash,
            Self::Separator => "",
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
    use tray_icon::{
        TrayIcon, TrayIconBuilder,
        menu::{Menu, MenuItem, PredefinedMenuItem},
    };

    use super::Row;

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
    use super::{Counts, MAX_NAME_CHARS, progress_bar, short_name, title};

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
