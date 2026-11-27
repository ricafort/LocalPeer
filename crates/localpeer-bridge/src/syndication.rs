//! Resumable upload client implementing `SyndicationTarget` (offline-tested via `mock-youtube`).
//!
//! STRICT GOOGLE QUARANTINE:
//! Never embeds Google OAuth client IDs/secrets and defaults in dev/test strictly to
//! loopback `127.0.0.1` (`crates/mock-youtube`).

use std::path::Path;

use serde::Deserialize;

use crate::{BridgeError, SyndicationReceipt, SyndicationRequest, SyndicationTarget};

/// Configurable 2-step `uploadType=resumable` HTTP client (`SPEC.md` §4.3).
#[derive(Clone, Debug)]
pub struct ResumableUploadClient {
    target_name: String,
    api_base_url: String,
    bearer_token: Option<String>,
    client: reqwest::Client,
}

impl ResumableUploadClient {
    /// Create a resumable upload client pointing at `api_base_url` (e.g., `http://127.0.0.1:<port>`).
    pub fn new(
        target_name: impl Into<String>,
        api_base_url: impl Into<String>,
        bearer_token: Option<String>,
    ) -> Self {
        Self {
            target_name: target_name.into(),
            api_base_url: api_base_url.into().trim_end_matches('/').to_string(),
            bearer_token,
            client: reqwest::Client::new(),
        }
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
        let bytes = tokio::fs::read(media_path).await?;
        let total_len = bytes.len() as u64;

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

        let location = init_resp
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| BridgeError::Http("resumable init missing Location header".to_string()))?
            .to_string();

        // Step 2: PUT the media bytes with RFC Content-Range header to the session Location URI.
        let mut put_builder = self
            .client
            .put(&location)
            .header(reqwest::header::CONTENT_TYPE, &req.mime_type)
            .body(bytes);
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
