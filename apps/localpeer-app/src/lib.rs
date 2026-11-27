//! Clean-room UI shell and local Studio API bridge for `LocalPeer` Viewer & Studio.
//!
//! Why this architecture works across Windows, macOS, Linux, and headless CI:
//! `apps/localpeer-app/ui/index.html` is a clean-room dark obsidian/slate + cyan/emerald
//! frontend backed by a loopback-only Axum control bridge wired directly to `LocalDaemon`
//! and `FfmpegMediaPipeline`. Users can launch it natively via `cargo run -p localpeer-app`
//! OR package the exact same `ui/` directory + `tauri.conf.json` into Tauri 2.12 desktop
//! installers (`.msi`, `.dmg`, `.AppImage`) without breaking headless Linux CI runners.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Json};
use axum::routing::{get, post};
use localpeer_media::{FfmpegMediaPipeline, MediaPipeline};
use localpeer_node::{NodeError, ReplicaStore};
use localpeer_proto::{MediaKind, SponsorSlotManifest, SponsorTarget};
use localpeerd::{DaemonRpc, LocalDaemon, PublishRequest};
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;

/// Embedded clean-room Studio & Cinema Player HTML/CSS/JS frontend.
pub const STUDIO_INDEX_HTML: &str = include_str!("../ui/index.html");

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
    top_encoder: Option<String>,
}

/// Build the clean-room Studio & Viewer loopback HTTP router bound to `daemon`.
pub async fn build_studio_router(daemon: LocalDaemon) -> Router {
    let top_encoder = FfmpegMediaPipeline::default()
        .probe_encoders()
        .await
        .ok()
        .and_then(|v| v.first().map(|e| e.ffmpeg_name().to_string()));
    let state = Arc::new(UiState {
        daemon,
        top_encoder,
    });

    Router::new()
        .route("/", get(|| async { Html(STUDIO_INDEX_HTML) }))
        .route("/api/status", get(api_status))
        .route("/api/publish", post(api_publish))
        .route("/api/social/{slug}", get(api_social))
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
    slug: String,
    title: String,
    blob: String,
    stream_url: String,
}

#[derive(Serialize)]
struct SponsorDto {
    campaign_id: String,
    sponsor_name: String,
    cta_title: String,
    cta_url: String,
    promo_code: Option<String>,
}

async fn api_status(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let Ok(status) = state.daemon.status().await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let creations_raw = state
        .daemon
        .node()
        .store()
        .list_creations(&status.channel_id)
        .await
        .unwrap_or_default();
    let creations: Vec<CreationDto> = creations_raw
        .into_iter()
        .filter_map(|env| {
            let first = env.payload.renditions.first()?;
            Some(CreationDto {
                slug: env.payload.slug,
                title: env.payload.title,
                blob: first.blob.to_hex(),
                stream_url: state.daemon.node().http_blob_url(&first.blob),
            })
        })
        .collect();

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

    Json(serde_json::json!({
        "channel_id": status.channel_id.to_hex(),
        "handle": status.handle,
        "http_gateway_url": status.http_gateway_url,
        "auto_pin_budget_bytes": status.auto_pin_budget_bytes,
        "top_encoder": state.top_encoder,
        "creations": creations,
        "active_sponsors": sponsors,
    }))
    .into_response()
}

#[derive(Deserialize)]
struct PublishBody {
    file_path: String,
    title: String,
}

async fn api_publish(
    State(state): State<Arc<UiState>>,
    Json(body): Json<PublishBody>,
) -> impl IntoResponse {
    match state
        .daemon
        .publish(PublishRequest {
            file_path: PathBuf::from(body.file_path),
            title: body.title,
            description_md: String::new(),
            kind: MediaKind::Video,
            slug: None,
        })
        .await
    {
        Ok(env) => (StatusCode::OK, Json(serde_json::json!({ "slug": env.payload.slug }))).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

async fn api_social(
    State(state): State<Arc<UiState>>,
    Path(slug): Path<String>,
) -> impl IntoResponse {
    let channel = state.daemon.node().channel_id();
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
}

#[derive(Deserialize)]
struct CommentBody {
    slug: String,
    body_md: String,
}

async fn api_comment(
    State(state): State<Arc<UiState>>,
    Json(body): Json<CommentBody>,
) -> impl IntoResponse {
    let channel = state.daemon.node().channel_id();
    match state.daemon.post_comment(channel, body.slug, body.body_md).await {
        Ok(_) => StatusCode::OK.into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct ReactBody {
    slug: String,
    vote: i8,
}

async fn api_react(
    State(state): State<Arc<UiState>>,
    Json(body): Json<ReactBody>,
) -> impl IntoResponse {
    let channel = state.daemon.node().channel_id();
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
