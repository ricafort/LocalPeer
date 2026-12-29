//! Core P2P node runtime and locked trait boundaries for `LocalPeer`.
//!
//! Why this crate exists:
//! Encapsulates all `iroh 1.5` networking (`iroh-blobs`, `iroh-gossip`, `irpc 1.0`,
//! `pkarr`), persistent `ReplicaStore` SQLite synchronization, subscriber auto-pinning,
//! loopback HTTP `206 Partial Content` streaming, and the pluggable `LiveTransport`
//! abstraction so `localpeerd` and `localpeer-app` share one tested P2P engine.

pub mod device_sync;
pub mod dht_directory;
pub mod discovery;
pub mod gateway;
pub mod live;
pub mod membership;
pub mod node;
pub mod pkarr_dht;
pub mod provenance;
pub mod rpc;
pub mod safety;
pub mod store;
pub mod sync;
pub mod throttle;
pub mod wot_search;

use std::future::Future;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use localpeer_proto::{
    BlobHash, ChannelId, ChannelProfile, CommentEntry, CreationManifest, LiveSegmentAnnouncement,
    ReactionEntry, SignedBoost, SignedEnvelope, SponsorSlotManifest, ThreadModerationList,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use device_sync::{
    DEVICE_GRANTS_FILENAME, EPHEMERAL_PAIRING_TTL_SECS, EncryptedSyncBundle,
    EphemeralPairingOffer, EphemeralPairingPayload, LPPAIR_PREFIX, LPSYNC_MAGIC,
    PairingRedeemReport, SyncBundleImportReport, SyncBundlePayload, SyncPlaylistEntry,
    decode_pairing_code, encode_pairing_code, is_device_authorized, is_seedbox_rpc_authorized,
    load_device_grants, open_sync_bundle, pairing_payload_sas, save_device_grants,
    seal_sync_bundle, upsert_device_grant,
};
pub use dht_directory::{
    DhtDirectory, MAX_SLOT_CHANNELS, encode_directory_packet, extract_search_keywords,
    parse_directory_packet, query_to_dht_slots, sharded_topic_slot, slot_keypair,
};
pub use discovery::{
    DiscoveredPeer, DiscoveredPeerSummary, DiscoveryGossipMessage, DiscoveryNotification,
    LiveStreamReader, LiveStreamSnapshot, discovery_source_tier, global_directory_topic_id,
    normalize_topic_tag, tag_topic_id,
};
pub use gateway::HttpRangeGateway;
pub use live::{ChunkedBlobLive, verify_release_artifact};
pub use membership::{
    LPENC1_DEFAULT_CHUNK_SIZE, LPENC1_HEADER_LEN, LPENC1_MAGIC, LPENC1_MAX_CHUNK_SIZE,
    LPENC1_MIN_CHUNK_SIZE, LPENC1_TAG_LEN, Lpenc1Header, decrypt_lpenc1_chunk,
    decrypt_lpenc1_slice, decrypt_member_blob, encrypt_file_to_lpenc1, encrypt_lpenc1_chunk,
    encrypt_member_blob, issue_membership_pass, unseal_membership_pass,
};
pub use node::{ActiveLiveSession, LocalPeerNode, MemberStreamInfo, SubscribeSyncSummary};
pub use pkarr_dht::{
    MAX_PKARR_BEP44_BYTES, PkarrChannelPointer, build_signed_pkarr_packet,
    validate_for_subscriber_republish, verify_and_parse_pkarr_packet,
};
pub use provenance::{
    LifeboatEvidence, ProvenanceRecord, ProvenanceRegistry, ProvenanceVerdict,
    evaluate_lifeboat_claim,
};
pub use rpc::{
    GetStatusReq, ListCreationsReq, ListDisputesReq, LocalPeerRpcHandler, LocalPeerRpcMessage,
    LocalPeerRpcProtocol, MirrorChannelReq, RemoteCreationSummary, RemoteDisputeSummary,
    RemoteMirrorResult, RemoteSeedboxClient, RemoteStatus, RemoteVaultSettingsResult,
    SetUploadLimitReq, UnmirrorChannelReq, UpdateVaultSettingsReq,
};
pub use safety::{
    LocalSafetyPolicy, RefusedBlobFastFilter, SAFETY_POLICY_FILENAME, SafetyEvaluation,
    VISUAL_PHASH_MAX_HAMMING_BITS, normalize_hex_list,
};
pub use store::{ChannelAnalyticsSummary, PlaylistRecord, SqliteReplicaStore, VideoViewStats};
pub use sync::{LocalPeerSyncHandler, SyncRecord, channel_topic_id};
pub use throttle::{UploadBandwidthLimiter, kbps_to_bytes_per_sec};
pub use wot_search::{
    CURATED_LINKS_FILENAME, SEARCH_PACKS_DIR, SEARCH_PACKS_FILENAME, load_curated_links,
    load_search_packs, resolve_wot_tier, save_curated_links, save_search_packs,
    search_pack_mount_dir, search_pack_zip_path, upsert_curated_link, upsert_search_pack,
};

/// Shared lowercase hex encoder for `localpeer-node` submodules.
///
/// Why centralized here:
/// Eliminates duplicated hex codecs across `device_sync`, `safety`, and `node` while avoiding
/// an extra crate dependency.
pub(crate) fn hex_encode(bytes: &[u8]) -> String {
    const LUT: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(LUT[(b >> 4) as usize] as char);
        out.push(LUT[(b & 0x0f) as usize] as char);
    }
    out
}

/// Shared strict hex decoder for `localpeer-node` submodules (accepts upper/lowercase hex,
/// trims surrounding ASCII whitespace, rejects odd lengths or non-hex bytes).
pub(crate) fn hex_decode(s: &str) -> Result<Vec<u8>, ()> {
    let bytes = s.trim().as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return Err(());
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        let hi = hex_nibble(pair[0])?;
        let lo = hex_nibble(pair[1])?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

fn hex_nibble(b: u8) -> Result<u8, ()> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err(()),
    }
}

/// Generate 32 OS-CSPRNG random seed bytes using `iroh::SecretKey::generate`.
///
/// Why this helper lives in `localpeer-node`:
/// Keeps `localpeer-proto` 100% RNG-free (WASM-pure) while letting `localpeerd` generate
/// cryptographically secure Ed25519 seeds without pulling an extra `rand` crate version.
pub fn iroh_secret_key_random() -> [u8; 32] {
    iroh::SecretKey::generate().to_bytes()
}

static ATOMIC_TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Atomically writes `bytes` to `path` via a unique sibling temp file + `sync_all()` + `rename()`.
///
/// Why this helper exists:
/// Direct `std::fs::write` truncates the target file in place, so a power loss, crash, or
/// concurrent reader can observe a half-written JSON config (potentially wiping Family Mode or
/// device revocations). Writing to a unique temporary file in the same directory, applying
/// `0o600` permissions BEFORE writing sensitive bytes on Unix, flushing with `sync_all()`, and
/// atomically renaming guarantees readers see either the old or new complete file.
pub fn atomic_write_file(
    path: &Path,
    bytes: &[u8],
    restrict_owner_only: bool,
) -> Result<(), NodeError> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)
        .map_err(|e| NodeError::Storage(format!("create dir {}: {e}", parent.display())))?;

    let seq = ATOMIC_TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("localpeer");
    let tmp_path = parent.join(format!(".{file_name}.tmp.{pid}.{seq}"));

    let write_res = (|| -> std::io::Result<()> {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        if restrict_owner_only {
            use std::os::unix::fs::OpenOptionsExt;
            // Set 0o600 at creation time so sensitive state is never world-readable even briefly.
            opts.mode(0o600);
        }
        let mut file = opts.open(&tmp_path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(NodeError::Storage(format!(
            "atomic write temp {}: {err}",
            tmp_path.display()
        )));
    }

    // Explicitly tighten permissions on Unix in case process umask or platform quirks interacted.
    #[cfg(unix)]
    if restrict_owner_only {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    let _ = restrict_owner_only;

    if let Err(err) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(NodeError::Storage(format!(
            "atomic rename to {}: {err}",
            path.display()
        )));
    }
    Ok(())
}

/// ALPN identifier for LocalPeer catch-up metadata/social state synchronization.
pub const LOCALPEER_SYNC_ALPN: &[u8] = b"localpeer/sync/1";

/// ALPN identifier for authenticated Studio <-> `localpeerd` `irpc 1.0` control.
pub const LOCALPEER_RPC_ALPN: &[u8] = b"localpeer/rpc/1";

/// Errors returned by node networking, storage, and live transport operations.
#[derive(Debug, Error)]
pub enum NodeError {
    /// Underlying protocol verification or canonicalization failure.
    #[error("protocol error: {0}")]
    Proto(#[from] localpeer_proto::ProtoError),

    /// Comment or reaction from an unknown key failed pre-storage BLAKE3 PoW verification.
    #[error("rejected unverified peer message: insufficient proof-of-work")]
    InsufficientPow,

    /// Storage or SQLite replica failure.
    #[error("storage error: {0}")]
    Storage(String),

    /// Network transport or blob retrieval failure.
    #[error("transport error: {0}")]
    Transport(String),

    /// Requested blob or manifest does not exist locally or on connected peers.
    #[error("not found: {0}")]
    NotFound(String),
}

/// Relay transport selection for `LocalPeerNode` (`SPEC.md` §8).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub enum RelaySetting {
    /// Disable external relays (100% offline local tests and air-gapped LANs).
    Disabled,
    /// Use creator/community-operated custom relays (`RelayMode::Custom`).
    Custom(Vec<String>),
    /// Use iroh's default public relay map.
    #[default]
    Default,
}

/// Configuration for a local or 24/7 headless `LocalPeer` node.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct NodeConfig {
    /// Directory storing the SQLite replica DB, blob vault, and key material.
    pub data_dir: PathBuf,
    /// Maximum disk space allocated to subscriber auto-pinning (default 10 GiB).
    pub auto_pin_budget_bytes: u64,
    /// Minimum BLAKE3 leading-zero PoW bits required for unknown-key comments/reactions.
    pub unknown_key_pow_bits: u8,
    /// Port for the loopback HTTP `206 Partial Content` gateway (`0` = ephemeral).
    pub http_gateway_port: u16,
    /// Whether this node volunteers to co-seed subscribed channels automatically.
    pub auto_pin_enabled: bool,
    /// Relay configuration (`Disabled` in offline tests, `Custom` or `Default` in production).
    pub relay: RelaySetting,
    /// Privacy Mode (Hide Home IP): strip all direct IPv4/IPv6 UDP transports via `iroh`
    /// `clear_ip_transports()` and skip LAN mDNS so peers only connect via encrypted relays.
    #[serde(default)]
    pub relay_only: bool,
    /// Enable LAN mDNS peer discovery (`iroh-mdns-address-lookup`).
    pub enable_mdns: bool,
    /// Enable serverless BitTorrent Mainline DHT lookup (`iroh-mainline-address-lookup`).
    pub enable_mainline_dht: bool,
    /// Broadcast this channel's signed profile & creation metadata on the public P2P gossip mesh.
    pub public_discovery: bool,
    /// Optional home-ISP upload bandwidth cap in kilobits per second (`0` = unlimited;
    /// e.g. `10_000` = 10 Mbps = 1.25 MB/s).
    #[serde(default)]
    pub max_upload_kbps: u64,
    /// Optional initial peer targets (64-hex `ChannelId`s or `EndpointAddr` JSON tickets) to join on startup.
    pub bootstrap_peers: Vec<String>,
}

impl Default for NodeConfig {
    fn default() -> Self {
        Self {
            data_dir: PathBuf::from(".localpeer"),
            // 10 GiB default cache budget balances subscriber co-seeding with laptop SSD space.
            auto_pin_budget_bytes: 10 * 1024 * 1024 * 1024,
            // 18 bits (~80-120ms on consumer CPU) stops automated spam farms without hurting humans.
            unknown_key_pow_bits: 18,
            http_gateway_port: 0,
            auto_pin_enabled: true,
            relay: RelaySetting::Default,
            relay_only: false,
            enable_mdns: true,
            enable_mainline_dht: true,
            public_discovery: true,
            max_upload_kbps: 0,
            bootstrap_peers: Vec::new(),
        }
    }
}

/// Policy governing subscriber auto-pinning and LRU eviction.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AutoPinPolicy {
    /// Maximum bytes allowed for auto-pinned third-party creator blobs.
    pub budget_bytes: u64,
    /// Number of newest creations per subscribed `ChannelId` to keep pinned.
    pub latest_creations_per_channel: usize,
    /// On mobile/metered links, prevent background seeding unless unmetered + charging.
    pub seed_only_on_unmetered_power: bool,
}

/// Verifiable P2P swarm health and engagement metrics (replaces fakeable passive view counts).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SwarmStats {
    /// Number of active peers currently streaming or announcing interest in a creation.
    pub watching_now: u64,
    /// Number of subscriber peers holding/seeding the creation's blobs.
    pub peers_seeding: u64,
    /// Bytes served to peers during the current daemon session.
    pub bytes_uploaded: u64,
    /// Bytes downloaded from swarm peers during the current daemon session.
    pub bytes_downloaded: u64,
}

/// Deterministic local state store replacing legacy `iroh-docs 0.101`.
///
/// Why a dedicated trait instead of `iroh-docs`:
/// 1. Keeps the workspace cleanly unified on `iroh 1.5` + `iroh-blobs 0.105` + `irpc 1.0`.
/// 2. Enforces Ed25519 signature verification and pre-storage BLAKE3 micro-PoW checks
///    BEFORE persisting untrusted comments or reactions to SQLite.
/// 3. Upholds the non-ban invariant: direct subscriptions always persist and surface
///    unfiltered, and no method exists to globally ban a `ChannelId`.
pub trait ReplicaStore: Send + Sync {
    /// Persist a verified channel profile if its `seq` is newer than the stored copy.
    fn put_channel_profile(
        &self,
        envelope: SignedEnvelope<ChannelProfile>,
    ) -> impl Future<Output = Result<(), NodeError>> + Send;

    /// Fetch the latest stored profile for a channel.
    fn get_channel_profile(
        &self,
        channel: &ChannelId,
    ) -> impl Future<Output = Result<Option<SignedEnvelope<ChannelProfile>>, NodeError>> + Send;

    /// Persist a verified creation manifest.
    fn put_creation(
        &self,
        envelope: SignedEnvelope<CreationManifest>,
    ) -> impl Future<Output = Result<(), NodeError>> + Send;

    /// List creations published by a specific `ChannelId`, newest first.
    fn list_creations(
        &self,
        channel: &ChannelId,
    ) -> impl Future<Output = Result<Vec<SignedEnvelope<CreationManifest>>, NodeError>> + Send;

    /// Persist a signed, PoW-verified comment entry.
    fn put_comment(
        &self,
        envelope: SignedEnvelope<CommentEntry>,
        min_pow_bits: u8,
    ) -> impl Future<Output = Result<(), NodeError>> + Send;

    /// List comments on a creation alongside any author-signed `ThreadModerationList`.
    fn list_comments(
        &self,
        creation_author: &ChannelId,
        creation_slug: &str,
    ) -> impl Future<Output = Result<Vec<SignedEnvelope<CommentEntry>>, NodeError>> + Send;

    /// Persist a deterministic single-slot LWW Like/Dislike reaction per `(creation, voter)`.
    fn put_reaction(
        &self,
        envelope: SignedEnvelope<ReactionEntry>,
        min_pow_bits: u8,
    ) -> impl Future<Output = Result<(), NodeError>> + Send;

    /// Persist an author-signed thread moderation list (Pin/Heart/Hide within THAT thread only).
    fn put_thread_moderation(
        &self,
        envelope: SignedEnvelope<ThreadModerationList>,
    ) -> impl Future<Output = Result<(), NodeError>> + Send;

    /// Persist a hot-swappable sponsor slot manifest signed by its creator.
    fn put_sponsor_slot(
        &self,
        envelope: SignedEnvelope<SponsorSlotManifest>,
    ) -> impl Future<Output = Result<(), NodeError>> + Send;

    /// Fetch active, non-expired sponsor slots matching a creation slug at `now_unix`.
    fn active_sponsor_slots(
        &self,
        creator: &ChannelId,
        creation_slug: &str,
        now_unix: u64,
    ) -> impl Future<Output = Result<Vec<SignedEnvelope<SponsorSlotManifest>>, NodeError>> + Send;

    /// Persist a creator-countersigned SuperChat boost (MUST verify `creator_countersig`).
    fn put_signed_boost(
        &self,
        boost: SignedBoost,
    ) -> impl Future<Output = Result<(), NodeError>> + Send;

    /// Record a direct local subscription to a `ChannelId` (always bypasses spam filters).
    fn subscribe(
        &self,
        channel: ChannelId,
        auto_pin: bool,
    ) -> impl Future<Output = Result<(), NodeError>> + Send;

    /// Return all directly subscribed `ChannelId`s.
    fn list_subscriptions(&self) -> impl Future<Output = Result<Vec<ChannelId>, NodeError>> + Send;
}

/// Pluggable live-streaming transport trait.
///
/// Why this trait exists:
/// Decouples v0.1 `ChunkedBlobLive` (2-second CMAF/fMP4 chunks over `iroh-blobs` +
/// `iroh-gossip`) from v0.2 `MoqIrohLive` (`iroh-live` Media-over-QUIC peer tree fanout)
/// so higher layers never change when upgrading live transport.
pub trait LiveTransport: Send + Sync {
    /// Publish a single encoded live segment to the swarm and return its content hash.
    fn publish_segment(
        &self,
        announcement: SignedEnvelope<LiveSegmentAnnouncement>,
        segment_bytes: Vec<u8>,
    ) -> impl Future<Output = Result<BlobHash, NodeError>> + Send;

    /// Finalize an active live stream into a permanent VOD blob/manifest reference.
    fn end_stream(
        &self,
        stream_slug: &str,
    ) -> impl Future<Output = Result<BlobHash, NodeError>> + Send;
}

// TODO(v0.8+): Add optional `MoqIrohLive` (`iroh-live` Media-over-QUIC) adapter for `LiveTransport`.
