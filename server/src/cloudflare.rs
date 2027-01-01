//! Purges Cloudflare's edge cache after albums or media change.

use std::{env, sync::Arc, time::Duration};

const API: &str = "https://api.cloudflare.com/client/v4";
const PORTFOLIO_URL: &str = "https://supf.in/api/portfolio";

pub struct Cloudflare {
    api: String,
    zone_id: String,
    token: String,
    http: reqwest::Client,
}

impl Cloudflare {
    pub fn new(api: &str, zone_id: String, token: String) -> Self {
        Self {
            api: api.to_owned(),
            zone_id,
            token,
            http: reqwest::Client::new(),
        }
    }

    /// `None` unless both settings are present.
    pub fn from_env() -> Option<Arc<Self>> {
        let setting = |name: &str| env::var(name).ok().filter(|value| !value.is_empty());
        Some(Arc::new(Self::new(
            API,
            setting("CF_ZONE_ID")?,
            setting("CF_API_TOKEN")?,
        )))
    }

    async fn purge(&self, files: &[String]) -> Result<(), String> {
        let response = self
            .http
            .post(format!("{}/zones/{}/purge_cache", self.api, self.zone_id))
            .bearer_auth(&self.token)
            .header("content-type", "application/json")
            .body(serde_json::json!({ "files": files }).to_string())
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .map_err(|error| error.to_string())?;
        let status = response.status();
        let body = response.bytes().await.map_err(|error| error.to_string())?;
        let success = serde_json::from_slice::<serde_json::Value>(&body)
            .is_ok_and(|body| body["success"] == true);
        if status.is_success() && success {
            Ok(())
        } else {
            Err(format!("{status}: {}", String::from_utf8_lossy(&body)))
        }
    }
}

/// The URL under which one album's data is cached.
fn album_url(slug: &str) -> String {
    format!("{PORTFOLIO_URL}/albums/{slug}")
}

/// Purges the portfolio and the changed album in the background. Failures are
/// logged: the change itself has already been saved.
pub fn purge_portfolio_cache(cloudflare: Option<Arc<Cloudflare>>, slug: &str) {
    let Some(cloudflare) = cloudflare else {
        tracing::warn!("CF_ZONE_ID or CF_API_TOKEN is unset: edge cache not purged");
        return;
    };
    let files = [PORTFOLIO_URL.to_owned(), album_url(slug)];
    tokio::spawn(async move {
        if let Err(error) = cloudflare.purge(&files).await {
            tracing::warn!("edge cache purge failed: {error}");
        }
    });
}
