//! Optional Nostr NIP-71 (`kind: 21`) video event & Blossom (BUD-01/04) mirror exporter.
//!
//! Why this module exists:
//! Lets creators optionally cross-publish an interoperable Nostr NIP-71 video announcement and
//! SHA-256 Blossom mirror digest alongside their native `iroh-blobs` BLAKE3 swarm for extra
//! censorship resistance—strictly opt-in, zero mandatory relays, and 100% offline-testable.

use localpeer_proto::{ChannelId, CreationManifest, MediaKind};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::BridgeError;

/// Unsigned Nostr NIP-71 (`kind: 21` standard video / `kind: 22` short clip) event template
/// ready to sign with any NIP-07 / NIP-46 Nostr key or publish to Blossom-aware relays.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Nip71EventTemplate {
    /// `21` for normal videos, `22` for vertical short clips (NIP-71 spec).
    pub kind: u16,
    /// Unix timestamp (seconds).
    pub created_at: u64,
    /// Structured NIP-71 + `imeta` + hashtag tags.
    pub tags: Vec<Vec<String>>,
    /// Human-readable video summary / Markdown description.
    pub content: String,
}

/// Computes lowercase hex SHA-256 required by Blossom (BUD-01/04) `PUT /upload` & NIP-71 `imeta x`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Build a canonical Nostr NIP-71 (`kind: 21` / `kind: 22`) event template from a LocalPeer
/// `CreationManifest`, optional SHA-256 Blossom hash, and optional public Blossom mirror URLs.
pub fn build_nip71_video_event(
    creator: &ChannelId,
    manifest: &CreationManifest,
    sha256_mirror_hex: Option<&str>,
    blossom_urls: &[String],
    share_url: &str,
) -> Nip71EventTemplate {
    let kind = if manifest.kind == MediaKind::ShortClip {
        22
    } else {
        21
    };

    let mut tags: Vec<Vec<String>> = vec![
        vec!["title".to_string(), manifest.title.clone()],
        vec!["published_at".to_string(), manifest.published_at.to_string()],
        vec!["d".to_string(), manifest.slug.clone()],
        vec!["alt".to_string(), format!("LocalPeer P2P video: {}", manifest.title)],
        vec!["r".to_string(), share_url.to_string()],
        vec!["localpeer_channel".to_string(), creator.to_hex()],
    ];

    if let Some(first) = manifest.renditions.first() {
        let mut imeta = vec!["imeta".to_string()];
        if let Some(first_url) = blossom_urls.first() {
            imeta.push(format!("url {first_url}"));
        } else {
            imeta.push(format!("url {share_url}"));
        }
        imeta.push(format!("m {}", first.mime_type));
        imeta.push(format!("size {}", first.byte_len));
        imeta.push(format!("blake3 {}", first.blob.to_hex()));
        if let Some(sha) = sha256_mirror_hex {
            imeta.push(format!("x {sha}"));
        }
        for fallback in blossom_urls.iter().skip(1) {
            imeta.push(format!("fallback {fallback}"));
        }
        tags.push(imeta);
    }

    if let Some(dur_ms) = manifest.duration_ms {
        tags.push(vec!["duration".to_string(), (dur_ms / 1000).to_string()]);
    }
    for tag in &manifest.tags {
        tags.push(vec!["t".to_string(), tag.clone()]);
    }

    Nip71EventTemplate {
        kind,
        created_at: manifest.published_at,
        tags,
        content: manifest.description_md.clone(),
    }
}

/// Optional Blossom BUD-02 (`PUT /upload`) HTTP uploader for creator-chosen mirror servers.
#[derive(Clone, Debug, Default)]
pub struct BlossomMirrorClient {
    client: reqwest::Client,
}

impl BlossomMirrorClient {
    /// Construct a new Blossom HTTP mirror client.
    pub fn new() -> Self {
        Self {
            client: reqwest::Client::new(),
        }
    }

    /// Upload `bytes` to `<server_base>/upload` and return `(sha256_hex, remote_url)`.
    pub async fn upload_blob(
        &self,
        server_base: &str,
        mime_type: &str,
        bytes: Vec<u8>,
        auth_header: Option<&str>,
    ) -> Result<(String, String), BridgeError> {
        let sha = sha256_hex(&bytes);
        let endpoint = format!("{}/upload", server_base.trim_end_matches('/'));
        let mut req = self
            .client
            .put(&endpoint)
            .header(reqwest::header::CONTENT_TYPE, mime_type)
            .body(bytes);
        if let Some(auth) = auth_header {
            req = req.header(reqwest::header::AUTHORIZATION, auth);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| BridgeError::Http(format!("blossom upload failed: {e}")))?;
        if !resp.status().is_success() {
            return Err(BridgeError::Http(format!(
                "blossom server returned HTTP {}",
                resp.status()
            )));
        }
        let body: serde_json::Value = resp.json().await.unwrap_or_default();
        let url = body["url"]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| format!("{}/{sha}", server_base.trim_end_matches('/')));
        Ok((sha, url))
    }
}
