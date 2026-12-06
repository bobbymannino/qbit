use std::fmt;

use reqwest::{StatusCode, header};
use serde::Deserialize;

use crate::{Client, Error};

/// A torrent, as returned by `GET /api/v2/torrents/info`.
///
/// Only the commonly used fields are kept; qBittorrent sends many more.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Torrent {
    /// The torrent's info hash.
    pub hash: String,
    /// Display name.
    pub name: String,
    /// Total size of the files selected for download, in bytes.
    pub size: u64,
    /// Download progress, from `0.0` to `1.0`.
    pub progress: f64,
    /// Current state.
    pub state: TorrentState,
    /// Download speed in bytes per second.
    pub dlspeed: u64,
    /// Upload speed in bytes per second.
    pub upspeed: u64,
    /// Estimated seconds until complete (`8640000` means infinite).
    pub eta: i64,
    /// Share ratio.
    pub ratio: f64,
    /// Seeds connected to.
    pub num_seeds: i64,
    /// Leechers connected to.
    pub num_leechs: i64,
    /// Category, or empty if none.
    #[serde(default)]
    pub category: String,
    /// Where the torrent's data is saved.
    #[serde(default)]
    pub save_path: String,
    /// Absolute path of the torrent's content: the file for a single-file torrent,
    /// otherwise its top-level folder.
    #[serde(default)]
    pub content_path: String,
    /// Unix timestamp of when the torrent was added.
    pub added_on: i64,
    /// Unix timestamp of when the download finished; `0` or negative if it hasn't.
    #[serde(default)]
    pub completion_on: i64,
    /// Bytes downloaded, all time.
    #[serde(default)]
    pub downloaded: u64,
    /// Bytes uploaded, all time.
    #[serde(default)]
    pub uploaded: u64,
    /// The tracker currently in use, or empty if none is working.
    #[serde(default)]
    pub tracker: String,
    /// Download speed limit in bytes per second; `0` or negative means unlimited.
    #[serde(default)]
    pub dl_limit: i64,
    /// Upload speed limit in bytes per second; `0` or negative means unlimited.
    #[serde(default)]
    pub up_limit: i64,
    /// The share ratio at which seeding stops, whether set on the torrent or globally;
    /// negative if there's none.
    #[serde(default = "no_limit")]
    pub max_ratio: f64,
    /// Minutes of seeding after which it stops, whether set on the torrent or globally;
    /// negative if there's none.
    #[serde(default = "no_limit_minutes")]
    pub max_seeding_time: i64,
    /// Seconds spent seeding, all time.
    #[serde(default)]
    pub seeding_time: i64,
}

/// qBittorrent's "no limit", for torrents from servers that don't send one.
const fn no_limit() -> f64 {
    -1.0
}

/// qBittorrent's "no limit", for torrents from servers that don't send one.
const fn no_limit_minutes() -> i64 {
    -1
}

impl Torrent {
    /// Whether the torrent has seeded up to its share ratio or seeding time limit.
    #[must_use]
    pub fn reached_share_limit(&self) -> bool {
        let ratio_reached = self.max_ratio >= 0.0 && self.ratio >= self.max_ratio;
        let time_reached = self.max_seeding_time >= 0
            && self
                .max_seeding_time
                .checked_mul(60)
                .is_some_and(|limit| self.seeding_time >= limit);
        ratio_reached || time_reached
    }
}

/// A torrent's state, as reported by qBittorrent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TorrentState {
    Error,
    MissingFiles,
    Uploading,
    /// Seeding is paused (qBittorrent 4.x).
    #[serde(rename = "pausedUP")]
    PausedUp,
    /// Seeding is stopped (qBittorrent 5.x).
    #[serde(rename = "stoppedUP")]
    StoppedUp,
    #[serde(rename = "queuedUP")]
    QueuedUp,
    #[serde(rename = "stalledUP")]
    StalledUp,
    #[serde(rename = "checkingUP")]
    CheckingUp,
    #[serde(rename = "forcedUP")]
    ForcedUp,
    Allocating,
    Downloading,
    #[serde(rename = "metaDL")]
    MetaDl,
    #[serde(rename = "forcedMetaDL")]
    ForcedMetaDl,
    /// Downloading is paused (qBittorrent 4.x).
    #[serde(rename = "pausedDL")]
    PausedDl,
    /// Downloading is stopped (qBittorrent 5.x).
    #[serde(rename = "stoppedDL")]
    StoppedDl,
    #[serde(rename = "queuedDL")]
    QueuedDl,
    #[serde(rename = "stalledDL")]
    StalledDl,
    #[serde(rename = "checkingDL")]
    CheckingDl,
    #[serde(rename = "forcedDL")]
    ForcedDl,
    CheckingResumeData,
    Moving,
    /// Any state this client doesn't know about yet.
    #[serde(other)]
    Unknown,
}

impl TorrentState {
    /// Whether the torrent is complete and seeding, or waiting to (queued,
    /// stalled or checking), rather than stopped.
    #[must_use]
    pub const fn is_seeding(self) -> bool {
        matches!(
            self,
            Self::Uploading | Self::ForcedUp | Self::QueuedUp | Self::StalledUp | Self::CheckingUp
        )
    }

    /// Whether the torrent is stopped (paused), so it can be started.
    #[must_use]
    pub const fn is_stopped(self) -> bool {
        matches!(
            self,
            Self::PausedUp | Self::StoppedUp | Self::PausedDl | Self::StoppedDl
        )
    }

    /// Whether the torrent is downloading, or waiting to (queued, stalled,
    /// fetching metadata, checking or allocating), rather than stopped or seeding.
    #[must_use]
    pub const fn is_downloading(self) -> bool {
        matches!(
            self,
            Self::Downloading
                | Self::ForcedDl
                | Self::MetaDl
                | Self::ForcedMetaDl
                | Self::QueuedDl
                | Self::StalledDl
                | Self::CheckingDl
                | Self::Allocating
        )
    }
}

impl fmt::Display for TorrentState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Error => "Error",
            Self::MissingFiles => "Missing files",
            Self::Uploading | Self::ForcedUp => "Seeding",
            Self::PausedUp | Self::StoppedUp => "Completed",
            Self::QueuedUp => "Queued for seeding",
            Self::StalledUp => "Seeding (stalled)",
            Self::CheckingUp | Self::CheckingDl => "Checking",
            Self::Allocating => "Allocating",
            Self::Downloading | Self::ForcedDl => "Downloading",
            Self::MetaDl | Self::ForcedMetaDl => "Fetching metadata",
            Self::PausedDl | Self::StoppedDl => "Stopped",
            Self::QueuedDl => "Queued",
            Self::StalledDl => "Stalled",
            Self::CheckingResumeData => "Checking resume data",
            Self::Moving => "Moving",
            Self::Unknown => "Unknown",
        })
    }
}

impl Client {
    /// List every torrent.
    ///
    /// Requires a successful [`Client::login`] first.
    ///
    /// # Errors
    ///
    /// - [`Error::NotLoggedIn`] if there is no valid session.
    /// - [`Error::UnexpectedStatus`] for any other non-success response.
    /// - [`Error::Http`] if the request fails or the response isn't valid torrent JSON.
    pub async fn torrents(&self) -> Result<Vec<Torrent>, Error> {
        let url = self.endpoint("api/v2/torrents/info")?;

        let res = self
            .http
            .get(url)
            .header(header::REFERER, self.base.as_str())
            .send()
            .await?;

        match res.status() {
            StatusCode::FORBIDDEN => Err(Error::NotLoggedIn),
            status if !status.is_success() => Err(Error::UnexpectedStatus(status)),
            _ => Ok(res.json().await?),
        }
    }

    /// Start (resume) the torrents with the given hashes.
    ///
    /// # Errors
    ///
    /// - [`Error::NotLoggedIn`] if there is no valid session.
    /// - [`Error::UnexpectedStatus`] for any other non-success response.
    /// - [`Error::Http`] if the request fails.
    pub async fn start(&self, hashes: &[&str]) -> Result<(), Error> {
        self.post_hashes("start", "resume", hashes).await
    }

    /// Stop (pause) the torrents with the given hashes.
    ///
    /// # Errors
    ///
    /// - [`Error::NotLoggedIn`] if there is no valid session.
    /// - [`Error::UnexpectedStatus`] for any other non-success response.
    /// - [`Error::Http`] if the request fails.
    pub async fn stop(&self, hashes: &[&str]) -> Result<(), Error> {
        self.post_hashes("stop", "pause", hashes).await
    }

    /// Start (resume) every torrent.
    ///
    /// # Errors
    ///
    /// Same as [`Client::start`].
    pub async fn start_all(&self) -> Result<(), Error> {
        self.start(&["all"]).await
    }

    /// Stop (pause) every torrent.
    ///
    /// # Errors
    ///
    /// Same as [`Client::stop`].
    pub async fn stop_all(&self) -> Result<(), Error> {
        self.stop(&["all"]).await
    }

    /// Add torrents from `urls`: magnet links, or links to `.torrent` files that
    /// qBittorrent downloads itself.
    ///
    /// # Errors
    ///
    /// - [`Error::NotLoggedIn`] if there is no valid session.
    /// - [`Error::NotAdded`] if qBittorrent couldn't add any of them.
    /// - [`Error::UnexpectedStatus`] for any other non-success response.
    /// - [`Error::Http`] if the request fails.
    pub async fn add_urls(&self, urls: &[&str]) -> Result<(), Error> {
        let url = self.endpoint("api/v2/torrents/add")?;
        let urls = urls.join("\n");

        let res = self
            .http
            .post(url)
            .header(header::REFERER, self.base.as_str())
            .form(&[("urls", urls.as_str())])
            .send()
            .await?;

        match res.status() {
            StatusCode::FORBIDDEN => Err(Error::NotLoggedIn),
            // qBittorrent 5 answers 409 when none of them could be added.
            StatusCode::CONFLICT => Err(Error::NotAdded),
            status if !status.is_success() => Err(Error::UnexpectedStatus(status)),
            // qBittorrent 4 answers 200 either way, with `Fails.` when none were added.
            _ if res.text().await?.trim() == "Fails." => Err(Error::NotAdded),
            _ => Ok(()),
        }
    }

    /// Remove the torrents with the given hashes, also deleting their downloaded
    /// files from disk if `delete_files` is `true`.
    ///
    /// # Errors
    ///
    /// - [`Error::NotLoggedIn`] if there is no valid session.
    /// - [`Error::UnexpectedStatus`] for any other non-success response.
    /// - [`Error::Http`] if the request fails.
    pub async fn delete(&self, hashes: &[&str], delete_files: bool) -> Result<(), Error> {
        let url = self.endpoint("api/v2/torrents/delete")?;
        let hashes = hashes.join("|");
        let delete_files = if delete_files { "true" } else { "false" };

        let res = self
            .http
            .post(url)
            .header(header::REFERER, self.base.as_str())
            .form(&[("hashes", hashes.as_str()), ("deleteFiles", delete_files)])
            .send()
            .await?;

        match res.status() {
            StatusCode::FORBIDDEN => Err(Error::NotLoggedIn),
            status if !status.is_success() => Err(Error::UnexpectedStatus(status)),
            _ => Ok(()),
        }
    }

    /// Limit the download speed of the torrents with the given hashes to `limit`
    /// bytes per second; `0` removes the limit.
    ///
    /// # Errors
    ///
    /// Same as [`Client::delete`].
    pub async fn set_download_limit(&self, hashes: &[&str], limit: u64) -> Result<(), Error> {
        self.post_limit("setDownloadLimit", hashes, limit).await
    }

    /// Limit the upload speed of the torrents with the given hashes to `limit`
    /// bytes per second; `0` removes the limit.
    ///
    /// # Errors
    ///
    /// Same as [`Client::delete`].
    pub async fn set_upload_limit(&self, hashes: &[&str], limit: u64) -> Result<(), Error> {
        self.post_limit("setUploadLimit", hashes, limit).await
    }

    /// POST `hashes` and `limit` to `api/v2/torrents/{action}`.
    async fn post_limit(&self, action: &str, hashes: &[&str], limit: u64) -> Result<(), Error> {
        let url = self.endpoint(&format!("api/v2/torrents/{action}"))?;
        let hashes = hashes.join("|");
        let limit = limit.to_string();

        let res = self
            .http
            .post(url)
            .header(header::REFERER, self.base.as_str())
            .form(&[("hashes", hashes.as_str()), ("limit", limit.as_str())])
            .send()
            .await?;

        match res.status() {
            StatusCode::FORBIDDEN => Err(Error::NotLoggedIn),
            status if !status.is_success() => Err(Error::UnexpectedStatus(status)),
            _ => Ok(()),
        }
    }

    /// POST `hashes` to `api/v2/torrents/{action}`.
    ///
    /// qBittorrent 5 renamed `pause`/`resume` to `stop`/`start`, so on a 404 this
    /// retries with `legacy_action` to keep working with qBittorrent 4.
    async fn post_hashes(&self, action: &str, legacy_action: &str, hashes: &[&str]) -> Result<(), Error> {
        let hashes = hashes.join("|");

        let mut status = self.post_torrents_form(action, &hashes).await?;
        if status == StatusCode::NOT_FOUND {
            status = self.post_torrents_form(legacy_action, &hashes).await?;
        }

        match status {
            StatusCode::FORBIDDEN => Err(Error::NotLoggedIn),
            status if !status.is_success() => Err(Error::UnexpectedStatus(status)),
            _ => Ok(()),
        }
    }

    async fn post_torrents_form(&self, action: &str, hashes: &str) -> Result<StatusCode, Error> {
        let url = self.endpoint(&format!("api/v2/torrents/{action}"))?;

        let res = self
            .http
            .post(url)
            .header(header::REFERER, self.base.as_str())
            .form(&[("hashes", hashes)])
            .send()
            .await?;

        Ok(res.status())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{Torrent, TorrentState};

    fn state(name: &str) -> TorrentState {
        serde_json::from_value(json!(name)).unwrap()
    }

    #[test]
    fn parses_qbittorrent_4_and_5_state_names() {
        assert_eq!(state("downloading"), TorrentState::Downloading);
        assert_eq!(state("missingFiles"), TorrentState::MissingFiles);
        assert_eq!(state("pausedUP"), TorrentState::PausedUp);
        assert_eq!(state("stoppedUP"), TorrentState::StoppedUp);
        assert_eq!(state("metaDL"), TorrentState::MetaDl);
        assert_eq!(state("forcedMetaDL"), TorrentState::ForcedMetaDl);
        assert_eq!(state("checkingResumeData"), TorrentState::CheckingResumeData);
    }

    #[test]
    fn parses_states_it_doesnt_know_as_unknown() {
        assert_eq!(state("someFutureState"), TorrentState::Unknown);
    }

    #[test]
    fn puts_each_state_in_at_most_one_group() {
        let names = [
            "error",
            "missingFiles",
            "uploading",
            "pausedUP",
            "stoppedUP",
            "queuedUP",
            "stalledUP",
            "checkingUP",
            "forcedUP",
            "allocating",
            "downloading",
            "metaDL",
            "forcedMetaDL",
            "pausedDL",
            "stoppedDL",
            "queuedDL",
            "stalledDL",
            "checkingDL",
            "forcedDL",
            "checkingResumeData",
            "moving",
            "unknown",
        ];
        for name in names {
            let state = state(name);
            let groups = [state.is_seeding(), state.is_stopped(), state.is_downloading()];
            assert!(groups.iter().filter(|in_group| **in_group).count() <= 1, "{name}");
        }
    }

    #[test]
    fn groups_states_by_what_the_torrent_is_doing() {
        assert!(state("stalledUP").is_seeding());
        assert!(state("forcedUP").is_seeding());
        assert!(state("pausedDL").is_stopped());
        assert!(state("stoppedUP").is_stopped());
        assert!(state("queuedDL").is_downloading());
        assert!(state("metaDL").is_downloading());
        assert!(!state("error").is_downloading());
    }

    #[test]
    fn describes_states_for_people() {
        assert_eq!(state("uploading").to_string(), "Seeding");
        assert_eq!(state("pausedUP").to_string(), "Completed");
        assert_eq!(state("stoppedDL").to_string(), "Stopped");
        assert_eq!(state("metaDL").to_string(), "Fetching metadata");
    }

    #[test]
    fn parses_a_torrent_without_optional_fields() {
        let torrent: Torrent = serde_json::from_value(json!({
            "hash": "abc",
            "name": "Ubuntu",
            "size": 1024,
            "progress": 0.5,
            "state": "downloading",
            "dlspeed": 100,
            "upspeed": 0,
            "eta": 60,
            "ratio": 0.1,
            "num_seeds": 3,
            "num_leechs": 4,
            "added_on": 1_700_000_000,
            "some_field_we_ignore": true,
        }))
        .unwrap();

        assert_eq!(torrent.name, "Ubuntu");
        assert_eq!(torrent.state, TorrentState::Downloading);
        assert_eq!(torrent.category, "");
        assert_eq!(torrent.dl_limit, 0);
        assert_eq!(torrent.completion_on, 0);
        assert!(torrent.max_ratio < 0.0);
        assert!(torrent.max_seeding_time < 0);
    }

    fn seeded(ratio: f64, max_ratio: f64, seeding_seconds: i64, max_seeding_time: i64) -> Torrent {
        serde_json::from_value(json!({
            "hash": "abc",
            "name": "Ubuntu",
            "size": 1024,
            "progress": 1.0,
            "state": "stoppedUP",
            "dlspeed": 0,
            "upspeed": 0,
            "eta": 8_640_000,
            "ratio": ratio,
            "num_seeds": 0,
            "num_leechs": 0,
            "added_on": 1_700_000_000,
            "max_ratio": max_ratio,
            "max_seeding_time": max_seeding_time,
            "seeding_time": seeding_seconds,
        }))
        .unwrap()
    }

    #[test]
    fn reaches_its_share_limit_at_the_ratio_limit() {
        assert!(seeded(2.0, 2.0, 0, -1).reached_share_limit());
        assert!(!seeded(1.9, 2.0, 0, -1).reached_share_limit());
    }

    #[test]
    fn reaches_its_share_limit_at_the_seeding_time_limit() {
        assert!(seeded(0.0, -1.0, 3600, 60).reached_share_limit());
        assert!(!seeded(0.0, -1.0, 3599, 60).reached_share_limit());
    }

    #[test]
    fn never_reaches_a_share_limit_it_doesnt_have() {
        assert!(!seeded(100.0, -1.0, 10_000, -1).reached_share_limit());
    }
}
