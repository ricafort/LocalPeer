//! `ChunkedBlobLive` (`LiveTransport` v0.1) + dual-rail Ed25519 release updater verification.
//!
//! Why `ChunkedBlobLive` behind `LiveTransport`:
//! Stores rolling 2-second CMAF/fMP4 live segments directly in `iroh-blobs`, emits signed
//! `LiveSegmentAnnouncement`s to live watchers, and concatenates the ordered segments into
//! a permanent BLAKE3 VOD replay the instant `end_stream` is called. `MoqIrohLive`
//! (`iroh-live` Media-over-QUIC peer tree fanout) plugs into the exact same `LiveTransport`
//! trait without changing callers.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use iroh_blobs::store::fs::FsStore;
use iroh_blobs::HashAndFormat;
use localpeer_proto::{
    BlobHash, ChannelId, LiveSegmentAnnouncement, ReleaseArtifact, ReleaseManifest, SignedEnvelope,
};
use tokio::io::AsyncWriteExt;
use tokio::sync::broadcast;

use crate::{LiveTransport, NodeError};

/// Ordered map of `segment_seq -> iroh_blobs::Hash` stored in `FsStore`.
/// Why hashes instead of `Vec<u8>`: a 4-hour 6 Mbps 4K livestream would otherwise accumulate
/// ~10.8 GB in RAM before `end_stream`; keeping only 32-byte hashes holds idle RAM under 1 MiB.
type SegmentIndex = BTreeMap<u64, iroh_blobs::Hash>;
type ActiveStreamMap = HashMap<String, SegmentIndex>;

/// Monotonic counter ensuring concurrent VOD assembly temp files never collide.
static VOD_TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Live segment broadcaster & disk-backed VOD archiver powered by `iroh-blobs` (`FsStore`).
#[derive(Clone)]
pub struct ChunkedBlobLive {
    blobs: FsStore,
    /// Ordered segment hashes (`segment_seq -> FsStore blob hash`) per active `stream_slug`.
    active_streams: Arc<Mutex<ActiveStreamMap>>,
    announcements_tx: broadcast::Sender<SignedEnvelope<LiveSegmentAnnouncement>>,
}

impl ChunkedBlobLive {
    /// Create a new `ChunkedBlobLive` transport backed by `blobs`.
    pub fn new(blobs: FsStore) -> Self {
        let (announcements_tx, _) = broadcast::channel(256);
        Self {
            blobs,
            active_streams: Arc::new(Mutex::new(HashMap::new())),
            announcements_tx,
        }
    }

    /// Subscribe to real-time signed `LiveSegmentAnnouncement` broadcasts.
    pub fn subscribe_announcements(
        &self,
    ) -> broadcast::Receiver<SignedEnvelope<LiveSegmentAnnouncement>> {
        self.announcements_tx.subscribe()
    }

    /// Number of segments currently indexed on disk for an active stream.
    pub fn active_stream_segment_count(&self, stream_slug: &str) -> usize {
        self.active_streams
            .lock()
            .ok()
            .and_then(|s| s.get(stream_slug).map(BTreeMap::len))
            .unwrap_or(0)
    }
}

/// Build an absolute temporary path for streaming VOD concatenation without holding bytes in RAM.
fn temp_vod_path(stream_slug: &str) -> PathBuf {
    let safe_slug: String = stream_slug
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .take(48)
        .collect();
    let seq = VOD_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    std::env::temp_dir().join(format!("localpeer-vod-{safe_slug}-{pid}-{seq}.bin"))
}

impl LiveTransport for ChunkedBlobLive {
    async fn publish_segment(
        &self,
        announcement: SignedEnvelope<LiveSegmentAnnouncement>,
        segment_bytes: Vec<u8>,
    ) -> Result<BlobHash, NodeError> {
        // Security: verify creator Ed25519 signature and exact BLAKE3 match before storing/fanning out.
        announcement.verify()?;
        let actual_hash = BlobHash::of_bytes(&segment_bytes);
        if actual_hash != announcement.payload.segment_blob {
            return Err(NodeError::Storage(
                "live segment bytes do not match signed segment_blob hash".to_string(),
            ));
        }

        let tag_info = self
            .blobs
            .blobs()
            .add_slice(&segment_bytes)
            .with_tag()
            .await
            .map_err(|e| NodeError::Storage(format!("store live segment blob: {e}")))?;
        let stored_hash = BlobHash::from_bytes(*tag_info.hash.as_bytes());

        {
            let mut streams = self
                .active_streams
                .lock()
                .map_err(|_| NodeError::Storage("live streams mutex poisoned".to_string()))?;
            // Persist only the 32-byte content hash in memory; segment bytes live on disk in `FsStore`.
            streams
                .entry(announcement.payload.stream_slug.clone())
                .or_default()
                .insert(announcement.payload.segment_seq, tag_info.hash);
        }

        let _ = self.announcements_tx.send(announcement);
        Ok(stored_hash)
    }

    async fn end_stream(&self, stream_slug: &str) -> Result<BlobHash, NodeError> {
        let segments = {
            let mut streams = self
                .active_streams
                .lock()
                .map_err(|_| NodeError::Storage("live streams mutex poisoned".to_string()))?;
            streams
                .remove(stream_slug)
                .ok_or_else(|| NodeError::NotFound(format!("no active live stream '{stream_slug}'")))?
        };

        // Stream-concatenate ordered CMAF/fMP4 segment blobs directly on disk so multi-hour
        // 4K livestreams finalize into a single BLAKE3 VOD replay with constant tiny RAM usage.
        let tmp_path = temp_vod_path(stream_slug);
        let concat_result = async {
            let mut out = tokio::fs::File::create(&tmp_path)
                .await
                .map_err(|e| NodeError::Storage(format!("create temp VOD file: {e}")))?;
            for (_seq, seg_hash) in segments {
                let mut reader = self.blobs.blobs().reader(seg_hash);
                tokio::io::copy(&mut reader, &mut out)
                    .await
                    .map_err(|e| NodeError::Storage(format!("stream live segment to VOD: {e}")))?;
            }
            out.flush()
                .await
                .map_err(|e| NodeError::Storage(format!("flush temp VOD file: {e}")))?;
            drop(out);

            // `iroh-blobs::add_path` requires an absolute path; canonicalize resolves symlinks/relatives.
            let abs_path = std::fs::canonicalize(&tmp_path).unwrap_or_else(|_| tmp_path.clone());
            let tag_info = self
                .blobs
                .blobs()
                .add_path(&abs_path)
                .with_tag()
                .await
                .map_err(|e| NodeError::Storage(format!("import finalized VOD blob: {e}")))?;

            let pin_tag = format!("vod-{stream_slug}");
            self.blobs
                .tags()
                .set(pin_tag, HashAndFormat::raw(tag_info.hash))
                .await
                .map_err(|e| NodeError::Storage(format!("pin finalized VOD tag: {e}")))?;

            Ok::<BlobHash, NodeError>(BlobHash::from_bytes(*tag_info.hash.as_bytes()))
        }
        .await;

        // Always clean up the temporary staging file even if import fails.
        let _ = tokio::fs::remove_file(&tmp_path).await;
        concat_result
    }
}

/// Dual-rail release updater verification (`VISION_AND_PRD.md` §4.2).
///
/// Works identically whether `artifact_bytes` came from GitHub Releases HTTPS or from
/// peer-seeded `iroh-blobs`: enforces BOTH the pinned offline release Ed25519 key AND the
/// exact BLAKE3 binary hash before permitting installation.
pub fn verify_release_artifact<'a>(
    manifest_env: &'a SignedEnvelope<ReleaseManifest>,
    trusted_release_key: &ChannelId,
    target_triple: &str,
    artifact_bytes: &[u8],
) -> Result<&'a ReleaseArtifact, NodeError> {
    manifest_env.verify()?;
    if &manifest_env.author != trusted_release_key {
        return Err(NodeError::Storage(
            "release manifest was not signed by the pinned trusted release key".to_string(),
        ));
    }

    let artifact = manifest_env
        .payload
        .artifacts
        .iter()
        .find(|a| a.target_triple == target_triple)
        .ok_or_else(|| {
            NodeError::NotFound(format!(
                "no release artifact for target '{target_triple}' in v{}",
                manifest_env.payload.version
            ))
        })?;

    if artifact_bytes.len() as u64 != artifact.byte_len {
        return Err(NodeError::Storage(format!(
            "release artifact length mismatch: expected {}, got {}",
            artifact.byte_len,
            artifact_bytes.len()
        )));
    }
    let actual_hash = BlobHash::of_bytes(artifact_bytes);
    if actual_hash != artifact.blob_hash {
        return Err(NodeError::Storage(
            "release artifact BLAKE3 hash mismatch (corrupted or tampered binary)".to_string(),
        ));
    }
    Ok(artifact)
}
