//! Authenticated `irpc 1.0` remote Studio <-> 24/7 seedbox control plane (`LOCALPEER_RPC_ALPN`).
//!
//! Why this exists:
//! Enables creators running an always-on headless `localpeerd` seedbox (Mini PC, NAS, VPS, or
//! Umbrel/CasaOS box) to inspect live status, list creations, adjust auto-pin disk budgets and
//! home-ISP upload bandwidth caps, trigger/remove channel mirrors, and review P2P `DisputeNotice`
//! inboxes remotely from their desktop Studio or CLI over encrypted QUIC — with zero central
//! servers, zero SSH tunnels, and zero copying of the root `LP1-...` Ed25519 private seed.
//!
//! Security boundary:
//! Every incoming QUIC connection AND every individual RPC request is authenticated against
//! `conn.remote_id()` (`ChannelId`):
//! - Same key (`remote == local`) OR an active, unrevoked, unexpired `DeviceSubKeyGrant` with
//!   role `DeviceSubKeyRole::SeedboxMirror` (highest verified `seq` wins).
//! - `ViewerSync` sub-keys are intentionally denied (least privilege).
//! - Revoking a sub-key (`seq + 1, revoked = true`) cuts off even an already-open QUIC session
//!   before the very next RPC executes.
//!
//! Wire format note (`irpc 1.0` / `postcard`):
//! Every request and response struct uses concrete, non-`#[serde(flatten)]`, non-`serde_json::Value`
//! Rust types so `postcard` serialization round-trips deterministically.

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use iroh::Endpoint;
use iroh::address_lookup::MemoryLookup;
use iroh::endpoint::Connection;
use iroh::protocol::{AcceptError, ProtocolHandler};
use iroh_blobs::store::fs::FsStore;
use irpc::channel::oneshot;
use irpc::rpc::read_request;
use irpc::{Client, WithChannels, rpc_requests};
use localpeer_proto::{ChannelId, format_handle};
use serde::{Deserialize, Serialize};
use tracing::{debug, warn};

use crate::discovery::NetworkDiscoveryState;
use crate::node::discovery_sync::{SubscribeSyncContext, subscribe_and_sync_components};
use crate::node::{parse_peer_target, unix_now};
use crate::store::SqliteReplicaStore;
use crate::{
    LOCALPEER_RPC_ALPN, NodeError, ReplicaStore, UploadBandwidthLimiter, is_seedbox_rpc_authorized,
    load_device_grants,
};

/// QUIC application error code returned when a caller lacks an active `SeedboxMirror` grant.
const RPC_ERR_UNAUTHORIZED: u32 = 401;

/// Live status snapshot returned by a remote `localpeerd` seedbox over `LOCALPEER_RPC_ALPN`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteStatus {
    pub channel_id: String,
    pub handle: String,
    pub uptime_secs: u64,
    pub total_creations: u64,
    pub own_uploads_bytes: u64,
    pub auto_pinned_bytes: u64,
    pub auto_pinned_blobs: u64,
    pub auto_pin_budget_bytes: u64,
    pub auto_pin_enabled: bool,
    pub max_upload_kbps: u64,
    pub bytes_uploaded: u64,
    pub bytes_downloaded: u64,
    pub discovered_peers: u64,
    pub mirrored_channels: Vec<String>,
    pub relay_only: bool,
    pub public_discovery: bool,
    pub total_views: u64,
    pub total_direct_p2p_streams: u64,
    pub total_outbound_bytes_seeded: u64,
}

/// Compact creation listing entry returned by `ListCreations`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteCreationSummary {
    pub creator: String,
    pub slug: String,
    pub title: String,
    pub kind: String,
    pub primary_blob: String,
    pub byte_len: u64,
    pub published_at: u64,
    pub members_only: bool,
}

/// Result returned after updating remote auto-pin budget / upload bandwidth settings.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteVaultSettingsResult {
    pub auto_pin_budget_bytes: u64,
    pub auto_pin_enabled: bool,
    pub evicted_blobs: u64,
    pub max_upload_kbps: u64,
}

/// Summary returned after instructing a remote seedbox to mirror/sync a creator channel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteMirrorResult {
    pub channel_id: String,
    pub records_ingested: u64,
    pub blobs_pinned: u64,
    pub blobs_evicted: u64,
}

/// Peer-to-peer copyright/provenance dispute inbox entry returned by `ListDisputes`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteDisputeSummary {
    pub dispute_id: String,
    pub claimant: String,
    pub target_creator: String,
    pub target_blob: String,
    pub target_slug: String,
    pub claimant_name: String,
    pub claimant_contact: String,
    pub claim_summary: String,
    pub evidence_url: Option<String>,
    pub created_at: u64,
    pub resolved: bool,
}

/// Request payload for `GetStatus`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GetStatusReq;

/// Request payload for `ListCreations`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ListCreationsReq {
    /// Optional 64-hex channel filter; `None` lists own channel plus mirrored subscriptions.
    pub channel_hex: Option<String>,
    /// Maximum creations to return (server clamps to `1..=500`).
    pub limit: u32,
}

/// Request payload for `UpdateVaultSettings`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UpdateVaultSettingsReq {
    pub auto_pin_budget_bytes: u64,
    pub auto_pin_enabled: bool,
    /// Optional home-ISP upload cap in kbps (`None` leaves current cap unchanged; `Some(0)` = unlimited).
    pub max_upload_kbps: Option<u64>,
}

/// Request payload for `SetUploadLimit`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SetUploadLimitReq {
    /// Upload cap in kilobits per second (`0` = unlimited).
    pub max_upload_kbps: u64,
}

/// Request payload for `MirrorChannel`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MirrorChannelReq {
    /// 64-hex `ChannelId` or `EndpointAddr` JSON ticket.
    pub target: String,
    pub auto_pin: bool,
}

/// Request payload for `UnmirrorChannel`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UnmirrorChannelReq {
    pub channel_hex: String,
}

/// Request payload for `ListDisputes`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ListDisputesReq;

/// Typed `irpc 1.0` control protocol served over `LOCALPEER_RPC_ALPN` (`b"localpeer/rpc/1"`).
#[rpc_requests(message = LocalPeerRpcMessage)]
#[derive(Debug, Serialize, Deserialize)]
pub enum LocalPeerRpcProtocol {
    #[rpc(tx = oneshot::Sender<Result<RemoteStatus, String>>)]
    GetStatus(GetStatusReq),
    #[rpc(tx = oneshot::Sender<Result<Vec<RemoteCreationSummary>, String>>)]
    ListCreations(ListCreationsReq),
    #[rpc(tx = oneshot::Sender<Result<RemoteVaultSettingsResult, String>>)]
    UpdateVaultSettings(UpdateVaultSettingsReq),
    #[rpc(tx = oneshot::Sender<Result<u64, String>>)]
    SetUploadLimit(SetUploadLimitReq),
    #[rpc(tx = oneshot::Sender<Result<RemoteMirrorResult, String>>)]
    MirrorChannel(MirrorChannelReq),
    #[rpc(tx = oneshot::Sender<Result<bool, String>>)]
    UnmirrorChannel(UnmirrorChannelReq),
    #[rpc(tx = oneshot::Sender<Result<Vec<RemoteDisputeSummary>, String>>)]
    ListDisputes(ListDisputesReq),
}

/// Server-side `iroh::protocol::ProtocolHandler` serving `LocalPeerRpcProtocol`.
///
/// Why cloneable component handles instead of `Arc<LocalPeerNode>`:
/// Registered on `iroh::protocol::Router` before `LocalPeerNode` finishes construction,
/// avoiding any self-referential `Arc` cycle while sharing live atomics and stores.
#[derive(Clone)]
pub struct LocalPeerRpcHandler {
    local_channel: ChannelId,
    data_dir: PathBuf,
    started_at: u64,
    store: SqliteReplicaStore,
    blobs: FsStore,
    endpoint: Endpoint,
    discovery: Arc<NetworkDiscoveryState>,
    memory_lookup: MemoryLookup,
    relay_only: bool,
    unknown_key_pow_bits: u8,
    auto_pin_budget_bytes: Arc<AtomicU64>,
    auto_pin_enabled: Arc<AtomicBool>,
    upload_limiter: UploadBandwidthLimiter,
    bytes_uploaded: Arc<AtomicU64>,
    bytes_fetched: Arc<AtomicU64>,
}

impl fmt::Debug for LocalPeerRpcHandler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalPeerRpcHandler")
            .field("local_channel", &self.local_channel)
            .finish()
    }
}

impl LocalPeerRpcHandler {
    /// Creates a new authenticated `LOCALPEER_RPC_ALPN` handler backed by live node state.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        local_channel: ChannelId,
        data_dir: PathBuf,
        started_at: u64,
        store: SqliteReplicaStore,
        blobs: FsStore,
        endpoint: Endpoint,
        discovery: Arc<NetworkDiscoveryState>,
        memory_lookup: MemoryLookup,
        relay_only: bool,
        unknown_key_pow_bits: u8,
        auto_pin_budget_bytes: Arc<AtomicU64>,
        auto_pin_enabled: Arc<AtomicBool>,
        upload_limiter: UploadBandwidthLimiter,
        bytes_uploaded: Arc<AtomicU64>,
        bytes_fetched: Arc<AtomicU64>,
    ) -> Self {
        Self {
            local_channel,
            data_dir,
            started_at,
            store,
            blobs,
            endpoint,
            discovery,
            memory_lookup,
            relay_only,
            unknown_key_pow_bits,
            auto_pin_budget_bytes,
            auto_pin_enabled,
            upload_limiter,
            bytes_uploaded,
            bytes_fetched,
        }
    }

    /// Re-reads verified `device_grants.json` so revocations (`seq + 1, revoked = true`) take
    /// effect immediately on the very next RPC call without restarting the seedbox.
    fn is_authorized(&self, remote_channel: &ChannelId) -> bool {
        let grants = load_device_grants(&self.data_dir);
        is_seedbox_rpc_authorized(&grants, &self.local_channel, remote_channel, unix_now())
    }

    async fn handle_message(&self, msg: LocalPeerRpcMessage) {
        match msg {
            LocalPeerRpcMessage::GetStatus(WithChannels { tx, .. }) => {
                let res = self.build_status().await.map_err(|e| e.to_string());
                let _ = tx.send(res).await;
            }
            LocalPeerRpcMessage::ListCreations(WithChannels { inner, tx, .. }) => {
                let res = self
                    .list_creations(inner.channel_hex.as_deref(), inner.limit)
                    .await
                    .map_err(|e| e.to_string());
                let _ = tx.send(res).await;
            }
            LocalPeerRpcMessage::UpdateVaultSettings(WithChannels { inner, tx, .. }) => {
                let res = self
                    .update_vault_settings(
                        inner.auto_pin_budget_bytes,
                        inner.auto_pin_enabled,
                        inner.max_upload_kbps,
                    )
                    .await
                    .map_err(|e| e.to_string());
                let _ = tx.send(res).await;
            }
            LocalPeerRpcMessage::SetUploadLimit(WithChannels { inner, tx, .. }) => {
                let res = self
                    .set_upload_limit(inner.max_upload_kbps)
                    .map_err(|e| e.to_string());
                let _ = tx.send(res).await;
            }
            LocalPeerRpcMessage::MirrorChannel(WithChannels { inner, tx, .. }) => {
                let res = self
                    .mirror_channel(&inner.target, inner.auto_pin)
                    .await
                    .map_err(|e| e.to_string());
                let _ = tx.send(res).await;
            }
            LocalPeerRpcMessage::UnmirrorChannel(WithChannels { inner, tx, .. }) => {
                let res = self
                    .unmirror_channel(&inner.channel_hex)
                    .map_err(|e| e.to_string());
                let _ = tx.send(res).await;
            }
            LocalPeerRpcMessage::ListDisputes(WithChannels { tx, .. }) => {
                let res = self.list_disputes().map_err(|e| e.to_string());
                let _ = tx.send(res).await;
            }
        }
    }

    async fn build_status(&self) -> Result<RemoteStatus, NodeError> {
        let slug = self
            .store
            .get_channel_profile(&self.local_channel)
            .await
            .ok()
            .flatten()
            .map(|p| p.payload.slug)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "seedbox".to_string());
        let handle = format_handle(&slug, &self.local_channel)
            .unwrap_or_else(|_| self.local_channel.to_hex());
        let summary = self
            .store
            .channel_analytics_summary(&self.local_channel)
            .unwrap_or_default();
        let mirrored_channels = self
            .store
            .list_subscriptions()
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|c| c.to_hex())
            .collect();

        Ok(RemoteStatus {
            channel_id: self.local_channel.to_hex(),
            handle,
            uptime_secs: unix_now().saturating_sub(self.started_at),
            total_creations: summary.total_creations,
            own_uploads_bytes: summary.vault_bytes,
            auto_pinned_bytes: summary.auto_pinned_bytes,
            auto_pinned_blobs: summary.auto_pinned_blobs,
            auto_pin_budget_bytes: self.auto_pin_budget_bytes.load(Ordering::Relaxed),
            auto_pin_enabled: self.auto_pin_enabled.load(Ordering::Relaxed),
            max_upload_kbps: self.upload_limiter.max_upload_kbps(),
            bytes_uploaded: self.bytes_uploaded.load(Ordering::Relaxed),
            bytes_downloaded: self.bytes_fetched.load(Ordering::Relaxed),
            discovered_peers: self.discovery.list_peers().len() as u64,
            mirrored_channels,
            relay_only: self.relay_only,
            public_discovery: self.discovery.is_public_broadcast_enabled(),
            total_views: summary.total_views,
            total_direct_p2p_streams: summary.total_direct_p2p_streams,
            total_outbound_bytes_seeded: summary.total_outbound_bytes_seeded,
        })
    }

    async fn list_creations(
        &self,
        channel_hex: Option<&str>,
        limit: u32,
    ) -> Result<Vec<RemoteCreationSummary>, NodeError> {
        let cap = limit.clamp(1, 500) as usize;
        let channels = match channel_hex.map(str::trim).filter(|s| !s.is_empty()) {
            Some(hex) => vec![ChannelId::from_hex(hex)?],
            None => {
                let mut list = vec![self.local_channel];
                if let Ok(subs) = self.store.list_subscriptions().await {
                    for ch in subs {
                        if !list.contains(&ch) {
                            list.push(ch);
                        }
                    }
                }
                list
            }
        };

        let mut items = Vec::new();
        for ch in channels {
            if let Ok(creations) = self.store.list_creations(&ch).await {
                for env in creations {
                    let (primary_blob, byte_len) = env
                        .payload
                        .renditions
                        .first()
                        .map(|r| (r.blob.to_hex(), r.byte_len))
                        .unwrap_or_default();
                    items.push(RemoteCreationSummary {
                        creator: env.author.to_hex(),
                        slug: env.payload.slug,
                        title: env.payload.title,
                        kind: format!("{:?}", env.payload.kind),
                        primary_blob,
                        byte_len,
                        published_at: env.created_at,
                        members_only: env.payload.member_tier_key_id.is_some(),
                    });
                }
            }
        }
        items.sort_by_key(|a| std::cmp::Reverse(a.published_at));
        items.truncate(cap);
        Ok(items)
    }

    async fn update_vault_settings(
        &self,
        budget_bytes: u64,
        auto_pin_enabled: bool,
        max_upload_kbps: Option<u64>,
    ) -> Result<RemoteVaultSettingsResult, NodeError> {
        self.auto_pin_budget_bytes
            .store(budget_bytes, Ordering::Relaxed);
        self.auto_pin_enabled
            .store(auto_pin_enabled, Ordering::Relaxed);
        self.store
            .set_setting("auto_pin_budget_bytes", &budget_bytes.to_string())?;
        self.store
            .set_setting("auto_pin_enabled", &auto_pin_enabled.to_string())?;
        let evicted = self.store.enforce_auto_pin_budget(budget_bytes)?;
        let evicted_blobs = evicted.len() as u64;
        for ev in evicted {
            let _ = self
                .blobs
                .tags()
                .delete(format!("autopin-{}", ev.to_hex()))
                .await;
        }
        let active_kbps = match max_upload_kbps {
            Some(kbps) => self.set_upload_limit(kbps)?,
            None => self.upload_limiter.max_upload_kbps(),
        };
        Ok(RemoteVaultSettingsResult {
            auto_pin_budget_bytes: budget_bytes,
            auto_pin_enabled,
            evicted_blobs,
            max_upload_kbps: active_kbps,
        })
    }

    fn set_upload_limit(&self, kbps: u64) -> Result<u64, NodeError> {
        self.upload_limiter.set_max_upload_kbps(kbps);
        self.store.set_setting("max_upload_kbps", &kbps.to_string())?;
        Ok(kbps)
    }

    async fn mirror_channel(
        &self,
        target: &str,
        auto_pin: bool,
    ) -> Result<RemoteMirrorResult, NodeError> {
        let (channel, addr) = parse_peer_target(target)?;
        let ctx = SubscribeSyncContext {
            data_dir: &self.data_dir,
            store: &self.store,
            blobs: &self.blobs,
            endpoint: &self.endpoint,
            discovery: &self.discovery,
            memory_lookup: &self.memory_lookup,
            relay_only: self.relay_only,
            unknown_key_pow_bits: self.unknown_key_pow_bits,
            auto_pin_enabled: &self.auto_pin_enabled,
            auto_pin_budget_bytes: &self.auto_pin_budget_bytes,
        };
        let summary = subscribe_and_sync_components(&ctx, channel, addr, auto_pin).await?;
        Ok(RemoteMirrorResult {
            channel_id: channel.to_hex(),
            records_ingested: summary.records_ingested as u64,
            blobs_pinned: summary.blobs_pinned as u64,
            blobs_evicted: summary.blobs_evicted as u64,
        })
    }

    fn unmirror_channel(&self, channel_hex: &str) -> Result<bool, NodeError> {
        let ch = ChannelId::from_hex(channel_hex.trim())?;
        self.store.unsubscribe_local(&ch)?;
        self.discovery.set_channel_protected(ch, false);
        Ok(true)
    }

    fn list_disputes(&self) -> Result<Vec<RemoteDisputeSummary>, NodeError> {
        let disputes = self.store.list_dispute_notices(&self.local_channel)?;
        Ok(disputes
            .into_iter()
            .map(|d| RemoteDisputeSummary {
                dispute_id: d.dispute_id.to_hex(),
                claimant: d.envelope.author.to_hex(),
                target_creator: d.target_creator.to_hex(),
                target_blob: d.envelope.payload.target_blob.to_hex(),
                target_slug: d.envelope.payload.target_slug,
                claimant_name: d.envelope.payload.claimant_name,
                claimant_contact: d.envelope.payload.claimant_contact,
                claim_summary: d.envelope.payload.claim_summary,
                evidence_url: d.envelope.payload.evidence_url,
                created_at: d.envelope.created_at,
                resolved: d.resolved,
            })
            .collect())
    }
}

impl ProtocolHandler for LocalPeerRpcHandler {
    async fn accept(&self, conn: Connection) -> Result<(), AcceptError> {
        let remote_channel = ChannelId::from_bytes(*conn.remote_id().as_bytes());
        if !self.is_authorized(&remote_channel) {
            warn!(
                remote = %remote_channel,
                "rejected unauthorized LOCALPEER_RPC_ALPN connection"
            );
            conn.close(RPC_ERR_UNAUTHORIZED.into(), b"permission denied");
            return Ok(());
        }

        debug!(remote = %remote_channel, "accepted authorized LOCALPEER_RPC_ALPN connection");
        while let Some(msg) = read_request::<LocalPeerRpcProtocol>(&conn)
            .await
            .map_err(AcceptError::from_err)?
        {
            // Re-check authorization on every request so revoking a DeviceSubKeyGrant cuts off
            // even long-lived pooled QUIC connections immediately.
            if !self.is_authorized(&remote_channel) {
                warn!(
                    remote = %remote_channel,
                    "revoking active LOCALPEER_RPC_ALPN session after DeviceSubKeyGrant revocation"
                );
                conn.close(RPC_ERR_UNAUTHORIZED.into(), b"permission denied");
                break;
            }
            self.handle_message(msg).await;
        }
        conn.closed().await;
        Ok(())
    }
}

/// Typed `irpc 1.0` client for controlling a remote `localpeerd` seedbox over `LOCALPEER_RPC_ALPN`.
#[derive(Clone, Debug)]
pub struct RemoteSeedboxClient {
    inner: Client<LocalPeerRpcProtocol>,
}

impl RemoteSeedboxClient {
    /// Creates a lazy `irpc 1.0` client dialing `addr` over `LOCALPEER_RPC_ALPN`.
    pub fn connect(endpoint: Endpoint, addr: impl Into<iroh::EndpointAddr>) -> Self {
        Self {
            inner: Client::iroh(endpoint, addr, LOCALPEER_RPC_ALPN),
        }
    }

    /// Fetches live status, disk/auto-pin stats, upload cap, and swarm metrics.
    pub async fn status(&self) -> Result<RemoteStatus, NodeError> {
        self.inner
            .rpc(GetStatusReq)
            .await
            .map_err(|e| NodeError::Transport(format!("remote RPC GetStatus failed: {e}")))?
            .map_err(NodeError::Storage)
    }

    /// Lists creations hosted by the remote seedbox (own channel + mirrored subscriptions if `None`).
    pub async fn list_creations(
        &self,
        channel_hex: Option<String>,
        limit: u32,
    ) -> Result<Vec<RemoteCreationSummary>, NodeError> {
        self.inner
            .rpc(ListCreationsReq { channel_hex, limit })
            .await
            .map_err(|e| NodeError::Transport(format!("remote RPC ListCreations failed: {e}")))?
            .map_err(NodeError::Storage)
    }

    /// Updates auto-pin budget, auto-pin toggle, and optional upload bandwidth cap (kbps).
    pub async fn update_vault_settings(
        &self,
        auto_pin_budget_bytes: u64,
        auto_pin_enabled: bool,
        max_upload_kbps: Option<u64>,
    ) -> Result<RemoteVaultSettingsResult, NodeError> {
        self.inner
            .rpc(UpdateVaultSettingsReq {
                auto_pin_budget_bytes,
                auto_pin_enabled,
                max_upload_kbps,
            })
            .await
            .map_err(|e| {
                NodeError::Transport(format!("remote RPC UpdateVaultSettings failed: {e}"))
            })?
            .map_err(NodeError::Storage)
    }

    /// Updates the remote seedbox's home-ISP upload bandwidth cap in kbps (`0` = unlimited).
    pub async fn set_upload_limit(&self, max_upload_kbps: u64) -> Result<u64, NodeError> {
        self.inner
            .rpc(SetUploadLimitReq { max_upload_kbps })
            .await
            .map_err(|e| NodeError::Transport(format!("remote RPC SetUploadLimit failed: {e}")))?
            .map_err(NodeError::Storage)
    }

    /// Instructs the remote seedbox to subscribe, sync, and optionally auto-pin `target`.
    pub async fn mirror_channel(
        &self,
        target: String,
        auto_pin: bool,
    ) -> Result<RemoteMirrorResult, NodeError> {
        self.inner
            .rpc(MirrorChannelReq { target, auto_pin })
            .await
            .map_err(|e| NodeError::Transport(format!("remote RPC MirrorChannel failed: {e}")))?
            .map_err(NodeError::Storage)
    }

    /// Stops mirroring `channel_hex` on the remote seedbox.
    pub async fn unmirror_channel(&self, channel_hex: String) -> Result<bool, NodeError> {
        self.inner
            .rpc(UnmirrorChannelReq { channel_hex })
            .await
            .map_err(|e| NodeError::Transport(format!("remote RPC UnmirrorChannel failed: {e}")))?
            .map_err(NodeError::Storage)
    }

    /// Fetches peer-to-peer `DisputeNotice` entries received by the remote seedbox.
    pub async fn list_disputes(&self) -> Result<Vec<RemoteDisputeSummary>, NodeError> {
        self.inner
            .rpc(ListDisputesReq)
            .await
            .map_err(|e| NodeError::Transport(format!("remote RPC ListDisputes failed: {e}")))?
            .map_err(NodeError::Storage)
    }
}
