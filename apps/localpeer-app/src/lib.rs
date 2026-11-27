//! Clean-room UI shell and local Studio/Discovery API bridge for `LocalPeer`.
//!
//! Wires `LocalDaemon`, `TantivySearchIndex` (`localpeer-ai`), `FfmpegMediaPipeline`
//! (`localpeer-media`), and `UniversalSubscriptionImporter` (`localpeer-bridge`) into a
//! loopback-only (`127.0.0.1`) web/Tauri shell with:
//! - Discover & Search (BM25 full-text `tantivy` search + topic swarm filtering)
//! - Subscriptions & Import (direct `iroh` Peer Ticket subscribe/auto-pin + CSV/NewPipe/FreeTube/OPML)
//! - Cinema Player (`J/K/L` hotkeys, HTTP `206` streaming, transparent Likes/Dislikes, SponsorSlot)
//! - 6-Tab `LocalPeer Studio`

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Json};
use axum::routing::{get, post};
use iroh::EndpointAddr;
use localpeer_ai::{SearchIndex, TantivySearchIndex};
use localpeer_bridge::{
    ImportedSubscription, SubscriptionImporter, UniversalSubscriptionImporter,
};
use localpeer_media::{FfmpegMediaPipeline, MediaPipeline};
use localpeer_node::{NodeError, ReplicaStore};
use localpeer_proto::{ChannelId, MediaKind, SponsorSlotManifest, SponsorTarget};
use localpeerd::{DaemonRpc, LocalDaemon};
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tokio::sync::RwLock;

/// Embedded clean-room Studio, Discover & Cinema Player HTML/CSS/JS frontend.
pub const STUDIO_INDEX_HTML: &str = include_str!("../ui/index.html");

/// Public privacy-preserving GitHub Pages deep-link launcher base URL.
const SHARE_LINK_BASE: &str = "https://ricafort.github.io/LocalPeer/#watch/";

/// Canonical 6-tab navigation sidebar for `LocalPeer Studio` (`SPEC.md` §6).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum StudioTab {
    Dashboard,
    Content,
    SwarmAnalytics,
    CommunityAndInbox,
    Earn,
    ChannelAndVaultSettings,
}

/// Familiar muscle-memory media player shortcuts implemented clean-room (`SPEC.md` §6).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlayerHotkey {
    SeekBack10s,
    PlayPause,
    SeekForward10s,
    Fullscreen,
    TheaterMode,
    Mute,
    JumpPercent(u8),
    FrameStep(i8),
}

/// Connection configuration allowing `localpeer-app` to drive either an embedded daemon
/// or a 24/7 headless `localpeerd` mini-PC over LAN/Tailscale `irpc 1.0`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AppShellConfig {
    pub remote_daemon_ticket: Option<String>,
    pub support_mode_enabled: bool,
}

impl Default for AppShellConfig {
    fn default() -> Self {
        Self {
            remote_daemon_ticket: None,
            support_mode_enabled: true,
        }
    }
}

struct UiState {
    daemon: LocalDaemon,
    search: TantivySearchIndex,
    top_encoder: Option<String>,
    imported_subs: RwLock<Vec<ImportedSubscription>>,
}

/// Build the clean-room Studio, Discover & Viewer loopback HTTP router bound to `daemon`.
pub async fn build_studio_router(daemon: LocalDaemon) -> Router {
    let top_encoder = FfmpegMediaPipeline::default()
        .probe_encoders()
        .await
        .ok()
        .and_then(|v| v.first().map(|e| e.ffmpeg_name().to_string()));

    let search = TantivySearchIndex::open_in_memory().expect("open in-memory tantivy");

    // Seed the local `tantivy` search index with all creations already stored in SQLite.
    let mut channels = vec![daemon.node().channel_id()];
    if let Ok(subs) = daemon.node().store().list_subscriptions().await {
        channels.extend(subs);
    }
    for ch in channels {
        if let Ok(list) = daemon.node().store().list_creations(&ch).await {
            for env in list {
                let _ = search.index_creation(env.author, &env.payload, None).await;
            }
        }
    }

    let state = Arc::new(UiState {
        daemon,
        search,
        top_encoder,
        imported_subs: RwLock::new(Vec::new()),
    });

    Router::new()
        .route("/", get(|| async { Html(STUDIO_INDEX_HTML) }))
        .route("/api/status", get(api_status))
        .route("/api/discover", get(api_discover))
        .route("/api/publish", post(api_publish))
        .route("/api/subscribe", post(api_subscribe))
        .route("/api/import-subscriptions", post(api_import_subscriptions))
        .route("/api/social/{creator}/{slug}", get(api_social))
        .route("/api/comment", post(api_comment))
        .route("/api/react", post(api_react))
        .route("/api/sponsor", post(api_sponsor))
        .with_state(state)
}

/// Bind and serve the LocalPeer Studio & Viewer shell strictly on `127.0.0.1:<port>`.
pub async fn serve_local_shell(
    daemon: LocalDaemon,
    port: u16,
) -> Result<(SocketAddr, tokio::task::JoinHandle<()>), NodeError> {
    let app = build_studio_router(daemon).await;
    let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], port)))
        .await
        .map_err(|e| NodeError::Transport(format!("bind studio ui: {e}")))?;
    let addr = listener
        .local_addr()
        .map_err(|e| NodeError::Transport(format!("studio ui local_addr: {e}")))?;
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok((addr, handle))
}

#[derive(Serialize)]
struct CreationDto {
    creator: String,
    slug: String,
    title: String,
    description_md: String,
    tags: Vec<String>,
    blob: String,
    stream_url: String,
    share_url: String,
    published_at: u64,
}

#[derive(Serialize)]
struct SponsorDto {
    campaign_id: String,
    sponsor_name: String,
    cta_title: String,
    cta_url: String,
    promo_code: Option<String>,
}

async fn collect_channel_creations(state: &UiState, channel: &ChannelId) -> Vec<CreationDto> {
    state
        .daemon
        .node()
        .store()
        .list_creations(channel)
        .await
        .unwrap_or_default()
        .into_iter()
        .filter_map(|env| {
            let first = env.payload.renditions.first()?;
            let blob_hex = first.blob.to_hex();
            Some(CreationDto {
                creator: env.author.to_hex(),
                slug: env.payload.slug,
                title: env.payload.title,
                description_md: env.payload.description_md,
                tags: env.payload.tags,
                stream_url: state.daemon.node().http_blob_url(&first.blob),
                share_url: format!("{SHARE_LINK_BASE}{blob_hex}"),
                blob: blob_hex,
                published_at: env.payload.published_at,
            })
        })
        .collect()
}

async fn api_status(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let Ok(status) = state.daemon.status().await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let creations = collect_channel_creations(&state, &status.channel_id).await;
    let p2p_subscriptions: Vec<String> = state
        .daemon
        .node()
        .store()
        .list_subscriptions()
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|c| c.to_hex())
        .collect();
    let imported_subscriptions = state.imported_subs.read().await.clone();

    let now = unix_now();
    let sponsors: Vec<SponsorDto> = state
        .daemon
        .node()
        .store()
        .active_sponsor_slots(&status.channel_id, "*", now)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|s| SponsorDto {
            campaign_id: s.payload.campaign_id,
            sponsor_name: s.payload.sponsor_name,
            cta_title: s.payload.cta_title,
            cta_url: s.payload.cta_url,
            promo_code: s.payload.promo_code,
        })
        .collect();

    // JSON-serialized `EndpointAddr` acts as a zero-server copy/paste peer ticket for LAN/Tailscale/global dialing.
    let peer_ticket = serde_json::to_string(&state.daemon.node().endpoint_addr()).unwrap_or_default();

    Json(serde_json::json!({
        "channel_id": status.channel_id.to_hex(),
        "handle": status.handle,
        "lifeboat_bio_snippet": format!("localpeer:{}", status.handle),
        "peer_ticket": peer_ticket,
        "http_gateway_url": status.http_gateway_url,
        "auto_pin_budget_bytes": status.auto_pin_budget_bytes,
        "top_encoder": state.top_encoder,
        "creations": creations,
        "active_sponsors": sponsors,
        "p2p_subscriptions": p2p_subscriptions,
        "imported_subscriptions": imported_subscriptions,
    }))
    .into_response()
}

#[derive(Deserialize)]
struct DiscoverQuery {
    #[serde(default)]
    q: String,
    #[serde(default)]
    topic: String,
}

/// Powers the Viewer `Discover & Search` screen using local `tantivy` BM25 search + topic filters.
async fn api_discover(
    State(state): State<Arc<UiState>>,
    Query(query): Query<DiscoverQuery>,
) -> impl IntoResponse {
    let mut channels = vec![state.daemon.node().channel_id()];
    if let Ok(subs) = state.daemon.node().store().list_subscriptions().await {
        for sub in subs {
            if !channels.contains(&sub) {
                channels.push(sub);
            }
        }
    }

    let mut all_items = Vec::new();
    for ch in &channels {
        all_items.extend(collect_channel_creations(&state, ch).await);
    }

    let q_trimmed = query.q.trim();
    let topic_trimmed = query.topic.trim().trim_start_matches('#').to_ascii_lowercase();

    let mut results: Vec<CreationDto> = if !q_trimmed.is_empty() {
        let hits = state.search.search(q_trimmed, 50).await.unwrap_or_default();
        let mut matched = Vec::new();
        for hit in hits {
            let creator_hex = hit.creator.to_hex();
            if let Some(pos) = all_items
                .iter()
                .position(|item| item.creator == creator_hex && item.slug == hit.slug)
            {
                matched.push(all_items.remove(pos));
            }
        }
        matched
    } else {
        all_items.sort_by(|a, b| b.published_at.cmp(&a.published_at));
        all_items
    };

    if !topic_trimmed.is_empty() && topic_trimmed != "all" {
        results.retain(|item| {
            item.tags
                .iter()
                .any(|t| t.trim_start_matches('#').eq_ignore_ascii_case(&topic_trimmed))
        });
    }

    Json(serde_json::json!({ "items": results }))
}

#[derive(Deserialize)]
struct PublishBody {
    file_path: String,
    title: String,
    #[serde(default)]
    description_md: String,
    #[serde(default)]
    tags: Vec<String>,
}

async fn api_publish(
    State(state): State<Arc<UiState>>,
    Json(body): Json<PublishBody>,
) -> impl IntoResponse {
    let clean_tags: Vec<String> = body
        .tags
        .into_iter()
        .map(|t| t.trim().trim_start_matches('#').to_ascii_lowercase())
        .filter(|t| !t.is_empty())
        .collect();

    let res = state
        .daemon
        .node()
        .publish_file_with_tags(
            &PathBuf::from(body.file_path),
            body.title,
            body.description_md,
            MediaKind::Video,
            None,
            clean_tags,
        )
        .await;

    match res {
        Ok(env) => {
            let _ = state
                .search
                .index_creation(env.author, &env.payload, None)
                .await;
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "slug": env.payload.slug,
                    "blob": env.payload.renditions[0].blob.to_hex(),
                })),
            )
                .into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct SubscribeBody {
    /// JSON `EndpointAddr` copied from another creator's LocalPeer node.
    peer_ticket: String,
    #[serde(default = "default_true")]
    auto_pin: bool,
}

fn default_true() -> bool {
    true
}

/// Subscribes to a remote creator by Peer Ticket, syncs manifests over QUIC, auto-pins blobs,
/// and indexes all synced creations into the local `tantivy` Discover index immediately.
async fn api_subscribe(
    State(state): State<Arc<UiState>>,
    Json(body): Json<SubscribeBody>,
) -> impl IntoResponse {
    let addr: EndpointAddr = match serde_json::from_str(body.peer_ticket.trim()) {
        Ok(a) => a,
        Err(e) => return (StatusCode::BAD_REQUEST, format!("invalid peer ticket JSON: {e}")).into_response(),
    };
    let channel = ChannelId::from_bytes(*addr.id.as_bytes());
    match state
        .daemon
        .node()
        .subscribe_and_sync(channel, addr, body.auto_pin)
        .await
    {
        Ok(summary) => {
            if let Ok(list) = state.daemon.node().store().list_creations(&channel).await {
                for env in list {
                    let _ = state
                        .search
                        .index_creation(env.author, &env.payload, None)
                        .await;
                }
            }
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "channel_id": channel.to_hex(),
                    "records_ingested": summary.records_ingested,
                    "blobs_pinned": summary.blobs_pinned,
                })),
            )
                .into_response()
        }
        Err(e) => (StatusCode::BAD_GATEWAY, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct ImportSubsBody {
    /// Raw text contents of `subscriptions.csv`, NewPipe `.json`, FreeTube `.db`/`.ndjson`, or OPML.
    content: String,
}

/// Imports viewer subscriptions 100% offline from CSV, NewPipe, FreeTube, or OPML files.
async fn api_import_subscriptions(
    State(state): State<Arc<UiState>>,
    Json(body): Json<ImportSubsBody>,
) -> impl IntoResponse {
    let importer = UniversalSubscriptionImporter::new();
    match importer.import_subscriptions(body.content.as_bytes()) {
        Ok(parsed) => {
            let count = parsed.len();
            let mut guard = state.imported_subs.write().await;
            for item in parsed {
                if !guard
                    .iter()
                    .any(|e| e.external_channel_id == item.external_channel_id)
                {
                    guard.push(item);
                }
            }
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "imported": count,
                    "total": guard.len(),
                })),
            )
                .into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

async fn api_social(
    State(state): State<Arc<UiState>>,
    Path((creator_hex, slug)): Path<(String, String)>,
) -> impl IntoResponse {
    let Ok(channel) = ChannelId::from_hex(&creator_hex) else {
        return (StatusCode::BAD_REQUEST, "invalid creator hex").into_response();
    };
    let comments: Vec<_> = state
        .daemon
        .node()
        .store()
        .list_comments(&channel, &slug)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|c| {
            serde_json::json!({
                "author": c.author.to_hex(),
                "body_md": c.payload.body_md,
            })
        })
        .collect();
    let (likes, dislikes) = state
        .daemon
        .node()
        .store()
        .reaction_tally(&channel, &slug)
        .unwrap_or((0, 0));

    Json(serde_json::json!({
        "likes": likes,
        "dislikes": dislikes,
        "comments": comments,
    }))
    .into_response()
}

#[derive(Deserialize)]
struct CommentBody {
    creator: String,
    slug: String,
    body_md: String,
}

async fn api_comment(
    State(state): State<Arc<UiState>>,
    Json(body): Json<CommentBody>,
) -> impl IntoResponse {
    let Ok(channel) = ChannelId::from_hex(&body.creator) else {
        return (StatusCode::BAD_REQUEST, "invalid creator hex").into_response();
    };
    match state.daemon.post_comment(channel, body.slug, body.body_md).await {
        Ok(_) => StatusCode::OK.into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct ReactBody {
    creator: String,
    slug: String,
    vote: i8,
}

async fn api_react(
    State(state): State<Arc<UiState>>,
    Json(body): Json<ReactBody>,
) -> impl IntoResponse {
    let Ok(channel) = ChannelId::from_hex(&body.creator) else {
        return (StatusCode::BAD_REQUEST, "invalid creator hex").into_response();
    };
    match state
        .daemon
        .node()
        .post_reaction(channel, body.slug, body.vote, 0, None)
        .await
    {
        Ok(_) => StatusCode::OK.into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct SponsorBody {
    sponsor_name: String,
    cta_title: String,
    cta_url: String,
    promo_code: Option<String>,
}

async fn api_sponsor(
    State(state): State<Arc<UiState>>,
    Json(body): Json<SponsorBody>,
) -> impl IntoResponse {
    let now = unix_now();
    let manifest = SponsorSlotManifest {
        campaign_id: format!("campaign-{now}"),
        target: SponsorTarget::AllCatalog,
        sponsor_name: body.sponsor_name,
        clip_blob: None,
        insert_at_chapter_index: None,
        insert_at_ms: None,
        cta_title: body.cta_title,
        cta_url: body.cta_url,
        promo_code: body.promo_code,
        active_from: now.saturating_sub(5),
        expires_at: now + 30 * 24 * 3600,
        seq: now,
    };
    match state.daemon.set_sponsor_slot(manifest).await {
        Ok(_) => StatusCode::OK.into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
