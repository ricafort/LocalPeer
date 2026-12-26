//! Headless `localpeerd` daemon library, identity persistence, and `DaemonRpc` implementation.
//!
//! Why CLI / `irpc` / MCP come first:
//! Following the headless-first invariant in `AGENTS.md`, every Studio and Viewer
//! action is defined as a typed RPC request here before `apps/localpeer-app` renders
//! any UI controls.

pub mod activitypub;
pub mod mcp;
pub mod mirror_sync;
pub mod public_web;
pub mod static_export;

use std::future::Future;
use std::path::{Path, PathBuf};

use localpeer_node::{LocalPeerNode, NodeConfig, NodeError, ReplicaStore, SwarmStats};
use localpeer_proto::{
    BlobHash, ChannelId, CommentEntry, CreationManifest, MediaKind, SignedEnvelope,
    SigningIdentity, SponsorSlotManifest, format_handle,
};
use serde::{Deserialize, Serialize};

/// Summary of the running daemon's identity, handle, and resource posture.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DaemonStatus {
    /// Permanent cryptographic channel identity.
    pub channel_id: ChannelId,
    /// Layer-1 deterministic handle (`@slug#tag`).
    pub handle: String,
    /// Loopback HTTP `206` gateway URL (`http://127.0.0.1:<port>`).
    pub http_gateway_url: String,
    /// Configured subscriber auto-pin disk budget in bytes.
    pub auto_pin_budget_bytes: u64,
    /// Current session swarm statistics.
    pub swarm: SwarmStats,
}

/// Request payload for publishing a local file to the P2P vault.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PublishRequest {
    /// Local path to the file to publish.
    pub file_path: PathBuf,
    /// Human-readable title.
    pub title: String,
    /// Optional Markdown description.
    pub description_md: String,
    /// Media classification (`Video`, `Audio`, `Article`, `AssetBundle`, etc.).
    pub kind: MediaKind,
    /// Optional slug override (derived from title if omitted).
    pub slug: Option<String>,
}

/// Typed control plane implemented by `localpeerd` and invoked over `irpc 1.0` or MCP.
pub trait DaemonRpc: Send + Sync {
    /// Inspect identity, loopback gateway URL, and swarm health.
    fn status(&self) -> impl Future<Output = Result<DaemonStatus, NodeError>> + Send;

    /// Hash, sign, store, and announce a local media creation.
    fn publish(
        &self,
        req: PublishRequest,
    ) -> impl Future<Output = Result<SignedEnvelope<CreationManifest>, NodeError>> + Send;

    /// Subscribe to a `ChannelId` and optionally auto-pin its newest uploads.
    fn subscribe(
        &self,
        channel: ChannelId,
        auto_pin: bool,
    ) -> impl Future<Output = Result<(), NodeError>> + Send;

    /// Sign (with micro-PoW when needed) and broadcast a comment on a creation.
    fn post_comment(
        &self,
        creation_author: ChannelId,
        creation_slug: String,
        body_md: String,
    ) -> impl Future<Output = Result<SignedEnvelope<CommentEntry>, NodeError>> + Send;

    /// Sign and broadcast a hot-swappable sponsor slot manifest across targeted creations.
    fn set_sponsor_slot(
        &self,
        manifest: SponsorSlotManifest,
    ) -> impl Future<Output = Result<SignedEnvelope<SponsorSlotManifest>, NodeError>> + Send;

    /// Resolve a `BlobHash` into a local loopback HTTP `206` streaming URL.
    fn local_stream_url(
        &self,
        blob: &BlobHash,
    ) -> impl Future<Output = Result<String, NodeError>> + Send;
}

/// Load an existing 32-byte Ed25519 seed from `<vault>/identity.key`, or generate and save a new one.
///
/// TODO(M2): Store the 32-byte seed inside OS secure storage (Windows Credential Manager /
/// macOS Keychain / Linux Secret Service) with optional 12-word BIP-39 recovery phrase export.
pub fn load_or_create_identity(vault_dir: &Path) -> Result<SigningIdentity, NodeError> {
    std::fs::create_dir_all(vault_dir)
        .map_err(|e| NodeError::Storage(format!("create vault dir: {e}")))?;
    let key_path = vault_dir.join("identity.key");
    if key_path.exists() {
        let raw = std::fs::read(&key_path)
            .map_err(|e| NodeError::Storage(format!("read identity.key: {e}")))?;
        let seed: [u8; 32] = raw
            .try_into()
            .map_err(|_| NodeError::Storage("identity.key must be exactly 32 bytes".to_string()))?;
        return Ok(SigningIdentity::from_seed(seed));
    }

    // Derive OS-CSPRNG seed via `iroh::SecretKey::generate` (no duplicate `rand` crate needed).
    let mut rng = rand_seed_bytes();
    let identity = SigningIdentity::from_seed(rng);
    let mut seed_bytes = identity.to_seed_bytes();
    // Why atomic_write_file(..., true): creates `identity.key` with restrictive `0600`
    // permissions BEFORE writing the Ed25519 secret seed and renames atomically so crashes
    // never leave a truncated key file or world-readable race window.
    let write_res = localpeer_node::atomic_write_file(&key_path, &seed_bytes, true);
    // Wipe both stack copies of the secret seed immediately.
    rng.fill(0);
    seed_bytes.fill(0);
    write_res?;
    Ok(identity)
}

/// Generates 32 OS-random bytes via `getrandom`-backed `blake3` keyed with `iroh::SecretKey`.
fn rand_seed_bytes() -> [u8; 32] {
    // Use `iroh`'s own OS-CSPRNG-backed SecretKey generator to avoid extra RNG crate versions.
    localpeer_node::iroh_secret_key_random()
}

/// In-process `LocalDaemon` backing `DaemonRpc` on top of `LocalPeerNode`.
pub struct LocalDaemon {
    node: LocalPeerNode,
    slug: String,
    pow_bits: u8,
}

impl LocalDaemon {
    /// Start a `LocalDaemon` from `config`, loading or creating the vault's `SigningIdentity`.
    pub async fn start(slug: String, config: NodeConfig) -> Result<Self, NodeError> {
        let identity = load_or_create_identity(&config.data_dir)?;
        let pow_bits = config.unknown_key_pow_bits;
        let node = LocalPeerNode::start(identity, config).await?;
        // Only publish an initial default `ChannelProfile` on a brand-new vault.
        // Why: unconditionally calling `publish_channel_profile(slug, slug, "")` on every
        // restart would overwrite the creator's saved display name, handle slug, and bio!
        let existing_profile = node
            .store()
            .get_channel_profile(&node.channel_id())
            .await
            .ok()
            .flatten();
        let effective_slug = if let Some(existing) = existing_profile {
            existing.payload.slug
        } else {
            let _ = node
                .publish_channel_profile(slug.clone(), slug.clone(), String::new())
                .await;
            slug
        };
        Ok(Self {
            node,
            slug: effective_slug,
            pow_bits,
        })
    }

    /// Borrow the underlying running `LocalPeerNode`.
    pub fn node(&self) -> &LocalPeerNode {
        &self.node
    }

    /// Gracefully shut down the daemon in place (safe to invoke through `Arc<UiState>`).
    pub async fn shutdown_in_place(&self) -> Result<(), NodeError> {
        self.node.shutdown_in_place().await
    }

    /// Gracefully shut down the daemon.
    pub async fn shutdown(self) -> Result<(), NodeError> {
        self.node.shutdown().await
    }
}

impl DaemonRpc for LocalDaemon {
    async fn status(&self) -> Result<DaemonStatus, NodeError> {
        let channel_id = self.node.channel_id();
        // Prefer the persisted ChannelProfile slug so handle renames in Studio survive restarts.
        let active_slug = self
            .node
            .store()
            .get_channel_profile(&channel_id)
            .await
            .ok()
            .flatten()
            .map(|p| p.payload.slug)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| self.slug.clone());
        let handle = format_handle(&active_slug, &channel_id)?;
        let (live_budget_bytes, _) = self.node.vault_settings();
        let (_, bytes_downloaded) = self.node.session_transfer_stats();
        Ok(DaemonStatus {
            channel_id,
            handle,
            http_gateway_url: self.node.http_gateway_base_url(),
            auto_pin_budget_bytes: live_budget_bytes,
            swarm: SwarmStats {
                watching_now: 0,
                peers_seeding: self.node.discovered_peers().len() as u64,
                bytes_uploaded: self.node.bytes_uploaded(),
                bytes_downloaded,
            },
        })
    }

    async fn publish(
        &self,
        req: PublishRequest,
    ) -> Result<SignedEnvelope<CreationManifest>, NodeError> {
        self.node
            .publish_file(
                &req.file_path,
                req.title,
                req.description_md,
                req.kind,
                req.slug,
            )
            .await
    }

    async fn subscribe(&self, channel: ChannelId, auto_pin: bool) -> Result<(), NodeError> {
        self.node.store().subscribe(channel, auto_pin).await
    }

    async fn post_comment(
        &self,
        creation_author: ChannelId,
        creation_slug: String,
        body_md: String,
    ) -> Result<SignedEnvelope<CommentEntry>, NodeError> {
        self.node
            .post_comment(creation_author, creation_slug, body_md, self.pow_bits, None)
            .await
    }

    async fn set_sponsor_slot(
        &self,
        manifest: SponsorSlotManifest,
    ) -> Result<SignedEnvelope<SponsorSlotManifest>, NodeError> {
        self.node.publish_sponsor_slot(manifest).await
    }

    async fn local_stream_url(&self, blob: &BlobHash) -> Result<String, NodeError> {
        Ok(self.node.http_blob_url(blob))
    }
}

// TODO(v0.8+): Expose remote `DaemonRpc` over `irpc 1.0` (`LOCALPEER_RPC_ALPN`) alongside existing `localpeerd mcp` stdio.
