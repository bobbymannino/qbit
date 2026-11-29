//! The menu bar item showing how many torrents are downloading and uploading.
//!
//! Only on macOS: the other platforms' trays need an event loop gpui doesn't run.

use gpui_kit::{App, Global};
use qbittorrent::{Torrent, TorrentState};

use crate::prefs::Prefs;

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
        #[cfg(target_os = "macos")]
        {
            let tray = cx.default_global::<Self>();
            if tray.icon.is_none() {
                tray.icon = icon::Icon::new();
            }
            if let Some(icon) = &mut tray.icon {
                icon.set_title(&title(&Counts::of(torrents)));
            }
        }
        #[cfg(not(target_os = "macos"))]
        let _ = torrents;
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

#[cfg(target_os = "macos")]
mod icon {
    use tray_icon::{TrayIcon, TrayIconBuilder};

    /// The menu bar item, removed when dropped.
    pub struct Icon {
        tray: TrayIcon,
        title: String,
    }

    impl Icon {
        /// Add an empty item to the menu bar, or `None` (and log why) if it can't be.
        pub fn new() -> Option<Self> {
            match TrayIconBuilder::new().with_tooltip("qBit").build() {
                Ok(tray) => Some(Self {
                    tray,
                    title: String::new(),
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
    }
}

#[cfg(test)]
mod tests {
    use super::{Counts, title};

    #[test]
    fn shows_both_directions() {
        assert_eq!(title(&Counts { downloads: 2, uploads: 5 }), "↓2 ↑5");
    }

    #[test]
    fn hides_a_direction_with_nothing_in_it() {
        assert_eq!(title(&Counts { downloads: 3, uploads: 0 }), "↓3");
        assert_eq!(title(&Counts { downloads: 0, uploads: 1 }), "↑1");
    }

    #[test]
    fn shows_just_the_arrows_when_idle() {
        assert_eq!(title(&Counts::default()), "⇅");
    }
}
