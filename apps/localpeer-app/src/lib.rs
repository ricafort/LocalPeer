//! Clean-room UI shell and hardened local Studio/Discovery API bridge for `LocalPeer`.
//!
//! Security & Reliability posture:
//! - Loopback-only (`127.0.0.1`) HTTP binding.
//! - Strict same-origin CSRF guard (`Origin` + `Sec-Fetch-Site`) blocking cross-site websites
//!   from driving local Studio/upload/publish endpoints.
//! - Hardened security headers (`CSP`, `X-Frame-Options: DENY`, `X-Content-Type-Options: nosniff`,
//!   `Referrer-Policy: no-referrer`).
//! - URL scheme allowlisting (`https://` / `http://` only) preventing `javascript:` XSS injection.
//! - Automatic cleanup of staged upload files after `iroh-blobs` import to avoid 2x disk usage.
//! - Live cross-peer comments, likes/dislikes, and thread-scoped moderation synced over QUIC.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path as StdPath, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Json, Response};
use axum::routing::{get, post};
use futures_util::StreamExt;
use localpeer_ai::{SearchIndex, TantivySearchIndex};
use localpeer_bridge::{
    ImportedSubscription, SubscriptionImporter, UniversalSubscriptionImporter,
};
use localpeer_media::{FfmpegMediaPipeline, MediaPipeline};
use localpeer_node::{DiscoveryNotification, NodeError, ReplicaStore, node::parse_peer_target};
use localpeer_proto::{
    BlobHash, ChannelId, CreationManifest, MediaKind, SignedEnvelope, SponsorSlotManifest,
    SponsorTarget, format_handle,
};
use localpeerd::{DaemonRpc, LocalDaemon};
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;
use tokio::sync::RwLock;

/// Embedded clean-room Studio, Discover & Cinema Player HTML/CSS/JS frontend.
pub const STUDIO_INDEX_HTML: &str = include_str!("../ui/index.html");

/// Public privacy-preserving GitHub Pages deep-link launcher base URL.
const SHARE_LINK_BASE: &str = "https://ricafort.github.io/LocalPeer/#watch/";

/// Maximum thumbnail upload/fetch size (5 MiB).
const MAX_THUMBNAIL_BYTES: usize = 5 * 1024 * 1024;

/// Maximum text lengths enforced at the API boundary to prevent abuse or memory spikes.
const MAX_TITLE_CHARS: usize = 200;
const MAX_DESC_BYTES: usize = 32 * 1024;
const MAX_COMMENT_BYTES: usize = 4 * 1024;
const MAX_BIO_BYTES: usize = 2 * 1024;
const MAX_TAGS: usize = 16;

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
    search: Arc<TantivySearchIndex>,
    top_encoder: Option<String>,
    imported_subs: RwLock<Vec<ImportedSubscription>>,
}

/// Strict same-origin CSRF guard + security headers applied to every response.
///
/// Why this middleware is mandatory on `127.0.0.1`:
/// Any public website open in the user's browser can attempt cross-origin `fetch()` / `<form>`
/// requests to `http://127.0.0.1:4780/api/*`. Rejecting `Sec-Fetch-Site: cross-site` and any
/// non-loopback `Origin` header stops localhost CSRF attacks cold.
async fn security_middleware(req: Request, next: Next) -> Response {
    let is_mutating = !matches!(
        *req.method(),
        Method::GET | Method::HEAD | Method::OPTIONS
    );
    let is_api = req.uri().path().starts_with("/api/");

    if is_mutating || is_api {
        if let Some(sfs) = req
            .headers()
            .get("sec-fetch-site")
            .and_then(|v| v.to_str().ok())
            && sfs.eq_ignore_ascii_case("cross-site")
        {
            return (StatusCode::FORBIDDEN, "cross-site request blocked").into_response();
        }
        if let Some(origin) = req
            .headers()
            .get(header::ORIGIN)
            .and_then(|v| v.to_str().ok())
            && !is_allowed_loopback_origin(origin)
        {
            return (StatusCode::FORBIDDEN, "non-loopback Origin rejected").into_response();
        }
    }

    let mut resp = next.run(req).await;
    let headers = resp.headers_mut();
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'self'; img-src 'self' blob: data:; media-src 'self' http://127.0.0.1:* blob:; style-src 'self' 'unsafe-inline'; script-src 'self' 'unsafe-inline'; connect-src 'self' http://127.0.0.1:*; frame-ancestors 'none'; object-src 'none'; base-uri 'self'",
        ),
    );
    resp
}

/// Returns `true` strictly for loopback `http://127.0.0.1[:port]` or `http://localhost[:port]` origins.
pub fn is_allowed_loopback_origin(origin: &str) -> bool {
    let trimmed = origin.trim();
    if trimmed == "http://127.0.0.1" || trimmed == "http://localhost" {
        return true;
    }
    for prefix in ["http://127.0.0.1:", "http://localhost:"] {
        if let Some(port_str) = trimmed.strip_prefix(prefix) {
            return !port_str.is_empty() && port_str.chars().all(|c| c.is_ascii_digit());
        }
    }
    false
}

/// Allowlist external CTA/tip links strictly to `https://` or `http://` (blocks `javascript:` XSS).
pub fn is_safe_external_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

/// Build the clean-room Studio, Discover & Viewer loopback HTTP router bound to `daemon`.
pub async fn build_studio_router(daemon: LocalDaemon) -> Router {
    let top_encoder = FfmpegMediaPipeline::default()
        .probe_encoders()
        .await
        .ok()
        .and_then(|v| v.first().map(|e| e.ffmpeg_name().to_string()));

    let search = Arc::new(TantivySearchIndex::open_in_memory().expect("open in-memory tantivy"));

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
    for env in daemon.node().discovered_creations() {
        let _ = search.index_creation(env.author, &env.payload, None).await;
    }

    // Background indexer: automatically index newly discovered P2P network creations in real time.
    let mut disc_rx = daemon.node().subscribe_discovery_events();
    let search_bg = search.clone();
    tokio::spawn(async move {
        loop {
            match disc_rx.recv().await {
                Ok(DiscoveryNotification::CreationDiscovered(env)) => {
                    let _ = search_bg
                        .index_creation(env.author, &env.payload, None)
                        .await;
                }
                Ok(DiscoveryNotification::PeerUpdated(_)) => {}
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    let state = Arc::new(UiState {
        daemon,
        search,
        top_encoder,
        imported_subs: RwLock::new(Vec::new()),
    });

    // Streaming upload routes bypass Axum's 2 MiB default body cap so multi-GB 4K videos stream to disk.
    let upload_routes = Router::new()
        .route("/api/upload-file", post(api_upload_file))
        .route("/api/upload-thumbnail", post(api_upload_thumbnail))
        .layer(DefaultBodyLimit::disable());

    Router::new()
        .route("/", get(|| async { Html(STUDIO_INDEX_HTML) }))
        .route("/api/status", get(api_status))
        .route("/api/profile", post(api_update_profile))
        .route("/api/channel/{creator}", get(api_channel))
        .route("/api/discover", get(api_discover))
        .route("/api/discover-peer", post(api_discover_peer))
        .route("/api/discovery-settings", post(api_discovery_settings))
        .route("/api/thumb/{creator}/{blob}", get(api_thumbnail))
        .route("/api/watch", post(api_watch))
        .route("/api/publish", post(api_publish))
        .route("/api/creations/update", post(api_update_creation))
        .route("/api/creations/delete", post(api_delete_creation))
        .route("/api/subscribe", post(api_subscribe))
        .route("/api/import-subscriptions", post(api_import_subscriptions))
        .route("/api/social/{creator}/{slug}", get(api_social))
        .route("/api/comment", post(api_comment))
        .route("/api/react", post(api_react))
        .route("/api/inbox", get(api_inbox))
        .route("/api/moderate", post(api_moderate))
        .route("/api/analytics", get(api_analytics))
        .route("/api/sponsor", post(api_sponsor))
        .merge(upload_routes)
        .layer(middleware::from_fn(security_middleware))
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
    creator_handle: String,
    origin: String,
    slug: String,
    title: String,
    description_md: String,
    tags: Vec<String>,
    blob: String,
    byte_len: u64,
    duration_ms: Option<u64>,
    thumbnail_url: Option<String>,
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

fn manifest_to_dto(
    state: &UiState,
    env: SignedEnvelope<CreationManifest>,
    origin: &str,
    handle_map: &HashMap<ChannelId, String>,
) -> Option<CreationDto> {
    let first = env.payload.renditions.first()?;
    let blob_hex = first.blob.to_hex();
    let creator_hex = env.author.to_hex();
    let creator_handle = handle_map
        .get(&env.author)
        .cloned()
        .unwrap_or_else(|| format!("{}…", &creator_hex[..12]));
    let thumbnail_url = env
        .payload
        .thumbnail_blob
        .map(|tb| format!("/api/thumb/{}/{}", creator_hex, tb.to_hex()));

    Some(CreationDto {
        creator: creator_hex,
        creator_handle,
        origin: origin.to_string(),
        slug: env.payload.slug,
        title: env.payload.title,
        description_md: env.payload.description_md,
        tags: env.payload.tags,
        byte_len: first.byte_len,
        duration_ms: env.payload.duration_ms,
        thumbnail_url,
        stream_url: state.daemon.node().http_blob_url(&first.blob),
        share_url: format!("{SHARE_LINK_BASE}{blob_hex}"),
        blob: blob_hex,
        published_at: env.payload.published_at,
    })
}

async fn current_local_handle(state: &UiState) -> (String, String, String) {
    let ch = state.daemon.node().channel_id();
    if let Ok(Some(prof)) = state.daemon.node().store().get_channel_profile(&ch).await {
        let handle = format_handle(&prof.payload.slug, &ch).unwrap_or_else(|_| "@creator".into());
        return (handle, prof.payload.display_name, prof.payload.bio);
    }
    let fallback = state
        .daemon
        .status()
        .await
        .map(|s| s.handle)
        .unwrap_or_else(|_| "@creator".into());
    (fallback, "LocalPeer Creator".to_string(), String::new())
}

async fn build_handle_map(state: &UiState) -> HashMap<ChannelId, String> {
    let mut map = HashMap::new();
    let (local_handle, _, _) = current_local_handle(state).await;
    map.insert(state.daemon.node().channel_id(), local_handle);
    for peer in state.daemon.node().discovered_peers() {
        if let Some(handle) = peer.handle {
            map.insert(peer.channel_id, handle);
        }
    }
    map
}

async fn collect_channel_creations(
    state: &UiState,
    channel: &ChannelId,
    origin: &str,
    handle_map: &HashMap<ChannelId, String>,
) -> Vec<CreationDto> {
    state
        .daemon
        .node()
        .store()
        .list_creations(channel)
        .await
        .unwrap_or_default()
        .into_iter()
        .filter_map(|env| manifest_to_dto(state, env, origin, handle_map))
        .collect()
}

/// Remove a temporary file ONLY if it resides inside `<data_dir>/uploads/` (never deletes user originals).
async fn cleanup_staged_upload(state: &UiState, candidate: &StdPath) {
    let Ok(uploads_root) = std::path::absolute(state.daemon.node().data_dir().join("uploads")) else {
        return;
    };
    let Ok(abs_candidate) = std::path::absolute(candidate) else {
        return;
    };
    if abs_candidate.starts_with(&uploads_root) {
        let _ = tokio::fs::remove_file(abs_candidate).await;
    }
}

fn sanitize_tags(raw_tags: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    for raw in raw_tags {
        let clean: String = raw
            .trim()
            .trim_start_matches('#')
            .to_ascii_lowercase()
            .chars()
            .take(32)
            .collect();
        if !clean.is_empty() && !out.contains(&clean) {
            out.push(clean);
            if out.len() >= MAX_TAGS {
                break;
            }
        }
    }
    out
}

async fn api_status(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let Ok(status) = state.daemon.status().await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let (handle, display_name, bio) = current_local_handle(&state).await;
    let handle_map = build_handle_map(&state).await;
    let creations = collect_channel_creations(&state, &status.channel_id, "local", &handle_map).await;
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

    let peer_ticket = serde_json::to_string(&state.daemon.node().endpoint_addr()).unwrap_or_default();
    let discovered_peers = state.daemon.node().discovered_peers();
    let online_peer_count = discovered_peers.iter().filter(|p| p.online).count();

    Json(serde_json::json!({
        "channel_id": status.channel_id.to_hex(),
        "handle": handle,
        "display_name": display_name,
        "bio": bio,
        "lifeboat_bio_snippet": format!("localpeer:{handle}"),
        "peer_ticket": peer_ticket,
        "http_gateway_url": status.http_gateway_url,
        "auto_pin_budget_bytes": status.auto_pin_budget_bytes,
        "top_encoder": state.top_encoder,
        "public_discovery": state.daemon.node().is_public_discovery_enabled(),
        "online_peer_count": online_peer_count,
        "discovered_peers": discovered_peers,
        "creations": creations,
        "active_sponsors": sponsors,
        "p2p_subscriptions": p2p_subscriptions,
        "imported_subscriptions": imported_subscriptions,
    }))
    .into_response()
}

/// Returns a YouTube-style Channel Page snapshot (profile, online state, videos, sponsors).
async fn api_channel(
    State(state): State<Arc<UiState>>,
    Path(creator_hex): Path<String>,
) -> impl IntoResponse {
    let Ok(channel) = ChannelId::from_hex(creator_hex.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid creator ChannelId").into_response();
    };
    let self_ch = state.daemon.node().channel_id();
    let is_self = channel == self_ch;

    // Best-effort live refresh from remote creator (bounded 3s timeout, falls back cleanly to cache).
    if !is_self {
        let _ = state.daemon.node().sync_channel_social(channel).await;
    }

    let handle_map = build_handle_map(&state).await;
    let subs = state
        .daemon
        .node()
        .store()
        .list_subscriptions()
        .await
        .unwrap_or_default();
    let is_subscribed = subs.contains(&channel);
    let origin = if is_self {
        "local"
    } else if is_subscribed {
        "subscription"
    } else {
        "network"
    };

    let mut creations_map: HashMap<String, CreationDto> = HashMap::new();
    for env in state.daemon.node().discovered_creations() {
        if env.author == channel
            && let Some(dto) = manifest_to_dto(&state, env, origin, &handle_map)
        {
            creations_map.insert(dto.slug.clone(), dto);
        }
    }
    for dto in collect_channel_creations(&state, &channel, origin, &handle_map).await {
        creations_map.insert(dto.slug.clone(), dto);
    }
    let mut creations: Vec<CreationDto> = creations_map.into_values().collect();
    creations.sort_by(|a, b| b.published_at.cmp(&a.published_at));

    let profile = state
        .daemon
        .node()
        .store()
        .get_channel_profile(&channel)
        .await
        .ok()
        .flatten();
    let peer_info = state
        .daemon
        .node()
        .discovered_peers()
        .into_iter()
        .find(|p| p.channel_id == channel);

    let handle = profile
        .as_ref()
        .and_then(|p| format_handle(&p.payload.slug, &channel).ok())
        .or_else(|| peer_info.as_ref().and_then(|p| p.handle.clone()))
        .unwrap_or_else(|| format!("{}…", &creator_hex[..12]));
    let display_name = profile
        .as_ref()
        .map(|p| p.payload.display_name.clone())
        .or_else(|| peer_info.as_ref().and_then(|p| p.display_name.clone()))
        .unwrap_or_else(|| handle.clone());
    let bio = profile.map(|p| p.payload.bio).unwrap_or_default();
    let online = is_self || peer_info.is_some_and(|p| p.online);

    let now = unix_now();
    let sponsors: Vec<SponsorDto> = state
        .daemon
        .node()
        .store()
        .active_sponsor_slots(&channel, "*", now)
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
        "channel_id": channel.to_hex(),
        "handle": handle,
        "display_name": display_name,
        "bio": bio,
        "online": online,
        "is_self": is_self,
        "is_subscribed": is_subscribed,
        "creations": creations,
        "active_sponsors": sponsors,
    }))
    .into_response()
}

#[derive(Deserialize)]
struct UpdateProfileBody {
    display_name: String,
    slug: String,
    #[serde(default)]
    bio: String,
}

async fn api_update_profile(
    State(state): State<Arc<UiState>>,
    Json(body): Json<UpdateProfileBody>,
) -> impl IntoResponse {
    let display_name = body.display_name.trim().to_string();
    if display_name.is_empty() || display_name.chars().count() > 80 {
        return (StatusCode::BAD_REQUEST, "display name must be 1..80 characters").into_response();
    }
    if body.bio.len() > MAX_BIO_BYTES {
        return (StatusCode::BAD_REQUEST, "bio exceeds 2 KiB limit").into_response();
    }
    match state
        .daemon
        .node()
        .publish_channel_profile(display_name, body.slug, body.bio)
        .await
    {
        Ok(env) => {
            let handle = format_handle(&env.payload.slug, &env.author).unwrap_or_default();
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "handle": handle,
                    "display_name": env.payload.display_name,
                })),
            )
                .into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct UploadQuery {
    #[serde(default = "default_upload_name")]
    filename: String,
}

fn default_upload_name() -> String {
    "upload.mp4".to_string()
}

fn sanitize_filename(raw: &str) -> String {
    let base = StdPath::new(raw)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("media.mp4");
    let clean: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(96)
        .collect();
    if clean.is_empty() {
        "media.mp4".to_string()
    } else {
        clean
    }
}

/// Streams a drag-and-drop media upload straight to `<data_dir>/uploads/` without buffering in RAM.
async fn api_upload_file(
    State(state): State<Arc<UiState>>,
    Query(q): Query<UploadQuery>,
    body: Body,
) -> impl IntoResponse {
    let uploads_dir = state.daemon.node().data_dir().join("uploads");
    if let Err(e) = tokio::fs::create_dir_all(&uploads_dir).await {
        return (StatusCode::INTERNAL_SERVER_ERROR, format!("mkdir uploads: {e}")).into_response();
    }
    let safe = sanitize_filename(&q.filename);
    let dest = uploads_dir.join(format!("{}-{safe}", unix_now()));
    let mut file = match tokio::fs::File::create(&dest).await {
        Ok(f) => f,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, format!("create upload: {e}")).into_response(),
    };

    let mut stream = body.into_data_stream();
    let mut total_bytes: u64 = 0;
    while let Some(chunk) = stream.next().await {
        match chunk {
            Ok(bytes) => {
                if let Err(e) = file.write_all(&bytes).await {
                    return (StatusCode::INTERNAL_SERVER_ERROR, format!("write upload: {e}")).into_response();
                }
                total_bytes += bytes.len() as u64;
            }
            Err(e) => return (StatusCode::BAD_REQUEST, format!("read upload stream: {e}")).into_response(),
        }
    }
    let _ = file.flush().await;
    drop(file);
    let abs_dest = std::path::absolute(&dest).unwrap_or(dest);

    (
        StatusCode::OK,
        Json(serde_json::json!({
            "path": abs_dest.to_string_lossy(),
            "size_bytes": total_bytes,
        })),
    )
        .into_response()
}

/// Stores an auto-captured or creator-uploaded 16:9 thumbnail (<= 5 MiB) into `<data_dir>/uploads/`.
async fn api_upload_thumbnail(
    State(state): State<Arc<UiState>>,
    Query(q): Query<UploadQuery>,
    body: Body,
) -> impl IntoResponse {
    let uploads_dir = state.daemon.node().data_dir().join("uploads");
    if let Err(e) = tokio::fs::create_dir_all(&uploads_dir).await {
        return (StatusCode::INTERNAL_SERVER_ERROR, format!("mkdir uploads: {e}")).into_response();
    }
    let safe = sanitize_filename(&q.filename);
    let dest = uploads_dir.join(format!("{}-thumb-{safe}", unix_now()));
    let mut file = match tokio::fs::File::create(&dest).await {
        Ok(f) => f,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, format!("create thumb: {e}")).into_response(),
    };

    let mut stream = body.into_data_stream();
    let mut total_bytes: usize = 0;
    while let Some(chunk) = stream.next().await {
        match chunk {
            Ok(bytes) => {
                total_bytes += bytes.len();
                if total_bytes > MAX_THUMBNAIL_BYTES {
                    return (StatusCode::PAYLOAD_TOO_LARGE, "thumbnail exceeds 5 MiB").into_response();
                }
                if let Err(e) = file.write_all(&bytes).await {
                    return (StatusCode::INTERNAL_SERVER_ERROR, format!("write thumb: {e}")).into_response();
                }
            }
            Err(e) => return (StatusCode::BAD_REQUEST, format!("read thumb stream: {e}")).into_response(),
        }
    }
    let _ = file.flush().await;
    drop(file);
    let abs_dest = std::path::absolute(&dest).unwrap_or(dest);

    (
        StatusCode::OK,
        Json(serde_json::json!({
            "path": abs_dest.to_string_lossy(),
        })),
    )
        .into_response()
}

/// Fetches a creation's 16:9 thumbnail blob (locally or on demand from the creator over P2P).
async fn api_thumbnail(
    State(state): State<Arc<UiState>>,
    Path((creator_hex, blob_hex)): Path<(String, String)>,
) -> impl IntoResponse {
    let Ok(creator) = ChannelId::from_hex(&creator_hex) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let Ok(blob) = BlobHash::from_hex(&blob_hex) else {
        return StatusCode::BAD_REQUEST.into_response();
    };

    match state
        .daemon
        .node()
        .read_blob_bytes(creator, blob, MAX_THUMBNAIL_BYTES)
        .await
    {
        Ok(bytes) => {
            let content_type = if bytes.starts_with(b"\x89PNG") {
                "image/png"
            } else if bytes.starts_with(b"RIFF") && bytes.len() > 12 && &bytes[8..12] == b"WEBP" {
                "image/webp"
            } else {
                "image/jpeg"
            };
            let mut resp = Response::new(Body::from(bytes));
            resp.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static(content_type),
            );
            resp.headers_mut().insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=86400"),
            );
            resp
        }
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

#[derive(Deserialize)]
struct DiscoverQuery {
    #[serde(default)]
    q: String,
    #[serde(default)]
    topic: String,
    #[serde(default)]
    scope: String,
    #[serde(default)]
    internet: bool,
}

async fn api_discover(
    State(state): State<Arc<UiState>>,
    Query(query): Query<DiscoverQuery>,
) -> impl IntoResponse {
    let q_trimmed = query.q.trim();
    let topic_trimmed = query.topic.trim().trim_start_matches('#').to_ascii_lowercase();
    let topic_opt = if !topic_trimmed.is_empty() && topic_trimmed != "all" {
        Some(topic_trimmed.as_str())
    } else {
        None
    };

    if q_trimmed.len() == 64
        && q_trimmed.chars().all(|c| c.is_ascii_hexdigit())
        && let Ok(summary) = state.daemon.node().connect_and_discover_peer(q_trimmed).await
    {
        for env in state.daemon.node().discovered_creations() {
            if env.author == summary.channel_id {
                let _ = state
                    .search
                    .index_creation(env.author, &env.payload, None)
                    .await;
            }
        }
    } else if query.internet {
        let found = state
            .daemon
            .node()
            .search_internet(q_trimmed, topic_opt)
            .await;
        if !found.is_empty() {
            for env in state.daemon.node().discovered_creations() {
                let _ = state
                    .search
                    .index_creation(env.author, &env.payload, None)
                    .await;
            }
        }
    }

    let handle_map = build_handle_map(&state).await;
    let self_ch = state.daemon.node().channel_id();
    let subs = state
        .daemon
        .node()
        .store()
        .list_subscriptions()
        .await
        .unwrap_or_default();

    let mut all_items: Vec<CreationDto> = Vec::new();
    let mut seen: HashMap<(String, String), usize> = HashMap::new();

    let mut push_dedup = |item: CreationDto| {
        let key = (item.creator.clone(), item.slug.clone());
        if let Some(&idx) = seen.get(&key) {
            all_items[idx] = item;
        } else {
            seen.insert(key, all_items.len());
            all_items.push(item);
        }
    };

    for env in state.daemon.node().discovered_creations() {
        let origin = if subs.contains(&env.author) {
            "subscription"
        } else {
            "network"
        };
        if let Some(dto) = manifest_to_dto(&state, env, origin, &handle_map) {
            push_dedup(dto);
        }
    }

    for sub in &subs {
        if *sub == self_ch {
            continue;
        }
        for dto in collect_channel_creations(&state, sub, "subscription", &handle_map).await {
            push_dedup(dto);
        }
    }

    for dto in collect_channel_creations(&state, &self_ch, "local", &handle_map).await {
        push_dedup(dto);
    }

    let scope = query.scope.trim().to_ascii_lowercase();
    if !scope.is_empty() && scope != "all" {
        all_items.retain(|item| item.origin == scope);
    }

    let mut results: Vec<CreationDto> = if !q_trimmed.is_empty() {
        let q_lower = q_trimmed.to_ascii_lowercase();
        let q_no_at = q_lower.trim_start_matches('@');
        let hits = state.search.search(q_trimmed, 80).await.unwrap_or_default();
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
        for item in all_items {
            if item.creator.to_ascii_lowercase().contains(q_no_at)
                || item.creator_handle.to_ascii_lowercase().contains(q_no_at)
                || item.title.to_ascii_lowercase().contains(&q_lower)
                || item.description_md.to_ascii_lowercase().contains(&q_lower)
                || item
                    .tags
                    .iter()
                    .any(|t| t.to_ascii_lowercase().contains(q_lower.trim_start_matches('#')))
            {
                matched.push(item);
            }
        }
        matched
    } else {
        all_items.sort_by(|a, b| b.published_at.cmp(&a.published_at));
        all_items
    };

    if let Some(topic) = topic_opt {
        results.retain(|item| {
            item.tags
                .iter()
                .any(|t| t.trim_start_matches('#').eq_ignore_ascii_case(topic))
        });
    }

    let peers = state.daemon.node().discovered_peers();
    let online_peer_count = peers.iter().filter(|p| p.online).count();

    Json(serde_json::json!({
        "items": results,
        "peers": peers,
        "online_peer_count": online_peer_count,
    }))
}

#[derive(Deserialize)]
struct DiscoverPeerBody {
    target: String,
}

async fn api_discover_peer(
    State(state): State<Arc<UiState>>,
    Json(body): Json<DiscoverPeerBody>,
) -> impl IntoResponse {
    match state
        .daemon
        .node()
        .connect_and_discover_peer(&body.target)
        .await
    {
        Ok(summary) => {
            for env in state.daemon.node().discovered_creations() {
                if env.author == summary.channel_id {
                    let _ = state
                        .search
                        .index_creation(env.author, &env.payload, None)
                        .await;
                }
            }
            (StatusCode::OK, Json(summary)).into_response()
        }
        Err(e) => (StatusCode::BAD_GATEWAY, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct DiscoverySettingsBody {
    public_discovery: bool,
}

async fn api_discovery_settings(
    State(state): State<Arc<UiState>>,
    Json(body): Json<DiscoverySettingsBody>,
) -> impl IntoResponse {
    match state
        .daemon
        .node()
        .set_public_discovery(body.public_discovery)
        .await
    {
        Ok(()) => (
            StatusCode::OK,
            Json(serde_json::json!({ "public_discovery": body.public_discovery })),
        )
            .into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct WatchBody {
    creator: String,
    blob: String,
}

async fn api_watch(
    State(state): State<Arc<UiState>>,
    Json(body): Json<WatchBody>,
) -> impl IntoResponse {
    let Ok(creator) = ChannelId::from_hex(body.creator.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid creator hex").into_response();
    };
    let Ok(blob) = BlobHash::from_hex(body.blob.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid blob hex").into_response();
    };

    match state.daemon.node().ensure_blob_available(creator, blob).await {
        Ok(fetched_from_network) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "stream_url": state.daemon.node().http_blob_url(&blob),
                "fetched_from_network": fetched_from_network,
            })),
        )
            .into_response(),
        Err(e) => (StatusCode::BAD_GATEWAY, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct PublishBody {
    file_path: String,
    #[serde(default)]
    thumbnail_path: Option<String>,
    title: String,
    #[serde(default)]
    description_md: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    duration_ms: Option<u64>,
}

async fn api_publish(
    State(state): State<Arc<UiState>>,
    Json(body): Json<PublishBody>,
) -> impl IntoResponse {
    let title = body.title.trim().to_string();
    if title.is_empty() || title.chars().count() > MAX_TITLE_CHARS {
        return (StatusCode::BAD_REQUEST, "title must be 1..200 characters").into_response();
    }
    if body.description_md.len() > MAX_DESC_BYTES {
        return (StatusCode::BAD_REQUEST, "description exceeds 32 KiB limit").into_response();
    }

    let clean_tags = sanitize_tags(body.tags);
    let media_path = PathBuf::from(body.file_path.trim());
    let thumb_buf = body
        .thumbnail_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);

    let res = state
        .daemon
        .node()
        .publish_media_with_thumbnail(
            &media_path,
            thumb_buf.as_deref(),
            title,
            body.description_md,
            MediaKind::Video,
            None,
            clean_tags,
            body.duration_ms,
        )
        .await;

    // Clean up temporary copies inside `<data_dir>/uploads/` after iroh-blobs finishes hashing.
    cleanup_staged_upload(&state, &media_path).await;
    if let Some(ref tp) = thumb_buf {
        cleanup_staged_upload(&state, tp).await;
    }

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
                    "has_thumbnail": env.payload.thumbnail_blob.is_some(),
                })),
            )
                .into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct UpdateCreationBody {
    slug: String,
    title: String,
    #[serde(default)]
    description_md: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    thumbnail_path: Option<String>,
}

async fn api_update_creation(
    State(state): State<Arc<UiState>>,
    Json(body): Json<UpdateCreationBody>,
) -> impl IntoResponse {
    let title = body.title.trim().to_string();
    if title.is_empty() || title.chars().count() > MAX_TITLE_CHARS {
        return (StatusCode::BAD_REQUEST, "title must be 1..200 characters").into_response();
    }
    if body.description_md.len() > MAX_DESC_BYTES {
        return (StatusCode::BAD_REQUEST, "description exceeds 32 KiB limit").into_response();
    }
    let clean_tags = sanitize_tags(body.tags);
    let thumb_buf = body
        .thumbnail_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);

    let res = state
        .daemon
        .node()
        .update_creation_metadata(
            body.slug.trim(),
            title,
            body.description_md,
            clean_tags,
            thumb_buf.as_deref(),
        )
        .await;

    if let Some(ref tp) = thumb_buf {
        cleanup_staged_upload(&state, tp).await;
    }

    match res {
        Ok(env) => {
            let _ = state
                .search
                .index_creation(env.author, &env.payload, None)
                .await;
            (StatusCode::OK, Json(serde_json::json!({ "slug": env.payload.slug }))).into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct DeleteCreationBody {
    slug: String,
}

async fn api_delete_creation(
    State(state): State<Arc<UiState>>,
    Json(body): Json<DeleteCreationBody>,
) -> impl IntoResponse {
    match state.daemon.node().delete_creation(body.slug.trim()) {
        Ok(deleted) => (StatusCode::OK, Json(serde_json::json!({ "deleted": deleted }))).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct SubscribeBody {
    peer_ticket: String,
    #[serde(default = "default_true")]
    auto_pin: bool,
}

fn default_true() -> bool {
    true
}

async fn api_subscribe(
    State(state): State<Arc<UiState>>,
    Json(body): Json<SubscribeBody>,
) -> impl IntoResponse {
    let (channel, addr) = match parse_peer_target(&body.peer_ticket) {
        Ok(parsed) => parsed,
        Err(e) => return (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    };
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
    content: String,
}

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

    // Pull latest live comments, likes/dislikes, moderation list & sponsors from remote creator.
    if channel != state.daemon.node().channel_id() {
        let _ = state.daemon.node().sync_channel_social(channel).await;
    }

    let handle_map = build_handle_map(&state).await;
    let mod_list = state
        .daemon
        .node()
        .store()
        .get_thread_moderation(&channel, &slug)
        .ok()
        .flatten()
        .map(|e| e.payload);

    let pinned_id = mod_list.as_ref().and_then(|m| m.pinned_comment);
    let hearted = mod_list
        .as_ref()
        .map(|m| m.hearted_comments.clone())
        .unwrap_or_default();
    let hidden = mod_list
        .as_ref()
        .map(|m| m.hidden_comments.clone())
        .unwrap_or_default();

    let mut comments: Vec<_> = state
        .daemon
        .node()
        .store()
        .list_comments(&channel, &slug)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|c| {
            let cid = c.payload.comment_id;
            let author_hex = c.author.to_hex();
            let author_handle = handle_map
                .get(&c.author)
                .cloned()
                .unwrap_or_else(|| format!("{}…", &author_hex[..12]));
            let is_pinned = pinned_id == Some(cid);
            serde_json::json!({
                "comment_id": cid.to_hex(),
                "author": author_hex,
                "author_handle": author_handle,
                "body_md": c.payload.body_md,
                "created_at": c.created_at,
                "pinned": is_pinned,
                "hearted": hearted.contains(&cid),
                "hidden": hidden.contains(&cid),
            })
        })
        .collect();

    // Surface pinned comment cleanly at the top of the thread.
    comments.sort_by(|a, b| {
        let pa = a["pinned"].as_bool().unwrap_or(false);
        let pb = b["pinned"].as_bool().unwrap_or(false);
        pb.cmp(&pa)
    });

    let (likes, dislikes) = state
        .daemon
        .node()
        .store()
        .reaction_tally(&channel, &slug)
        .unwrap_or((0, 0));

    let now = unix_now();
    let sponsors: Vec<SponsorDto> = state
        .daemon
        .node()
        .store()
        .active_sponsor_slots(&channel, &slug, now)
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
        "likes": likes,
        "dislikes": dislikes,
        "comments": comments,
        "active_sponsors": sponsors,
        "is_owner": channel == state.daemon.node().channel_id(),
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
    let text = body.body_md.trim().to_string();
    if text.is_empty() || text.len() > MAX_COMMENT_BYTES {
        return (StatusCode::BAD_REQUEST, "comment must be 1..4096 bytes").into_response();
    }
    match state
        .daemon
        .node()
        .post_comment_and_sync(channel, body.slug, text)
        .await
    {
        Ok((env, synced)) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "comment_id": env.payload.comment_id.to_hex(),
                "synced_to_creator": synced,
            })),
        )
            .into_response(),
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
        .post_reaction_and_sync(channel, body.slug, body.vote)
        .await
    {
        Ok((_, synced)) => (
            StatusCode::OK,
            Json(serde_json::json!({ "synced_to_creator": synced })),
        )
            .into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

/// Powers Studio Tab `4. Community & Inbox`: lists all comments across all owned creations.
async fn api_inbox(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let self_ch = state.daemon.node().channel_id();
    let handle_map = build_handle_map(&state).await;
    let creations: HashMap<String, String> = state
        .daemon
        .node()
        .store()
        .list_creations(&self_ch)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|e| (e.payload.slug, e.payload.title))
        .collect();

    let comments = state
        .daemon
        .node()
        .store()
        .list_all_comments_for_channel(&self_ch, 100)
        .unwrap_or_default();

    let mut items = Vec::with_capacity(comments.len());
    for c in comments {
        let slug = &c.payload.creation_slug;
        let mod_list = state
            .daemon
            .node()
            .store()
            .get_thread_moderation(&self_ch, slug)
            .ok()
            .flatten()
            .map(|e| e.payload);
        let cid = c.payload.comment_id;
        let author_hex = c.author.to_hex();
        let author_handle = handle_map
            .get(&c.author)
            .cloned()
            .unwrap_or_else(|| format!("{}…", &author_hex[..12]));
        items.push(serde_json::json!({
            "comment_id": cid.to_hex(),
            "creation_slug": slug,
            "creation_title": creations.get(slug).cloned().unwrap_or_else(|| slug.clone()),
            "author": author_hex,
            "author_handle": author_handle,
            "body_md": c.payload.body_md,
            "created_at": c.created_at,
            "pinned": mod_list.as_ref().and_then(|m| m.pinned_comment) == Some(cid),
            "hearted": mod_list.as_ref().is_some_and(|m| m.hearted_comments.contains(&cid)),
            "hidden": mod_list.as_ref().is_some_and(|m| m.hidden_comments.contains(&cid)),
        }));
    }

    Json(serde_json::json!({ "comments": items })).into_response()
}

#[derive(Deserialize)]
struct ModerateBody {
    creation_slug: String,
    comment_id: String,
    action: String,
}

async fn api_moderate(
    State(state): State<Arc<UiState>>,
    Json(body): Json<ModerateBody>,
) -> impl IntoResponse {
    let Ok(cid) = BlobHash::from_hex(body.comment_id.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid comment_id hex").into_response();
    };
    match state
        .daemon
        .node()
        .moderate_comment(body.creation_slug, cid, body.action.trim())
        .await
    {
        Ok(_) => StatusCode::OK.into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

/// Powers Studio Tab `3. Swarm Analytics` with real verifiable vault, peer, and engagement metrics.
async fn api_analytics(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let self_ch = state.daemon.node().channel_id();
    let summary = state
        .daemon
        .node()
        .store()
        .channel_analytics_summary(&self_ch)
        .unwrap_or_default();
    let (session_blobs_fetched, session_bytes_fetched) =
        state.daemon.node().session_transfer_stats();
    let peers = state.daemon.node().discovered_peers();
    let online_peer_count = peers.iter().filter(|p| p.online).count();

    let creations = state
        .daemon
        .node()
        .store()
        .list_creations(&self_ch)
        .await
        .unwrap_or_default();

    let mut per_video = Vec::with_capacity(creations.len());
    for env in creations {
        let slug = &env.payload.slug;
        let (likes, dislikes) = state
            .daemon
            .node()
            .store()
            .reaction_tally(&self_ch, slug)
            .unwrap_or((0, 0));
        let comments = state
            .daemon
            .node()
            .store()
            .list_comments(&self_ch, slug)
            .await
            .map(|v| v.len())
            .unwrap_or(0);
        let byte_len: u64 = env.payload.renditions.iter().map(|r| r.byte_len).sum();
        per_video.push(serde_json::json!({
            "slug": slug,
            "title": env.payload.title,
            "byte_len": byte_len,
            "likes": likes,
            "dislikes": dislikes,
            "comments": comments,
            "published_at": env.payload.published_at,
        }));
    }

    Json(serde_json::json!({
        "summary": summary,
        "online_peer_count": online_peer_count,
        "total_peers_seen": peers.len(),
        "session_blobs_fetched": session_blobs_fetched,
        "session_bytes_fetched": session_bytes_fetched,
        "per_video": per_video,
    }))
    .into_response()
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
    if !is_safe_external_url(&body.cta_url) {
        return (
            StatusCode::BAD_REQUEST,
            "sponsor CTA URL must start with https:// or http://",
        )
            .into_response();
    }
    let now = unix_now();
    let manifest = SponsorSlotManifest {
        campaign_id: format!("campaign-{now}"),
        target: SponsorTarget::AllCatalog,
        sponsor_name: body.sponsor_name.trim().chars().take(80).collect(),
        clip_blob: None,
        insert_at_chapter_index: None,
        insert_at_ms: None,
        cta_title: body.cta_title.trim().chars().take(140).collect(),
        cta_url: body.cta_url.trim().to_string(),
        promo_code: body.promo_code.map(|c| c.trim().chars().take(40).collect()),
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
