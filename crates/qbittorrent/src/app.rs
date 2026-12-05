use reqwest::{StatusCode, header};
use serde::Deserialize;
use serde_json::json;

use crate::{Client, Error};

/// The application preferences this client reads, from `GET /api/v2/app/preferences`.
///
/// qBittorrent returns many more; the rest are ignored.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Preferences {
    /// Whether torrents stop seeding once they reach [`Preferences::max_ratio`].
    #[serde(default)]
    pub max_ratio_enabled: bool,
    /// The global share ratio limit; only applies while `max_ratio_enabled` is set.
    #[serde(default)]
    pub max_ratio: f64,
}

impl Preferences {
    /// The global share ratio limit, or `None` if there isn't one.
    #[must_use]
    pub fn share_ratio_limit(&self) -> Option<f64> {
        (self.max_ratio_enabled && self.max_ratio >= 0.0).then_some(self.max_ratio)
    }
}

impl Client {
    /// Fetch the application preferences.
    ///
    /// # Errors
    ///
    /// - [`Error::NotLoggedIn`] if there is no valid session.
    /// - [`Error::UnexpectedStatus`] for any other non-success response.
    /// - [`Error::Http`] if the request fails or the response isn't valid JSON.
    pub async fn preferences(&self) -> Result<Preferences, Error> {
        let url = self.endpoint("api/v2/app/preferences")?;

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

    /// Stop seeding every torrent once its share ratio reaches `limit`; `None` removes
    /// the limit. What happens at the limit (stop, remove, …) is left as configured.
    ///
    /// # Errors
    ///
    /// - [`Error::NotLoggedIn`] if there is no valid session.
    /// - [`Error::UnexpectedStatus`] for any other non-success response.
    /// - [`Error::Http`] if the request fails.
    pub async fn set_share_ratio_limit(&self, limit: Option<f64>) -> Result<(), Error> {
        let prefs = limit.map_or_else(
            || json!({ "max_ratio_enabled": false }),
            |ratio| json!({ "max_ratio_enabled": true, "max_ratio": ratio }),
        );
        self.set_preferences(&prefs).await
    }

    /// POST the preferences in `prefs` to `api/v2/app/setPreferences`, leaving the rest alone.
    async fn set_preferences(&self, prefs: &serde_json::Value) -> Result<(), Error> {
        let url = self.endpoint("api/v2/app/setPreferences")?;
        let prefs = prefs.to_string();

        let res = self
            .http
            .post(url)
            .header(header::REFERER, self.base.as_str())
            .form(&[("json", prefs.as_str())])
            .send()
            .await?;

        match res.status() {
            StatusCode::FORBIDDEN => Err(Error::NotLoggedIn),
            status if !status.is_success() => Err(Error::UnexpectedStatus(status)),
            _ => Ok(()),
        }
    }
}
