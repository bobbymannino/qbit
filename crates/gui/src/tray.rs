//! The menu bar item showing how many torrents are downloading and uploading.
//!
//! Only on macOS: the other platforms' trays need an event loop gpui doesn't run.

use gpui_kit::{App, Global};

use crate::prefs::Prefs;

/// Whether the tray icon is wanted.
pub struct Tray {
    enabled: bool,
}

impl Global for Tray {}

impl Tray {
    /// Whether this platform has a tray icon to turn on.
    pub const SUPPORTED: bool = cfg!(target_os = "macos");

    /// Load whether the tray icon is turned on.
    pub fn init(cx: &mut App) {
        cx.set_global(Self {
            enabled: Self::SUPPORTED && Prefs::load().tray_icon,
        });
    }

    /// Whether the tray icon is turned on.
    pub fn is_enabled(cx: &App) -> bool {
        cx.try_global::<Self>().is_some_and(|tray| tray.enabled)
    }

    /// Turn the tray icon on or off, and remember that for next launch.
    pub fn set_enabled(enabled: bool, cx: &mut App) {
        Prefs::update(|prefs| prefs.tray_icon = enabled);
        cx.set_global(Self { enabled });
    }
}
