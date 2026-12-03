//! Optional outbound social announcer for Mastodon/Fediverse (`POST /api/v1/statuses`)
//! and zero-token Bluesky / Mastodon / X share intent links.
//!
//! Why this exists ("Bridge, Not Rival"):
//! Turning every desktop client into a full inbound ActivityPub server breaks zero-config home NATs,
//! yet ~1M+ Fediverse and ~15M+ Bluesky users are ideal audiences for LocalPeer creators.
//! Posting a release card + `#watch` / `--public-web` URL directly to the creator's own Mastodon
//! instance (using their personal access token) or opening a 1-click Bluesky compose intent lets
//! creators tap into existing social town squares while keeping 100% of identity, media, and
//! monetization sovereign on LocalPeer.

use std::fmt;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::BridgeError;

/// Persisted creator configuration for outbound Mastodon / Fediverse release announcements.
/// Stored strictly inside `<data_dir>/social_announce.json` (`0600` on Unix) and never exported.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SocialAnnounceConfig {
    /// Creator's Mastodon / GoToSocial / Pleroma instance base URL (e.g. `https://fosstodon.org`).
    #[serde(default)]
    pub mastodon_instance_url: String,
    /// Personal Mastodon API access token (`write:statuses` scope). Redacted in all UI `GET` calls.
    #[serde(default)]
    pub mastodon_access_token: String,
    /// Visibility (`"public"`, `"unlisted"`, or `"private"`). Defaults to `"public"`.
    #[serde(default = "default_visibility")]
    pub visibility: String,
    /// Optional public channel base URL (e.g. `https://videos.mychannel.com`) used to build
    /// OpenGraph `/watch/<slug>` links in announcements; falls back to `#watch/<creator>/<blob>`.
    #[serde(default)]
    pub public_base_url: String,
    /// When `true`, newly published public videos are automatically announced to Mastodon.
    #[serde(default)]
    pub auto_announce_on_publish: bool,
}

impl fmt::Debug for SocialAnnounceConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SocialAnnounceConfig")
            .field("mastodon_instance_url", &self.mastodon_instance_url)
            .field(
                "mastodon_access_token",
                &if self.mastodon_access_token.is_empty() {
                    ""
                } else {
                    "[REDACTED]"
                },
            )
            .field("visibility", &self.visibility)
            .field("public_base_url", &self.public_base_url)
            .field("auto_announce_on_publish", &self.auto_announce_on_publish)
            .finish()
    }
}

fn default_visibility() -> String {
    "public".to_string()
}

fn is_loopback_url(url: &reqwest::Url) -> bool {
    match url.host_str() {
        Some(h) if h.eq_ignore_ascii_case("localhost") => true,
        Some(h) => h
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback()),
        None => false,
    }
}

impl SocialAnnounceConfig {
    /// Validate that the configured Mastodon instance URL and token are present and safe.
    /// Enforces `https://` for non-loopback instances so Bearer tokens never travel in plaintext (`W2-P0-4`).
    pub fn validate_mastodon(&self) -> Result<(), BridgeError> {
        let parsed = reqwest::Url::parse(self.mastodon_instance_url.trim()).map_err(|e| {
            BridgeError::InvalidFormat(format!("invalid mastodon_instance_url: {e}"))
        })?;
        if !parsed.username().is_empty() || parsed.password().is_some() {
            return Err(BridgeError::InvalidFormat(
                "mastodon_instance_url must not contain embedded credentials".to_string(),
            ));
        }
        match parsed.scheme() {
            "https" => {}
            "http" if is_loopback_url(&parsed) => {}
            "http" => {
                return Err(BridgeError::InvalidFormat(
                    "mastodon_instance_url must use https:// for non-loopback hosts".to_string(),
                ));
            }
            _ => {
                return Err(BridgeError::InvalidFormat(
                    "mastodon_instance_url must start with https:// or http://".to_string(),
                ));
            }
        }
        if self.mastodon_access_token.trim().is_empty() {
            return Err(BridgeError::InvalidFormat(
                "mastodon_access_token is required to post to Mastodon".to_string(),
            ));
        }
        Ok(())
    }
}

/// Receipt returned after posting a release status to a Mastodon-compatible Fediverse server.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SocialAnnounceReceipt {
    pub platform: String,
    pub status_id: String,
    pub status_url: Option<String>,
}

/// Zero-token 1-click compose URLs for promoting a creation on Bluesky, Mastodon, and X.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SocialShareIntents {
    pub text: String,
    pub bluesky_url: String,
    pub mastodon_url: String,
    pub x_url: String,
}

/// Build a clean, concise social announcement post with clickable watch URL and `#hashtags`.
pub fn build_announcement_text(title: &str, watch_url: &str, tags: &[String]) -> String {
    let mut hash_tags: Vec<String> = tags
        .iter()
        .filter_map(|t| {
            let clean: String = t
                .trim()
                .trim_start_matches('#')
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if clean.is_empty() {
                None
            } else {
                Some(format!("#{clean}"))
            }
        })
        .take(5)
        .collect();
    if !hash_tags
        .iter()
        .any(|t| t.eq_ignore_ascii_case("#LocalPeer"))
    {
        hash_tags.push("#LocalPeer".to_string());
    }
    let tag_line = hash_tags.join(" ");
    format!("{title}\n\nWatch: {watch_url}\n\n{tag_line}")
}

/// Build zero-token 1-click web share intents for Bluesky, Mastodon (`mastodonshare.com`), and X.
pub fn build_share_intents(title: &str, watch_url: &str, tags: &[String]) -> SocialShareIntents {
    let text = build_announcement_text(title, watch_url, tags);
    let encoded = percent_encode_query(&text);
    SocialShareIntents {
        bluesky_url: format!("https://bsky.app/intent/compose?text={encoded}"),
        mastodon_url: format!("https://mastodonshare.com/?text={encoded}"),
        x_url: format!("https://x.com/intent/tweet?text={encoded}"),
        text,
    }
}

/// Lightweight Mastodon API (`POST /api/v1/statuses`) client (works with Mastodon, GoToSocial,
/// Pleroma, Akkoma, and Pixelfed-compatible endpoints).
#[derive(Clone, Debug)]
pub struct MastodonAnnouncer {
    client: reqwest::Client,
}

impl Default for MastodonAnnouncer {
    fn default() -> Self {
        Self::new()
    }
}

impl MastodonAnnouncer {
    pub fn new() -> Self {
        // Disable redirects so a misconfigured instance cannot forward Bearer tokens cross-origin.
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(20))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self { client }
    }

    /// Publish a status post to `{instance}/api/v1/statuses` using the creator's personal Bearer token.
    pub async fn post_status(
        &self,
        cfg: &SocialAnnounceConfig,
        status_text: &str,
    ) -> Result<SocialAnnounceReceipt, BridgeError> {
        cfg.validate_mastodon()?;
        let base = cfg.mastodon_instance_url.trim().trim_end_matches('/');
        let endpoint = format!("{base}/api/v1/statuses");
        let vis = match cfg.visibility.trim().to_ascii_lowercase().as_str() {
            "unlisted" => "unlisted",
            "private" => "private",
            _ => "public",
        };

        let resp = self
            .client
            .post(&endpoint)
            .header(
                reqwest::header::AUTHORIZATION,
                format!("Bearer {}", cfg.mastodon_access_token.trim()),
            )
            .json(&serde_json::json!({
                "status": status_text,
                "visibility": vis,
            }))
            .send()
            .await
            .map_err(|e| BridgeError::Http(format!("mastodon post failed: {e}")))?;

        if !resp.status().is_success() {
            let code = resp.status();
            let detail = resp.text().await.unwrap_or_default();
            let snippet: String = detail.chars().take(200).collect();
            return Err(BridgeError::Http(format!(
                "mastodon instance returned HTTP {code}: {snippet}"
            )));
        }

        let body: serde_json::Value = resp.json().await.unwrap_or_default();
        let status_id = body["id"]
            .as_str()
            .map(str::to_string)
            .or_else(|| body["id"].as_u64().map(|n| n.to_string()))
            .unwrap_or_else(|| "posted".to_string());
        let status_url = body["url"].as_str().map(str::to_string);

        Ok(SocialAnnounceReceipt {
            platform: "mastodon".to_string(),
            status_id,
            status_url,
        })
    }
}

fn percent_encode_query(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn share_intents_include_title_url_and_localpeer_hashtag() {
        let intents = build_share_intents(
            "4K AV1 LocalPeer Demo",
            "https://videos.example.org/watch/demo",
            &["rust".to_string(), "#p2p".to_string()],
        );
        assert!(intents.text.contains("4K AV1 LocalPeer Demo"));
        assert!(intents.text.contains("https://videos.example.org/watch/demo"));
        assert!(intents.text.contains("#rust"));
        assert!(intents.text.contains("#p2p"));
        assert!(intents.text.contains("#LocalPeer"));
        assert!(intents.bluesky_url.starts_with("https://bsky.app/intent/compose?text="));
        assert!(intents.x_url.starts_with("https://x.com/intent/tweet?text="));
    }
}
