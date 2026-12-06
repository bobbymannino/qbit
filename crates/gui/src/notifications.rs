//! System notifications for torrents that finish downloading or seeding.
//!
//! The torrents' states are compared each time they're fetched, by the main window or, with
//! it closed, by the tray icon, so a torrent is only announced when it's seen to finish.

use std::collections::HashMap;

use gpui_kit::{App, Global, SystemNotification};
use qbittorrent::{Torrent, TorrentState};

use crate::{prefs::Prefs, tray::Tray};

/// Whether to notify, and each torrent's state when the torrents were last fetched.
#[derive(Default)]
pub struct Notifications {
    enabled: bool,
    /// The state of every torrent last fetched, by hash.
    states: HashMap<String, TorrentState>,
}

impl Global for Notifications {}

/// What a torrent has just finished doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Finished {
    Downloading,
    /// Seeding up to its share ratio or seeding time limit.
    Seeding,
}

impl Finished {
    /// What `torrent` has finished doing since it was in `previous`, if anything.
    fn since(previous: TorrentState, torrent: &Torrent) -> Option<Self> {
        let now = torrent.state;
        // A recheck isn't a download, even when it finds the torrent complete.
        if previous.is_downloading() && previous != TorrentState::CheckingDl && is_complete(now) {
            return Some(Self::Downloading);
        }
        if previous.is_seeding() && is_stopped_complete(now) && torrent.reached_share_limit() {
            return Some(Self::Seeding);
        }
        None
    }

    const fn title(self) -> &'static str {
        match self {
            Self::Downloading => "Download complete",
            Self::Seeding => "Finished seeding",
        }
    }

    const fn key(self) -> &'static str {
        match self {
            Self::Downloading => "downloaded",
            Self::Seeding => "seeded",
        }
    }

    /// The notification announcing that `torrent` finished.
    fn notification(self, torrent: &Torrent) -> SystemNotification {
        SystemNotification {
            tag: format!("{}:{}", self.key(), torrent.hash).into(),
            title: self.title().into(),
            body: torrent.name.clone().into(),
            actions: Vec::new(),
        }
    }
}

/// Whether a torrent in `state` has all its data, seeding or not (but not rechecking).
const fn is_complete(state: TorrentState) -> bool {
    (state.is_seeding() && !matches!(state, TorrentState::CheckingUp)) || is_stopped_complete(state)
}

/// Whether a torrent in `state` has all its data and has stopped seeding.
const fn is_stopped_complete(state: TorrentState) -> bool {
    matches!(state, TorrentState::PausedUp | TorrentState::StoppedUp)
}

impl Notifications {
    /// Load whether notifications are turned on, and open the main window when one is clicked.
    pub fn init(cx: &mut App) {
        cx.set_global(Self {
            enabled: Prefs::load().notify_on_complete,
            states: HashMap::new(),
        });
        cx.on_system_notification_response(|_, cx| Tray::open_main_window(cx));
    }

    /// Whether notifications are turned on.
    pub fn is_enabled(cx: &App) -> bool {
        cx.try_global::<Self>()
            .is_some_and(|notifications| notifications.enabled)
    }

    /// Turn notifications on or off, and remember that for next launch.
    pub fn set_enabled(enabled: bool, cx: &mut App) {
        Prefs::update(|prefs| prefs.notify_on_complete = enabled);
        cx.default_global::<Self>().enabled = enabled;
    }

    /// Note the states of freshly fetched `torrents`, notifying of any that just finished
    /// if notifications are turned on.
    pub fn observe(torrents: &[Torrent], cx: &mut App) {
        let notifications = cx.default_global::<Self>();
        let finished = notifications.update(torrents);
        if !notifications.enabled {
            return;
        }
        for notification in finished {
            cx.show_system_notification(notification);
        }
    }

    /// Replace the remembered states with those of `torrents`, returning a notification
    /// for each that finished since last time.
    ///
    /// Torrents not seen before are only remembered, so the first fetch announces nothing.
    fn update(&mut self, torrents: &[Torrent]) -> Vec<SystemNotification> {
        let finished = torrents
            .iter()
            .filter_map(|torrent| {
                let previous = *self.states.get(&torrent.hash)?;
                Finished::since(previous, torrent).map(|finished| finished.notification(torrent))
            })
            .collect();
        self.states = torrents
            .iter()
            .map(|torrent| (torrent.hash.clone(), torrent.state))
            .collect();
        finished
    }
}

#[cfg(test)]
mod tests {
    use qbittorrent::Torrent;

    use super::Notifications;
    use crate::test_support::torrent;

    /// The notifications for fetching `after`, as `title: body`.
    fn titles(notifications: &mut Notifications, after: &[Torrent]) -> Vec<String> {
        notifications
            .update(after)
            .into_iter()
            .map(|notification| format!("{}: {}", notification.title, notification.body))
            .collect()
    }

    fn at_ratio_limit(state: &str) -> Torrent {
        let mut torrent = torrent("b", "Debian", state);
        torrent.ratio = 2.0;
        torrent.max_ratio = 2.0;
        torrent
    }

    #[test]
    fn announces_nothing_the_first_time_it_sees_the_torrents() {
        let mut notifications = Notifications::default();
        assert_eq!(
            titles(&mut notifications, &[torrent("a", "Ubuntu", "uploading")]),
            Vec::<String>::new()
        );
    }

    #[test]
    fn announces_a_finished_download() {
        let mut notifications = Notifications::default();
        titles(&mut notifications, &[torrent("a", "Ubuntu", "downloading")]);
        assert_eq!(
            titles(&mut notifications, &[torrent("a", "Ubuntu", "stalledUP")]),
            ["Download complete: Ubuntu"]
        );
        // Only once.
        assert_eq!(
            titles(&mut notifications, &[torrent("a", "Ubuntu", "uploading")]),
            Vec::<String>::new()
        );
    }

    #[test]
    fn announces_a_download_that_stops_straight_away() {
        let mut notifications = Notifications::default();
        titles(&mut notifications, &[torrent("a", "Ubuntu", "downloading")]);
        assert_eq!(
            titles(&mut notifications, &[torrent("a", "Ubuntu", "stoppedUP")]),
            ["Download complete: Ubuntu"]
        );
    }

    #[test]
    fn ignores_a_recheck() {
        let mut notifications = Notifications::default();
        titles(&mut notifications, &[torrent("a", "Ubuntu", "checkingDL")]);
        assert_eq!(
            titles(&mut notifications, &[torrent("a", "Ubuntu", "uploading")]),
            Vec::<String>::new()
        );
        titles(&mut notifications, &[torrent("a", "Ubuntu", "downloading")]);
        assert_eq!(
            titles(&mut notifications, &[torrent("a", "Ubuntu", "checkingUP")]),
            Vec::<String>::new()
        );
    }

    #[test]
    fn announces_seeding_that_stopped_at_its_limit() {
        let mut notifications = Notifications::default();
        titles(&mut notifications, &[at_ratio_limit("uploading")]);
        assert_eq!(
            titles(&mut notifications, &[at_ratio_limit("stoppedUP")]),
            ["Finished seeding: Debian"]
        );
    }

    #[test]
    fn ignores_seeding_stopped_before_its_limit() {
        let mut notifications = Notifications::default();
        titles(&mut notifications, &[torrent("b", "Debian", "uploading")]);
        assert_eq!(
            titles(&mut notifications, &[torrent("b", "Debian", "pausedUP")]),
            Vec::<String>::new()
        );
    }

    #[test]
    fn forgets_removed_torrents() {
        let mut notifications = Notifications::default();
        titles(&mut notifications, &[torrent("a", "Ubuntu", "downloading")]);
        titles(&mut notifications, &[]);
        // Added again already complete, so it wasn't seen to finish.
        assert_eq!(
            titles(&mut notifications, &[torrent("a", "Ubuntu", "uploading")]),
            Vec::<String>::new()
        );
    }
}
