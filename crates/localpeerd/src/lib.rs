//! Library interface and `DaemonRpc` contract for `localpeerd`.
//!
//! Why CLI / `irpc` / MCP come first:
//! Following the headless-first invariant in `AGENTS.md`, every Studio and Viewer
//! action is defined as a typed RPC request here before `apps/localpeer-app` renders
//! any UI controls.

use std::future::Future;
use std::path::PathBuf;

use localpeer_node::{NodeError, SwarmStats};
use localpeer_proto::{
    BlobHash, ChannelId, CommentEntry, CreationManifest, MediaKind, SignedEnvelope,
    SponsorSlotManifest,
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

// TODO(M1B): Bind `DaemonRpc` to `irpc 1.0` endpoints and implement `localpeerd mcp` stdio server.
