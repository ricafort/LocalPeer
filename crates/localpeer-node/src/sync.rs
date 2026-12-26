//! Two-tier `localpeer-sync` protocol: real-time `iroh-gossip` push + direct QUIC catch-up.
//!
//! Why two tiers:
//! `iroh-gossip 0.103` delivers sub-second broadcasts to online peers but does NOT replay
//! history to peers that were offline. `LocalPeerSyncHandler` complements gossip over
//! `LOCALPEER_SYNC_ALPN` (`b"localpeer/sync/1"`) so subscribers catch up via `RecordsSince`
//! and push PoW-verified comments/reactions directly back to a creator's node.

use std::time::Duration;

use iroh::endpoint::Connection;
use iroh::protocol::{AcceptError, ProtocolHandler};
use iroh_gossip::TopicId;
use localpeer_proto::{
    ChannelId, ChannelProfile, CommentEntry, CreationManifest, DisputeNotice, ReactionEntry,
    ReleaseManifest, SignedBoost, SignedEnvelope, SponsorSlotManifest, SubscribeEntry,
    ThreadModerationList, ViewReceipt, canonical_cbor_bytes,
};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;
use tracing::{debug, warn};

use crate::NodeError;
use crate::store::SqliteReplicaStore;

/// Hard framing ceiling (2 MiB) for a single batched `LOCALPEER_SYNC_ALPN` QUIC message.
const MAX_WIRE_FRAME_BYTES: usize = 2 * 1024 * 1024;

/// Maximum sequential bidirectional sync streams served on a single QUIC connection.
///
/// Why > 1:
/// `sync_channel_social` opens a `RecordsSince` stream followed by one or more `PushRecords`
/// streams on the same connection. Serving up to 16 streams per connection avoids premature
/// `ConnectionLost` errors while still bounding per-connection work.
const MAX_SYNC_STREAMS_PER_CONN: usize = 16;

/// Maximum signed records accepted in a single `PushRecords` request frame.
const MAX_PUSH_RECORDS_PER_REQ: usize = 256;

/// Per-stream I/O timeout guarding both server `accept()` and client `roundtrip_sync()` against
/// slow-loris or half-open QUIC peers.
const SYNC_STREAM_IO_TIMEOUT: Duration = Duration::from_secs(15);

/// Unified signed record synced across `iroh-gossip` and `LOCALPEER_SYNC_ALPN`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SyncRecord {
    /// Creator profile metadata.
    ChannelProfile(SignedEnvelope<ChannelProfile>),
    /// Published creation manifest (video, clip, audio, article, bundle).
    CreationManifest(SignedEnvelope<CreationManifest>),
    /// Threaded Markdown comment (subject to micro-PoW for unknown keys).
    Comment(SignedEnvelope<CommentEntry>),
    /// Single-slot LWW Like/Dislike reaction (subject to micro-PoW for unknown keys).
    Reaction(SignedEnvelope<ReactionEntry>),
    /// Author-signed thread-scoped Pin/Heart/Hide list.
    ThreadModeration(SignedEnvelope<ThreadModerationList>),
    /// Hot-swappable dynamic sponsor campaign manifest.
    SponsorSlot(SignedEnvelope<SponsorSlotManifest>),
    /// Creator-countersigned SuperChat boost.
    SignedBoost(SignedBoost),
    /// Per-channel Ed25519 + Micro-PoW verified public subscription receipt.
    Subscription(SignedEnvelope<SubscribeEntry>),
    /// Unlinkable per-video Ed25519 + Micro-PoW verified 30-second swarm playback receipt.
    ViewReceipt(SignedEnvelope<ViewReceipt>),
    /// Ed25519-signed dual-rail software release manifest (GitHub HTTPS + peer-seeded `iroh-blobs`).
    ReleaseManifest(SignedEnvelope<ReleaseManifest>),
    /// Signed peer-to-peer copyright/provenance dispute delivered directly to `target_creator`.
    DisputeNotice(SignedEnvelope<DisputeNotice>),
}

/// Wire request sent over a bidirectional QUIC stream on `LOCALPEER_SYNC_ALPN`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum SyncWireRequest {
    /// Fetch all verified records for `channel` strictly after `since_seq`.
    RecordsSince {
        channel: ChannelId,
        since_seq: u64,
        limit: usize,
    },
    /// Push one or more signed records (e.g., a subscriber's PoW-verified comment/reaction).
    PushRecords { records: Vec<SyncRecord> },
}

/// Wire response returned over `LOCALPEER_SYNC_ALPN`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum SyncWireResponse {
    /// Ordered catch-up batch and updated cursor.
    Records {
        records: Vec<SyncRecord>,
        next_seq: u64,
    },
    /// Ingestion outcome summary for `PushRecords`.
    PushAck {
        accepted: usize,
        rejected: usize,
    },
    /// Protocol or storage error message.
    Error(String),
}

/// Derives the deterministic `iroh-gossip` topic ID for a creator's `ChannelId`.
pub fn channel_topic_id(channel: &ChannelId) -> TopicId {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"localpeer/topic/channel/v1\0");
    hasher.update(channel.as_bytes());
    TopicId::from_bytes(*hasher.finalize().as_bytes())
}

/// `iroh` `ProtocolHandler` serving `LOCALPEER_SYNC_ALPN` (`b"localpeer/sync/1"`).
#[derive(Clone)]
pub struct LocalPeerSyncHandler {
    local_channel: ChannelId,
    store: SqliteReplicaStore,
    unknown_key_pow_bits: u8,
    boost_tx: broadcast::Sender<SignedBoost>,
}

impl std::fmt::Debug for LocalPeerSyncHandler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LocalPeerSyncHandler")
            .field("unknown_key_pow_bits", &self.unknown_key_pow_bits)
            .finish()
    }
}

impl LocalPeerSyncHandler {
    /// Create a new sync handler bound to `local_channel`, `store`, and the OBS alert sender.
    pub fn new(
        local_channel: ChannelId,
        store: SqliteReplicaStore,
        unknown_key_pow_bits: u8,
        boost_tx: broadcast::Sender<SignedBoost>,
    ) -> Self {
        Self {
            local_channel,
            store,
            unknown_key_pow_bits,
            boost_tx,
        }
    }

    async fn handle_request(&self, req: SyncWireRequest) -> SyncWireResponse {
        match req {
            SyncWireRequest::RecordsSince {
                channel,
                since_seq,
                limit,
            } => {
                let capped = limit.clamp(1, 500);
                match self.store.list_sync_records_since(&channel, since_seq, capped) {
                    Ok((records, next_seq)) => SyncWireResponse::Records { records, next_seq },
                    Err(e) => SyncWireResponse::Error(e.to_string()),
                }
            }
            SyncWireRequest::PushRecords { records } => {
                if records.len() > MAX_PUSH_RECORDS_PER_REQ {
                    return SyncWireResponse::Error(format!(
                        "push batch too large ({} > {MAX_PUSH_RECORDS_PER_REQ})",
                        records.len()
                    ));
                }
                let mut accepted = 0usize;
                let mut rejected = 0usize;
                for rec in records {
                    // Handle `SignedBoost` via `put_signed_boost_dedup` so replayed boosts over
                    // `PushRecords` NEVER double-fire creator OBS SuperChat overlays.
                    if let SyncRecord::SignedBoost(boost) = rec {
                        match self.store.put_signed_boost_dedup(boost.clone()).await {
                            Ok(is_new) => {
                                accepted += 1;
                                if is_new {
                                    let _ = self.boost_tx.send(boost);
                                }
                            }
                            Err(e) => {
                                debug!("rejected inbound signed boost: {e}");
                                rejected += 1;
                            }
                        }
                        continue;
                    }
                    // Strictly accept P2P `DisputeNotice` messages addressed to THIS node only so
                    // unknown peers cannot dump third-party dispute records onto our disk.
                    if let SyncRecord::DisputeNotice(ref env) = rec
                        && env.payload.target_creator != Some(self.local_channel)
                    {
                        debug!("rejected inbound DisputeNotice targeting a different channel");
                        rejected += 1;
                        continue;
                    }
                    match self
                        .store
                        .ingest_sync_record(rec, self.unknown_key_pow_bits)
                        .await
                    {
                        Ok(()) => {
                            accepted += 1;
                        }
                        Err(e) => {
                            debug!("rejected inbound sync record: {e}");
                            rejected += 1;
                        }
                    }
                }
                SyncWireResponse::PushAck { accepted, rejected }
            }
        }
    }
}

impl ProtocolHandler for LocalPeerSyncHandler {
    async fn accept(&self, connection: Connection) -> Result<(), AcceptError> {
        let mut handled = 0usize;
        while handled < MAX_SYNC_STREAMS_PER_CONN {
            let accept_res =
                tokio::time::timeout(SYNC_STREAM_IO_TIMEOUT, connection.accept_bi()).await;
            let (mut send, mut recv) = match accept_res {
                Ok(Ok(streams)) => streams,
                // Clean peer close or idle timeout after handling at least one request is normal.
                Ok(Err(_)) | Err(_) if handled > 0 => return Ok(()),
                Ok(Err(e)) => return Err(e.into()),
                Err(_) => return Ok(()),
            };
            handled += 1;

            let raw_req = match tokio::time::timeout(SYNC_STREAM_IO_TIMEOUT, read_framed(&mut recv))
                .await
            {
                Ok(Ok(buf)) => buf,
                Ok(Err(e)) => {
                    return Err(AcceptError::from_err(std::io::Error::other(e.to_string())));
                }
                Err(_) => {
                    return Err(AcceptError::from_err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "sync request read timed out",
                    )));
                }
            };

            let response = match ciborium::from_reader::<SyncWireRequest, _>(raw_req.as_slice()) {
                Ok(req) => self.handle_request(req).await,
                Err(e) => {
                    warn!("malformed sync request CBOR: {e}");
                    SyncWireResponse::Error(format!("malformed request: {e}"))
                }
            };

            let raw_resp = canonical_cbor_bytes(&response)
                .map_err(|e| AcceptError::from_err(std::io::Error::other(e.to_string())))?;
            match tokio::time::timeout(SYNC_STREAM_IO_TIMEOUT, write_framed(&mut send, &raw_resp))
                .await
            {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    return Err(AcceptError::from_err(std::io::Error::other(e.to_string())));
                }
                Err(_) => {
                    return Err(AcceptError::from_err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "sync response write timed out",
                    )));
                }
            }
            let _ = send.finish();
            // Wait briefly for the peer to consume this response stream before accepting the next.
            let _ = tokio::time::timeout(Duration::from_secs(3), send.stopped()).await;
        }
        Ok(())
    }
}

/// Client helper: request historical records for `channel` after `since_seq` over an open QUIC connection.
pub async fn fetch_records_since(
    conn: &Connection,
    channel: ChannelId,
    since_seq: u64,
    limit: usize,
) -> Result<(Vec<SyncRecord>, u64), NodeError> {
    let req = SyncWireRequest::RecordsSince {
        channel,
        since_seq,
        limit,
    };
    match roundtrip_sync(conn, &req).await? {
        SyncWireResponse::Records { records, next_seq } => Ok((records, next_seq)),
        SyncWireResponse::Error(msg) => Err(NodeError::Transport(msg)),
        other => Err(NodeError::Transport(format!(
            "unexpected response to RecordsSince: {other:?}"
        ))),
    }
}

/// Client helper: push signed records (e.g., PoW-verified comments/reactions) to a connected peer.
pub async fn push_records(
    conn: &Connection,
    records: Vec<SyncRecord>,
) -> Result<(usize, usize), NodeError> {
    let req = SyncWireRequest::PushRecords { records };
    match roundtrip_sync(conn, &req).await? {
        SyncWireResponse::PushAck { accepted, rejected } => Ok((accepted, rejected)),
        SyncWireResponse::Error(msg) => Err(NodeError::Transport(msg)),
        other => Err(NodeError::Transport(format!(
            "unexpected response to PushRecords: {other:?}"
        ))),
    }
}

async fn roundtrip_sync(
    conn: &Connection,
    req: &SyncWireRequest,
) -> Result<SyncWireResponse, NodeError> {
    tokio::time::timeout(SYNC_STREAM_IO_TIMEOUT, async {
        let (mut send, mut recv) = conn
            .open_bi()
            .await
            .map_err(|e| NodeError::Transport(format!("open sync bi-stream: {e}")))?;
        let bytes = canonical_cbor_bytes(req)?;
        write_framed(&mut send, &bytes).await?;
        send.finish()
            .map_err(|e| NodeError::Transport(format!("finish sync send stream: {e}")))?;
        let resp_bytes = read_framed(&mut recv).await?;
        ciborium::from_reader(resp_bytes.as_slice())
            .map_err(|e| NodeError::Transport(format!("decode sync response: {e}")))
    })
    .await
    .map_err(|_| NodeError::Transport("sync stream roundtrip timed out".to_string()))?
}

/// Writes a 4-byte big-endian length prefix followed by `payload`.
async fn write_framed(
    send: &mut iroh::endpoint::SendStream,
    payload: &[u8],
) -> Result<(), NodeError> {
    if payload.len() > MAX_WIRE_FRAME_BYTES {
        return Err(NodeError::Transport(format!(
            "outbound frame too large ({} bytes)",
            payload.len()
        )));
    }
    let len_bytes = (payload.len() as u32).to_be_bytes();
    send.write_all(&len_bytes)
        .await
        .map_err(|e| NodeError::Transport(format!("write frame len: {e}")))?;
    send.write_all(payload)
        .await
        .map_err(|e| NodeError::Transport(format!("write frame payload: {e}")))?;
    Ok(())
}

/// Reads a bounded 4-byte length-prefixed frame from a QUIC receive stream.
async fn read_framed(recv: &mut iroh::endpoint::RecvStream) -> Result<Vec<u8>, NodeError> {
    let mut len_buf = [0u8; 4];
    recv.read_exact(&mut len_buf)
        .await
        .map_err(|e| NodeError::Transport(format!("read frame len: {e}")))?;
    let len = u32::from_be_bytes(len_buf) as usize;
    if len > MAX_WIRE_FRAME_BYTES {
        return Err(NodeError::Transport(format!(
            "inbound frame exceeds limit ({len} > {MAX_WIRE_FRAME_BYTES})"
        )));
    }
    let mut payload = vec![0u8; len];
    recv.read_exact(&mut payload)
        .await
        .map_err(|e| NodeError::Transport(format!("read frame body: {e}")))?;
    Ok(payload)
}
