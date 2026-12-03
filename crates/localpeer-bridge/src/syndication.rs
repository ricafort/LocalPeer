//! Resumable upload client implementing `SyndicationTarget` (offline-tested via `mock-youtube`).
//!
//! STRICT GOOGLE QUARANTINE:
//! Never embeds Google OAuth client IDs/secrets and defaults in dev/test strictly to
//! loopback `127.0.0.1` (`crates/mock-youtube`).

use std::fmt;
use std::path::Path;
use std::time::Duration;

use serde::Deserialize;

use crate::{BridgeError, SyndicationReceipt, SyndicationRequest, SyndicationTarget};

/// Configurable 2-step `uploadType=resumable` HTTP client (`SPEC.md` §4.3).
#[derive(Clone)]
pub struct ResumableUploadClient {
    target_name: String,
    api_base_url: String,
    bearer_token: Option<String>,
    client: reqwest::Client,
}

impl fmt::Debug for ResumableUploadClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResumableUploadClient")
            .field("target_name", &self.target_name)
            .field("api_base_url", &self.api_base_url)
            .field(
                "bearer_token",
                &self.bearer_token.as_ref().map(|_| "[REDACTED]"),
            )
            .finish()
    }
}

impl ResumableUploadClient {
    /// Create a resumable upload client pointing at `api_base_url` (e.g., `http://127.0.0.1:<port>`).
    pub fn new(
        target_name: impl Into<String>,
        api_base_url: impl Into<String>,
        bearer_token: Option<String>,
    ) -> Self {
        // Disable redirects so bearer tokens can never leak cross-origin via 302 (`W2-P0-4`).
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(600))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            target_name: target_name.into(),
            api_base_url: api_base_url.into().trim_end_matches('/').to_string(),
            bearer_token,
            client,
        }
    }
}

fn is_loopback_host(url: &reqwest::Url) -> bool {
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

#[derive(Deserialize)]
struct UploadCompleteResponse {
    id: String,
    status: Option<UploadCompleteStatus>,
}

#[derive(Deserialize)]
struct UploadCompleteStatus {
    #[serde(rename = "uploadStatus")]
    upload_status: Option<String>,
}

impl SyndicationTarget for ResumableUploadClient {
    async fn upload_resumable(
        &self,
        media_path: &Path,
        req: &SyndicationRequest,
    ) -> Result<SyndicationReceipt, BridgeError> {
        let base_url = reqwest::Url::parse(&self.api_base_url)
            .map_err(|e| BridgeError::InvalidFormat(format!("invalid api_base_url: {e}")))?;
        match base_url.scheme() {
            "https" => {}
            "http" if is_loopback_host(&base_url) || self.bearer_token.is_none() => {}
            "http" => {
                return Err(BridgeError::InvalidFormat(
                    "non-loopback credentialed upload requires https://".to_string(),
                ));
            }
            other => {
                return Err(BridgeError::InvalidFormat(format!(
                    "unsupported api_base_url scheme '{other}'"
                )));
            }
        }

        // Stream directly from disk instead of buffering multi-GB videos into RAM (`W2-P2-1`).
        let meta = tokio::fs::metadata(media_path).await?;
        let total_len = meta.len();

        let init_url = format!(
            "{}/upload/youtube/v3/videos?uploadType=resumable&part=snippet,status",
            self.api_base_url
        );
        let metadata = serde_json::json!({
            "snippet": {
                "title": req.title,
                "description": req.description,
                "tags": req.tags,
            },
            "status": {
                "privacyStatus": req.privacy_status,
            }
        });

        let mut init_builder = self
            .client
            .post(&init_url)
            .header("X-Upload-Content-Type", &req.mime_type)
            .header("X-Upload-Content-Length", total_len.to_string())
            .json(&metadata);
        if let Some(tok) = &self.bearer_token {
            init_builder = init_builder.bearer_auth(tok);
        }

        let init_resp = init_builder
            .send()
            .await
            .map_err(|e| BridgeError::Http(format!("resumable init failed: {e}")))?;
        if !init_resp.status().is_success() {
            return Err(BridgeError::Http(format!(
                "resumable init returned HTTP {}",
                init_resp.status()
            )));
        }

        let raw_location = init_resp
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| BridgeError::Http("resumable init missing Location header".to_string()))?;
        // Resolve relative Location URIs against `base_url` AND enforce same-origin before
        // sending the bearer token (`W2-P0-4`).
        let resolved_loc = base_url
            .join(raw_location)
            .map_err(|e| BridgeError::Http(format!("invalid Location URI: {e}")))?;
        if resolved_loc.origin() != base_url.origin() {
            return Err(BridgeError::Http(
                "rejected cross-origin resumable upload Location redirect".to_string(),
            ));
        }

        // Step 2: Stream the media file with RFC Content-Range + Content-Length to the session URI.
        let file = tokio::fs::File::open(media_path).await?;
        let mut put_builder = self
            .client
            .put(resolved_loc)
            .header(reqwest::header::CONTENT_TYPE, &req.mime_type)
            .header(reqwest::header::CONTENT_LENGTH, total_len.to_string())
            .body(reqwest::Body::from(file));
        if total_len > 0 {
            put_builder = put_builder.header(
                reqwest::header::CONTENT_RANGE,
                format!("bytes 0-{}/{total_len}", total_len - 1),
            );
        }
        if let Some(tok) = &self.bearer_token {
            put_builder = put_builder.bearer_auth(tok);
        }

        let put_resp = put_builder
            .send()
            .await
            .map_err(|e| BridgeError::Http(format!("resumable PUT failed: {e}")))?;
        if !put_resp.status().is_success() {
            return Err(BridgeError::Http(format!(
                "resumable PUT returned HTTP {}",
                put_resp.status()
            )));
        }

        let parsed: UploadCompleteResponse = put_resp
            .json()
            .await
            .map_err(|e| BridgeError::Http(format!("decode upload response: {e}")))?;

        Ok(SyndicationReceipt {
            target_name: self.target_name.clone(),
            remote_id: parsed.id,
            status: parsed
                .status
                .and_then(|s| s.upload_status)
                .unwrap_or_else(|| "uploaded".to_string()),
        })
    }
}
