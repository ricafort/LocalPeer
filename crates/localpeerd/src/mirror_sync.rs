//! Creator-owned 24/7 zero-cost passive mirror sync (`localpeerd mirror-sync` & Studio auto-mirror).
//!
//! Why this exists (`artifacts/peertube_gap_closure_plan.md` Phase C):
//! Bridges the availability gap between a sleeping creator laptop and a 24/7 PeerTube server
//! without any LocalPeer-operated cloud servers. Creators point LocalPeer at their own
//! Cloudflare R2 bucket (10 GB free + $0 egress forever), S3/MinIO bucket, or Blossom PUT
//! endpoint; every public video, thumbnail, and `.vtt` caption is uploaded keyed by its exact
//! 64-hex BLAKE3 `BlobHash` (`/{blake3_hex}`), and `public_base_url` is automatically published
//! in the creator's signed `ChannelProfile.blossom_mirrors`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use localpeer_bridge::{MirrorUploadConfig, MirrorUploader};
use localpeer_node::{LocalPeerNode, NodeError, ReplicaStore};
use localpeer_proto::{BlobHash, CreationManifest};
use serde::{Deserialize, Serialize};

/// Monotonic sequence avoiding temp staging collisions during concurrent mirror uploads.
static MIRROR_STAGE_SEQ: AtomicU64 = AtomicU64::new(1);

/// Summary returned after syncing one creation or an entire creator catalog to a passive mirror.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct MirrorSyncReport {
    pub uploaded: usize,
    pub skipped: usize,
    pub failed: usize,
    pub bytes_uploaded: u64,
    pub public_base_url: Option<String>,
    pub errors: Vec<String>,
}

/// Load persisted `<data_dir>/mirror_upload.json` (returns disabled default if missing/corrupt).
pub fn load_mirror_upload_config(data_dir: &Path) -> MirrorUploadConfig {
    let path = data_dir.join("mirror_upload.json");
    let Ok(raw) = std::fs::read_to_string(path) else {
        return MirrorUploadConfig::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

/// Persist `<data_dir>/mirror_upload.json` strictly inside the creator's private local vault.
/// Uses atomic write with `0600` permissions on Unix BEFORE writing because the file may contain
/// creator-supplied R2/S3 keys.
pub fn save_mirror_upload_config(
    data_dir: &Path,
    cfg: &MirrorUploadConfig,
) -> Result<(), NodeError> {
    std::fs::create_dir_all(data_dir)
        .map_err(|e| NodeError::Storage(format!("create data_dir: {e}")))?;
    let path = data_dir.join("mirror_upload.json");
    let raw = serde_json::to_string_pretty(cfg)
        .map_err(|e| NodeError::Storage(format!("serialize mirror_upload.json: {e}")))?;
    localpeer_node::atomic_write_file(&path, raw.as_bytes(), true)?;
    Ok(())
}

/// Ensure `cfg.public_base_url` is present in the creator's signed `ChannelProfile.blossom_mirrors`
/// so viewers and `docs/index.html` immediately discover the creator's passive mirror.
pub async fn ensure_public_mirror_advertised(
    node: &LocalPeerNode,
    cfg: &MirrorUploadConfig,
) -> Result<Vec<String>, NodeError> {
    let pub_url = cfg.public_base_url.trim().trim_end_matches('/').to_string();
    let self_ch = node.channel_id();
    let mut current = node
        .store()
        .get_channel_profile(&self_ch)
        .await?
        .map(|env| env.payload.blossom_mirrors)
        .unwrap_or_default();

    if pub_url.is_empty() || current.iter().any(|m| m.trim_end_matches('/') == pub_url) {
        return Ok(current);
    }
    current.push(pub_url);
    let updated = node.set_blossom_mirrors(current).await?;
    Ok(updated.payload.blossom_mirrors)
}

/// Mirror a single public creation's renditions, thumbnail, and captions to the creator's
/// configured R2/S3 or Blossom bucket. Skips members-only encrypted videos by design.
pub async fn mirror_creation_blobs(
    node: &LocalPeerNode,
    cfg: &MirrorUploadConfig,
    manifest: &CreationManifest,
) -> Result<MirrorSyncReport, NodeError> {
    cfg.validate()
        .map_err(|e| NodeError::Storage(format!("invalid mirror config: {e}")))?;

    let mut report = MirrorSyncReport {
        public_base_url: non_empty_trimmed(&cfg.public_base_url),
        ..MirrorSyncReport::default()
    };

    // Never upload members-only encrypted content to a public web mirror automatically.
    if manifest.member_tier_key_id.is_some() {
        return Ok(report);
    }

    let uploader = MirrorUploader::new();
    let mut seen = HashSet::new();
    let mut targets: Vec<(BlobHash, String)> = Vec::new();

    for rend in &manifest.renditions {
        if seen.insert(rend.blob) {
            let mime = if rend.mime_type.trim().is_empty() {
                "application/octet-stream".to_string()
            } else {
                rend.mime_type.clone()
            };
            targets.push((rend.blob, mime));
        }
    }
    if let Some(thumb) = manifest.thumbnail_blob
        && seen.insert(thumb)
    {
        targets.push((thumb, "image/jpeg".to_string()));
    }
    for cap in &manifest.captions {
        if seen.insert(cap.vtt_blob) {
            targets.push((cap.vtt_blob, "text/vtt; charset=utf-8".to_string()));
        }
    }

    sync_blob_list(node, &uploader, cfg, &targets, &mut report).await;
    Ok(report)
}

/// Backfill ALL public creations (plus channel avatar & banner) in this node's own catalog to
/// the creator's configured R2/S3 or Blossom mirror, skipping blobs already present remotely.
pub async fn mirror_all_public_creations(
    node: &LocalPeerNode,
    cfg: &MirrorUploadConfig,
) -> Result<MirrorSyncReport, NodeError> {
    cfg.validate()
        .map_err(|e| NodeError::Storage(format!("invalid mirror config: {e}")))?;

    let _ = ensure_public_mirror_advertised(node, cfg).await;

    let self_ch = node.channel_id();
    let mut seen = HashSet::new();
    let mut targets: Vec<(BlobHash, String)> = Vec::new();

    if let Ok(Some(prof)) = node.store().get_channel_profile(&self_ch).await {
        if let Some(av) = prof.payload.avatar_blob
            && seen.insert(av)
        {
            targets.push((av, "image/jpeg".to_string()));
        }
        if let Some(bn) = prof.payload.banner_blob
            && seen.insert(bn)
        {
            targets.push((bn, "image/jpeg".to_string()));
        }
    }

    let creations = node.store().list_creations(&self_ch).await?;
    for env in creations {
        if env.payload.member_tier_key_id.is_some() {
            continue;
        }
        for rend in &env.payload.renditions {
            if seen.insert(rend.blob) {
                let mime = if rend.mime_type.trim().is_empty() {
                    "application/octet-stream".to_string()
                } else {
                    rend.mime_type.clone()
                };
                targets.push((rend.blob, mime));
            }
        }
        if let Some(thumb) = env.payload.thumbnail_blob
            && seen.insert(thumb)
        {
            targets.push((thumb, "image/jpeg".to_string()));
        }
        for cap in &env.payload.captions {
            if seen.insert(cap.vtt_blob) {
                targets.push((cap.vtt_blob, "text/vtt; charset=utf-8".to_string()));
            }
        }
    }

    let uploader = MirrorUploader::new();
    let mut report = MirrorSyncReport {
        public_base_url: non_empty_trimmed(&cfg.public_base_url),
        ..MirrorSyncReport::default()
    };
    sync_blob_list(node, &uploader, cfg, &targets, &mut report).await;
    Ok(report)
}

/// RAII cleanup guard ensuring temporary mirror staging files are deleted even if an async
/// task is cancelled mid-export or mid-upload.
struct TempFileDrop(PathBuf);

impl Drop for TempFileDrop {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

async fn sync_blob_list(
    node: &LocalPeerNode,
    uploader: &MirrorUploader,
    cfg: &MirrorUploadConfig,
    targets: &[(BlobHash, String)],
    report: &mut MirrorSyncReport,
) {
    for (blob, mime) in targets {
        // Avoid re-uploading blobs already present on the creator's mirror.
        if let Ok(true) = uploader.head_exists(cfg, blob).await {
            report.skipped += 1;
            continue;
        }

        let tmp_path = temp_stage_path(blob);
        let _cleanup_guard = TempFileDrop(tmp_path.clone());
        let export_res = node.export_local_blob_to_path(*blob, &tmp_path).await;
        match export_res {
            Ok(_) => {
                let effective_mime = sniff_mime_from_file(&tmp_path, mime).await;
                match uploader
                    .upload_file(cfg, blob, &effective_mime, &tmp_path)
                    .await
                {
                    Ok(receipt) => {
                        report.uploaded += 1;
                        report.bytes_uploaded = report
                            .bytes_uploaded
                            .saturating_add(receipt.bytes_uploaded);
                    }
                    Err(e) => {
                        report.failed += 1;
                        report.errors.push(format!("{}: {e}", &blob.to_hex()[..12]));
                    }
                }
            }
            Err(e) => {
                report.failed += 1;
                report.errors.push(format!("{}: {e}", &blob.to_hex()[..12]));
            }
        }
        // Best-effort async removal before drop guard runs synchronously.
        let _ = tokio::fs::remove_file(&tmp_path).await;
    }
}

async fn sniff_mime_from_file(path: &Path, fallback: &str) -> String {
    use tokio::io::AsyncReadExt;
    let Ok(mut f) = tokio::fs::File::open(path).await else {
        return fallback.to_string();
    };
    let mut head = [0u8; 16];
    let n = f.read(&mut head).await.unwrap_or(0);
    let b = &head[..n];
    if b.starts_with(b"\x89PNG") {
        return "image/png".to_string();
    }
    if b.starts_with(b"RIFF") && b.len() >= 12 && &b[8..12] == b"WEBP" {
        return "image/webp".to_string();
    }
    if b.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return "image/jpeg".to_string();
    }
    if b.len() >= 8 && (&b[4..8] == b"ftyp" || &b[4..8] == b"styp" || &b[4..8] == b"moof") {
        return "video/mp4".to_string();
    }
    if b.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return "video/webm".to_string();
    }
    if b.starts_with(b"WEBVTT") {
        return "text/vtt; charset=utf-8".to_string();
    }
    fallback.to_string()
}

fn temp_stage_path(blob: &BlobHash) -> PathBuf {
    let seq = MIRROR_STAGE_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let hex = blob.to_hex();
    let short = &hex[..hex.len().min(16)];
    std::env::temp_dir().join(format!("localpeer-upload-{short}-{pid}-{seq}.bin"))
}

fn non_empty_trimmed(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}
