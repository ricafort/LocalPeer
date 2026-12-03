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
//! - Live cross-peer comments/replies, likes/dislikes, thread moderation, Watch History/Later,
//!   Channel Art (`avatar_blob` + `banner_blob`), `.vtt` captions, and interactive chapters.

use std::collections::{HashMap, HashSet};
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
use localpeer_ai::{
    AdvisoryLabeler, CaptionGenerator, ChapterSuggester, HeuristicAdvisoryLabeler,
    HeuristicChapterSuggester, SearchIndex, TantivySearchIndex, WhisperCliCaptionGenerator,
    extract_plain_transcript, format_chapters_text, probe_local_whisper,
};
use localpeer_bridge::{
    ImportedSubscription, ResumableUploadClient, RssPoller, SubscriptionImporter,
    SyndicationRequest, SyndicationTarget, TakeoutImporter, UnauthenticatedAtomPoller,
    UniversalSubscriptionImporter, ZipTakeoutImporter, build_nip71_video_event, sha256_hex,
};
use localpeer_media::{
    DefaultPerceptualHasher, EncodeProfile, FfmpegLiveIngest, FfmpegMediaPipeline,
    LiveIngestConfig, MediaPipeline, PerceptualHasher,
};
use localpeer_node::{
    DiscoveryNotification, NodeError, ProvenanceRecord, ProvenanceRegistry, ProvenanceVerdict,
    ReplicaStore, node::parse_peer_target,
};
use localpeer_proto::{
    BlobHash, ChannelId, ChapterSegment, CreationManifest, CreationRef, MediaKind, PaymentMethod,
    SignedEnvelope, SponsorSlotManifest, SponsorTarget, decode_recovery_key,
    derive_identity_from_passphrase, format_handle, parse_dns_txt_record,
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

/// Maximum image upload/fetch size (5 MiB) for thumbnails, avatars, and channel banners.
const MAX_IMAGE_BYTES: usize = 5 * 1024 * 1024;

/// Maximum `.vtt` caption upload/fetch size (2 MiB).
const MAX_CAPTION_BYTES: usize = 2 * 1024 * 1024;

/// Maximum text lengths enforced at the API boundary to prevent abuse or memory spikes.
/// Why 256 KiB for `MAX_DESC_BYTES`: 50× YouTube's 5,000-character description limit so
/// investigative, technical, and educational creators can embed complete Markdown citations,
/// bibliography tables, code snippets, and timestamped show notes right beneath their videos.
const MAX_TITLE_CHARS: usize = 200;
const MAX_DESC_BYTES: usize = 256 * 1024;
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

struct RunningRtmpIngest {
    ingest: FfmpegLiveIngest,
    watcher: tokio::task::JoinHandle<()>,
}

struct RunningLanCompanion {
    url: String,
    pin: String,
    handle: tokio::task::JoinHandle<()>,
}

/// Monotonic counters preventing same-second filename collisions for staged uploads and zip exports.
static UPLOAD_STAGE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
static STATIC_ZIP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

struct UiState {
    daemon: LocalDaemon,
    search: Arc<TantivySearchIndex>,
    top_encoder: Option<String>,
    imported_subs: RwLock<Vec<ImportedSubscription>>,
    verified_domains: RwLock<HashMap<ChannelId, String>>,
    rtmp_ingest: tokio::sync::Mutex<Option<RunningRtmpIngest>>,
    lan_companion: tokio::sync::Mutex<Option<RunningLanCompanion>>,
    shutdown_tx: Option<tokio::sync::watch::Sender<bool>>,
    /// Shared HTTP client with connection pooling and timeouts (reused across LAN proxy,
    /// domain verification, and update checks instead of allocating per request).
    http_client: reqwest::Client,
    /// In-memory cache of extracted `MountedKnowledgePack` instances keyed by mount directory
    /// so repeated searches never re-open/re-extract Tantivy indices on every query.
    mounted_packs: RwLock<HashMap<PathBuf, Arc<localpeer_ai::MountedKnowledgePack>>>,
    /// Exact bound loopback port (when served via `serve_local_shell*`), used to block DNS
    /// rebinding and cross-port loopback CSRF.
    bound_port: Option<u16>,
}

/// Strict same-origin CSRF guard, DNS-rebinding `Host` guard, PNA preflight handler, and
/// security headers applied to every response.
///
/// Exception: Strictly read-only `GET`/`OPTIONS` on `/api/health` and `/api/resolve-youtube`
/// allow probes from the GitHub Pages `#watch` launcher and the MV3 Companion extension
/// (`Origin` allowlisted), while ALL mutating routes and sensitive reads remain 100% locked
/// down to the exact bound loopback origin.
async fn security_middleware(
    State(bound_port): State<Option<u16>>,
    req: Request,
    next: Next,
) -> Response {
    // 1. DNS Rebinding Defense (`W3-P0-5`): reject any non-loopback or wrong-port `Host` header.
    if let Some(host) = req.headers().get(header::HOST).and_then(|v| v.to_str().ok())
        && !is_allowed_bound_host(host, bound_port)
    {
        return (StatusCode::FORBIDDEN, "non-loopback Host header rejected").into_response();
    }

    let is_mutating = !matches!(
        *req.method(),
        Method::GET | Method::HEAD | Method::OPTIONS
    );
    let path = req.uri().path();
    let is_api = path.starts_with("/api/");
    let is_public_companion_path = matches!(path, "/api/health" | "/api/resolve-youtube");
    let is_public_companion_read = *req.method() == Method::GET && is_public_companion_path;
    let is_public_companion_preflight =
        *req.method() == Method::OPTIONS && is_public_companion_path;
    let req_origin = req
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);

    // 2. Private Network Access (PNA) `OPTIONS` preflight for read-only Companion & GitHub Pages
    //    launcher probes (`Access-Control-Allow-Private-Network: true`).
    if is_public_companion_preflight {
        let Some(ref origin) = req_origin else {
            return (StatusCode::FORBIDDEN, "missing Origin on preflight").into_response();
        };
        if !is_allowed_companion_origin(origin, bound_port) {
            return (StatusCode::FORBIDDEN, "companion Origin rejected").into_response();
        }
        let mut resp = StatusCode::NO_CONTENT.into_response();
        let headers = resp.headers_mut();
        if let Ok(val) = HeaderValue::from_str(origin) {
            headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, val);
        }
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_METHODS,
            HeaderValue::from_static("GET, OPTIONS"),
        );
        headers.insert(
            header::HeaderName::from_static("access-control-allow-private-network"),
            HeaderValue::from_static("true"),
        );
        headers.insert(header::VARY, HeaderValue::from_static("Origin"));
        apply_studio_security_headers(headers);
        return resp;
    }

    if is_public_companion_read {
        if let Some(ref origin) = req_origin
            && !is_allowed_companion_origin(origin, bound_port)
        {
            return (StatusCode::FORBIDDEN, "companion Origin rejected").into_response();
        }
    } else if is_mutating || is_api {
        if let Some(sfs) = req
            .headers()
            .get("sec-fetch-site")
            .and_then(|v| v.to_str().ok())
            && sfs.eq_ignore_ascii_case("cross-site")
        {
            return (StatusCode::FORBIDDEN, "cross-site request blocked").into_response();
        }
        if let Some(ref origin) = req_origin
            && !is_allowed_bound_loopback_origin(origin, bound_port)
        {
            return (
                StatusCode::FORBIDDEN,
                "non-loopback or cross-port Origin rejected",
            )
                .into_response();
        }
    }

    let mut resp = next.run(req).await;
    let headers = resp.headers_mut();
    if is_public_companion_read
        && let Some(ref origin) = req_origin
        && is_allowed_companion_origin(origin, bound_port)
        && let Ok(val) = HeaderValue::from_str(origin)
    {
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, val);
        headers.insert(
            header::HeaderName::from_static("access-control-allow-private-network"),
            HeaderValue::from_static("true"),
        );
        headers.insert(header::VARY, HeaderValue::from_static("Origin"));
    }
    apply_studio_security_headers(headers);
    resp
}

fn apply_studio_security_headers(headers: &mut axum::http::HeaderMap) {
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
}

/// Validates an HTTP `Host` header strictly against loopback (`127.0.0.1` / `localhost` / `[::1]`)
/// and, when known, the exact bound port (prevents DNS rebinding & `localhost.evil.com` bypasses).
pub fn is_allowed_bound_host(host: &str, bound_port: Option<u16>) -> bool {
    let trimmed = host.trim().to_ascii_lowercase();
    let (name, port_opt) = if let Some(rest) = trimmed.strip_prefix("[::1]") {
        if rest.is_empty() {
            ("[::1]", None)
        } else if let Some(p) = rest.strip_prefix(':') {
            ("[::1]", Some(p))
        } else {
            return false;
        }
    } else if let Some((h, p)) = trimmed.split_once(':') {
        (h, Some(p))
    } else {
        (trimmed.as_str(), None)
    };
    if !matches!(name, "127.0.0.1" | "localhost" | "[::1]") {
        return false;
    }
    match (bound_port, port_opt) {
        (Some(expected), Some(p)) => p.parse::<u16>().ok() == Some(expected),
        (Some(80), None) => true,
        (Some(_), None) => false,
        (None, Some(p)) => !p.is_empty() && p.parse::<u16>().is_ok(),
        (None, None) => true,
    }
}

/// Allowlist strictly for read-only Companion / GitHub Pages `#watch` launcher probes.
fn is_allowed_companion_origin(origin: &str, bound_port: Option<u16>) -> bool {
    let trimmed = origin.trim();
    is_allowed_bound_loopback_origin(trimmed, bound_port)
        || trimmed == "https://ricafort.github.io"
        || trimmed == "https://www.youtube.com"
        || trimmed == "https://youtube.com"
        || trimmed.starts_with("chrome-extension://")
        || trimmed.starts_with("moz-extension://")
}

/// Returns `true` strictly for loopback `http://127.0.0.1[:port]` or `http://localhost[:port]` origins.
pub fn is_allowed_loopback_origin(origin: &str) -> bool {
    let trimmed = origin.trim();
    if trimmed == "http://127.0.0.1" || trimmed == "http://localhost" {
        return true;
    }
    for prefix in ["http://127.0.0.1:", "http://localhost:"] {
        if let Some(port_str) = trimmed.strip_prefix(prefix) {
            return !port_str.is_empty() && port_str.parse::<u16>().is_ok();
        }
    }
    false
}

/// Strict same-port loopback origin check preventing another local dev server on `127.0.0.1:<other>`
/// from invoking mutating Studio APIs (e.g., `/api/recovery/export` or `/api/publish`).
pub fn is_allowed_bound_loopback_origin(origin: &str, bound_port: Option<u16>) -> bool {
    let trimmed = origin.trim();
    match bound_port {
        Some(port) => {
            trimmed == format!("http://127.0.0.1:{port}")
                || trimmed == format!("http://localhost:{port}")
        }
        None => is_allowed_loopback_origin(trimmed),
    }
}

/// Allowlist external CTA/tip links strictly to valid `https://` or `http://` URLs with no
/// quotes, angle brackets, backslashes, whitespace, or control chars (blocks attribute & JS XSS).
pub fn is_safe_external_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty()
        || trimmed
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '\\' | '`'))
    {
        return false;
    }
    let Ok(parsed) = reqwest::Url::parse(trimmed) else {
        return false;
    };
    matches!(parsed.scheme(), "https" | "http") && parsed.host_str().is_some()
}

/// Parses a native OS `localpeer://` deep-link URI into `("watch" | "channel", sanitized_target)`.
///
/// Security invariant:
/// Strictly validates 64-char hex BLAKE3/ChannelId components so hostile OS URI invocations
/// can never inject arbitrary query parameters or XSS payloads into the opened loopback URL.
pub fn parse_localpeer_uri(raw: &str) -> Option<(&'static str, String)> {
    let trimmed = raw.trim();
    let rest = trimmed
        .strip_prefix("localpeer://")
        .or_else(|| trimmed.strip_prefix("LOCALPEER://"))?;
    let rest = rest.trim_end_matches('/');

    if let Some(target) = rest.strip_prefix("watch/") {
        let target = target.trim();
        if let Some((creator, blob)) = target.split_once('/') {
            if is_hex64(creator) && is_hex64(blob) {
                return Some((
                    "watch",
                    format!(
                        "{}/{}",
                        creator.to_ascii_lowercase(),
                        blob.to_ascii_lowercase()
                    ),
                ));
            }
            return None;
        }
        if is_hex64(target) {
            return Some(("watch", target.to_ascii_lowercase()));
        }
        return None;
    }

    if let Some(ch) = rest.strip_prefix("channel/") {
        let ch = ch.trim();
        if is_hex64(ch) {
            return Some(("channel", ch.to_ascii_lowercase()));
        }
    }

    None
}

fn is_hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Build the clean-room Studio, Discover & Viewer loopback HTTP router bound to `daemon`.
pub async fn build_studio_router(daemon: LocalDaemon) -> Router {
    build_studio_router_with_shutdown(daemon, None).await
}

/// Build the Studio & Viewer loopback HTTP router with an optional graceful-shutdown trigger
/// (used by the desktop launcher so the Web UI "Quit LocalPeer" button coordinates with the tray).
pub async fn build_studio_router_with_shutdown(
    daemon: LocalDaemon,
    shutdown_tx: Option<tokio::sync::watch::Sender<bool>>,
) -> Router {
    let (router, _state, _disc_bg) =
        build_studio_router_internal(daemon, shutdown_tx, None).await;
    router
}

/// Persisted external/imported subscriptions filename inside `<data_dir>`.
const IMPORTED_SUBS_FILENAME: &str = "imported_subscriptions.json";

fn load_imported_subscriptions(data_dir: &StdPath) -> Vec<ImportedSubscription> {
    let path = data_dir.join(IMPORTED_SUBS_FILENAME);
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Vec<ImportedSubscription>>(&raw).ok())
        .unwrap_or_default()
}

fn save_imported_subscriptions(
    data_dir: &StdPath,
    subs: &[ImportedSubscription],
) -> Result<(), String> {
    let path = data_dir.join(IMPORTED_SUBS_FILENAME);
    let json = serde_json::to_string_pretty(subs)
        .map_err(|e| format!("serialize {IMPORTED_SUBS_FILENAME}: {e}"))?;
    localpeer_node::atomic_write_file(&path, json.as_bytes(), false)
        .map_err(|e| format!("write {IMPORTED_SUBS_FILENAME}: {e}"))
}

async fn build_studio_router_internal(
    daemon: LocalDaemon,
    shutdown_tx: Option<tokio::sync::watch::Sender<bool>>,
    bound_port: Option<u16>,
) -> (Router, Arc<UiState>, tokio::task::JoinHandle<()>) {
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

    let mut disc_rx = daemon.node().subscribe_discovery_events();
    let search_bg = search.clone();
    let disc_bg = tokio::spawn(async move {
        loop {
            match disc_rx.recv().await {
                Ok(DiscoveryNotification::CreationDiscovered(env)) => {
                    let _ = search_bg
                        .index_creation(env.author, &env.payload, None)
                        .await;
                }
                Ok(DiscoveryNotification::PeerUpdated(_))
                | Ok(DiscoveryNotification::LiveSegmentReceived(_)) => {}
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    let persisted_verified = load_verified_domains(daemon.node().data_dir());
    let persisted_subs = load_imported_subscriptions(daemon.node().data_dir());
    let http_client = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(5))
        .timeout(std::time::Duration::from_secs(15))
        .user_agent(concat!("LocalPeer/", env!("CARGO_PKG_VERSION")))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new());

    let state = Arc::new(UiState {
        daemon,
        search,
        top_encoder,
        imported_subs: RwLock::new(persisted_subs),
        verified_domains: RwLock::new(persisted_verified),
        rtmp_ingest: tokio::sync::Mutex::new(None),
        lan_companion: tokio::sync::Mutex::new(None),
        shutdown_tx,
        http_client,
        mounted_packs: RwLock::new(HashMap::new()),
        bound_port,
    });

    let upload_routes = Router::new()
        .route("/api/upload-file", post(api_upload_file))
        .route("/api/upload-thumbnail", post(api_upload_thumbnail))
        .route("/api/upload-caption", post(api_upload_caption))
        .layer(DefaultBodyLimit::disable());

    // Cap live segment ingest at 16 MiB at the extractor layer (`W3-P0-7`) so an oversized
    // chunk cannot exhaust RAM before `api_live_ingest_segment` runs.
    let live_ingest_routes = Router::new()
        .route("/api/live/ingest-segment", post(api_live_ingest_segment))
        .layer(DefaultBodyLimit::max(16 * 1024 * 1024));

    let router = Router::new()
        .route("/", get(|| async { Html(STUDIO_INDEX_HTML) }))
        .route("/api/health", get(api_health))
        .route("/api/resolve-watch", get(api_resolve_watch))
        .route("/api/resolve-youtube", get(api_resolve_youtube))
        .route("/api/live/streams", get(api_live_streams))
        .route("/api/live/start", post(api_live_start))
        .route("/api/live/end", post(api_live_end))
        .route("/api/live/segments/{creator}/{slug}", get(api_live_segments))
        .route("/api/live/segment/{creator}/{blob}", get(api_live_segment_bytes))
        .route("/api/live/boost", post(api_live_boost))
        .route(
            "/api/live/webhooks/config",
            get(api_live_webhooks_get).post(api_live_webhooks_save),
        )
        .route("/api/webhooks/kofi", post(api_webhook_kofi))
        .route("/api/webhooks/stripe", post(api_webhook_stripe))
        .route("/api/ai/status", get(api_ai_status))
        .route("/api/ai/suggest-chapters", post(api_ai_suggest_chapters))
        .route("/api/ai/auto-caption", post(api_ai_auto_caption))
        .route("/api/playlists", get(api_list_playlists))
        .route("/api/playlists/create", post(api_create_playlist))
        .route("/api/playlists/add", post(api_add_playlist_item))
        .route("/api/playlists/remove", post(api_remove_playlist_item))
        .route("/api/playlists/delete", post(api_delete_playlist))
        .route("/api/memberships", get(api_memberships))
        .route("/api/memberships/issue", post(api_issue_membership_pass))
        .route("/api/memberships/import", post(api_import_membership_pass))
        .route(
            "/api/member-stream/{creator}/{blob}/{tier_id}",
            get(api_member_stream),
        )
        .route("/api/subscriptions/poll-rss", post(api_poll_subscriptions_rss))
        .route("/api/autostart", get(api_get_autostart).post(api_set_autostart))
        .route("/api/shutdown", post(api_shutdown))
        .route("/api/vault", get(api_vault_info))
        .route("/api/vault/settings", post(api_vault_settings))
        .route("/api/vault/clear-cache", post(api_vault_clear_cache))
        .route("/api/check-update", get(api_check_update))
        .route("/api/update/verify", post(api_verify_update))
        .route("/api/lan-pair", get(api_lan_pair_status).post(api_lan_pair_toggle))
        .route("/api/seedbox", get(api_seedbox_status))
        .route("/api/seedbox/pair", post(api_seedbox_pair))
        .route("/api/export/nip71/{slug}", get(api_export_nip71))
        .route("/api/export/static-site", post(api_export_static_site))
        .route(
            "/api/export/static-site.zip",
            get(api_export_static_site_zip).post(api_export_static_site_zip_post),
        )
        .route("/api/posts/publish", post(api_publish_post))
        .route("/api/article/{creator}/{blob}", get(api_article_body))
        .route("/api/download/{creator}/{blob}/{filename}", get(api_download_asset))
        .route("/api/creations/add-rendition", post(api_add_rendition))
        .route("/api/disputes", get(api_list_disputes))
        .route("/api/disputes/submit", post(api_submit_dispute))
        .route("/api/disputes/resolve", post(api_resolve_dispute))
        .route("/api/domain-verify/kit", get(api_domain_verify_kit))
        .route("/api/domain-verify/check", post(api_domain_verify_check))
        .route("/api/sync/config", get(api_sync_get_config).post(api_sync_save_config))
        .route("/api/sync/push-video", post(api_sync_push_video))
        .route("/api/sync/link-video", post(api_sync_link_video))
        .route("/api/sync/run", post(api_sync_run))
        .route("/api/sync/scan-outbox", post(api_sync_scan_outbox))
        .route("/api/status", get(api_status))
        .route("/api/profile", post(api_update_profile))
        .route("/api/channel/{creator}", get(api_channel))
        .route("/api/discover", get(api_discover))
        .route("/api/discover-peer", post(api_discover_peer))
        .route("/api/discovery-settings", post(api_discovery_settings))
        .route("/api/library", get(api_library))
        .route("/api/history", post(api_record_history))
        .route("/api/watch-later", post(api_toggle_watch_later))
        .route("/api/thumb/{creator}/{blob}", get(api_thumbnail))
        .route("/api/vtt/{creator}/{blob}", get(api_caption_vtt))
        .route("/api/watch", post(api_watch))
        .route("/api/publish", post(api_publish))
        .route("/api/import-takeout-zip", post(api_import_takeout_zip))
        .route("/api/import-folder", post(api_import_folder))
        .route("/api/recovery/export", post(api_recovery_export))
        .route("/api/recovery/restore", post(api_recovery_restore))
        .route("/api/creations/update", post(api_update_creation))
        .route("/api/creations/replace-media", post(api_replace_creation_media))
        .route("/api/creations/delete", post(api_delete_creation))
        .route("/api/subscribe", post(api_subscribe))
        .route("/api/unsubscribe", post(api_unsubscribe))
        .route("/api/subscribers", get(api_subscribers))
        .route("/api/import-subscriptions", post(api_import_subscriptions))
        .route("/api/social/{creator}/{slug}", get(api_social))
        .route("/api/comment", post(api_comment))
        .route("/api/react", post(api_react))
        .route("/api/view-receipt", post(api_emit_view_receipt))
        .route("/api/inbox", get(api_inbox))
        .route("/api/moderate", post(api_moderate))
        .route("/api/analytics", get(api_analytics))
        .route("/api/sponsor", post(api_sponsor))
        .route("/api/sponsor/end", post(api_sponsor_end))
        .route("/api/earn/media-kit", get(api_earn_media_kit))
        .route(
            "/api/network/settings",
            get(api_get_network_settings).post(api_save_network_settings),
        )
        .route(
            "/api/mirror/config",
            get(api_get_mirror_config).post(api_save_mirror_config),
        )
        .route("/api/mirror/sync-all", post(api_mirror_sync_all))
        .route(
            "/api/social-announce/config",
            get(api_get_social_announce_config).post(api_save_social_announce_config),
        )
        .route("/api/social-announce/post", post(api_post_social_announce))
        .route("/api/network/topics/join", post(api_join_topic_mesh))
        .route("/api/safety/policy", get(api_get_safety_policy).post(api_save_safety_policy))
        .route("/api/safety/family-mode", post(api_set_family_mode))
        .route("/api/safety/mute-channel", post(api_mute_channel))
        .route("/api/safety/refuse-blob", post(api_refuse_blob))
        .route("/api/safety/labelers/import", post(api_import_safety_labeler))
        .route("/api/safety/labelers/remove", post(api_remove_safety_labeler))
        .route("/api/safety/labelers/sign", post(api_sign_safety_labeler))
        .route("/api/device-sync/export", post(api_device_sync_export))
        .route("/api/device-sync/import", post(api_device_sync_import))
        .route("/api/device-sync/pair/create", post(api_device_sync_pair_create))
        .route("/api/device-sync/pair/redeem", post(api_device_sync_pair_redeem))
        .route("/api/device-sync/devices", get(api_device_sync_list_devices))
        .route("/api/device-sync/devices/authorize", post(api_device_sync_authorize_device))
        .route("/api/device-sync/devices/revoke", post(api_device_sync_revoke_device))
        .route("/api/wot/search", get(api_wot_search))
        .route("/api/wot/links", get(api_wot_list_links))
        .route("/api/wot/links/endorse", post(api_wot_endorse_link))
        .route("/api/wot/links/retract", post(api_wot_retract_link))
        .route("/api/wot/links/import", post(api_wot_import_links))
        .route("/api/wot/packs", get(api_wot_list_packs))
        .route("/api/wot/packs/build", post(api_wot_build_pack))
        .route("/api/wot/packs/install", post(api_wot_install_pack))
        .merge(upload_routes)
        .merge(live_ingest_routes)
        .layer(middleware::from_fn_with_state(
            bound_port,
            security_middleware,
        ))
        .with_state(state.clone());

    (router, state, disc_bg)
}

/// Bind and serve the LocalPeer Studio & Viewer shell strictly on `127.0.0.1:<port>`.
pub async fn serve_local_shell(
    daemon: LocalDaemon,
    port: u16,
) -> Result<(SocketAddr, tokio::task::JoinHandle<()>), NodeError> {
    serve_local_shell_with_shutdown(daemon, port, None).await
}

/// Bind and serve the LocalPeer Studio & Viewer shell with an optional graceful-shutdown channel.
///
/// Why graceful shutdown (`W3-P0-6`):
/// When `shutdown_tx` signals `true`, Axum stops accepting new connections, awaits inflight
/// requests, stops any running FFmpeg RTMP ingest and LAN Companion server, aborts the
/// discovery indexing loop, and calls `LocalDaemon::shutdown` so `iroh`, `iroh-blobs`, and
/// SQLite WAL flush cleanly instead of terminating abruptly.
pub async fn serve_local_shell_with_shutdown(
    daemon: LocalDaemon,
    port: u16,
    shutdown_tx: Option<tokio::sync::watch::Sender<bool>>,
) -> Result<(SocketAddr, tokio::task::JoinHandle<()>), NodeError> {
    let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], port)))
        .await
        .map_err(|e| NodeError::Transport(format!("bind studio ui: {e}")))?;
    let addr = listener
        .local_addr()
        .map_err(|e| NodeError::Transport(format!("studio ui local_addr: {e}")))?;
    let shutdown_rx = shutdown_tx.as_ref().map(|tx| tx.subscribe());
    let (app, state, disc_bg) =
        build_studio_router_internal(daemon, shutdown_tx, Some(addr.port())).await;

    let handle = tokio::spawn(async move {
        let server = axum::serve(listener, app).with_graceful_shutdown(async move {
            match shutdown_rx {
                Some(mut rx) => {
                    while !*rx.borrow() {
                        if rx.changed().await.is_err() {
                            break;
                        }
                    }
                }
                None => std::future::pending::<()>().await,
            }
        });
        let _ = server.await;

        // Clean teardown after HTTP server stops accepting connections:
        disc_bg.abort();
        stop_running_rtmp(&state).await;
        if let Some(running) = state.lan_companion.lock().await.take() {
            running.handle.abort();
        }
        if let Ok(owned_state) = Arc::try_unwrap(state) {
            let _ = owned_state.daemon.shutdown().await;
        }
    });
    Ok((addr, handle))
}

#[derive(Clone, Serialize)]
struct ChapterDto {
    start_ms: u64,
    end_ms: u64,
    title: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct RemixCreditDto {
    creator: String,
    slug: String,
    relationship: String,
}

#[derive(Clone, Serialize)]
struct RenditionDto {
    label: String,
    mime_type: String,
    blob: String,
    byte_len: u64,
    width: Option<u32>,
    height: Option<u32>,
    stream_url: String,
}

#[derive(Clone, Serialize)]
struct CreationDto {
    creator: String,
    creator_handle: String,
    creator_avatar_url: Option<String>,
    origin: String,
    kind: String,
    slug: String,
    title: String,
    description_md: String,
    tags: Vec<String>,
    blob: String,
    byte_len: u64,
    duration_ms: Option<u64>,
    thumbnail_url: Option<String>,
    caption_url: Option<String>,
    chapters: Vec<ChapterDto>,
    stream_url: String,
    renditions: Vec<RenditionDto>,
    share_url: String,
    published_at: u64,
    in_watch_later: bool,
    youtube_mirror_video_id: Option<String>,
    member_tier_key_id: Option<String>,
    has_member_access: bool,
    provenance_phash: Option<String>,
    provenance_status: String,
    provenance_original_creator: Option<String>,
    provenance_original_slug: Option<String>,
    remixed_from: Vec<RemixCreditDto>,
    safety_blurred: bool,
    safety_labels: Vec<String>,
    safety_reasons: Vec<String>,
    wot_score: i64,
}

#[derive(Serialize)]
struct SponsorDto {
    campaign_id: String,
    sponsor_name: String,
    cta_title: String,
    cta_url: String,
    promo_code: Option<String>,
    target_mode: String,
    target_slugs: Vec<String>,
    active_from: u64,
    expires_at: u64,
    status: String,
}

/// Convert a signed `SponsorSlotManifest` into a UI-friendly DTO with live status (`active`,
/// `scheduled`, or `ended`) so Studio can manage multiple concurrent sponsor campaigns cleanly.
fn sponsor_to_dto(env: &SignedEnvelope<SponsorSlotManifest>, now: u64) -> SponsorDto {
    let p = &env.payload;
    let (target_mode, target_slugs) = match &p.target {
        SponsorTarget::AllCatalog => ("all".to_string(), Vec::new()),
        SponsorTarget::Slugs(slugs) => ("slugs".to_string(), slugs.clone()),
    };
    let status = if now >= p.expires_at {
        "ended"
    } else if now < p.active_from {
        "scheduled"
    } else {
        "active"
    };
    SponsorDto {
        campaign_id: p.campaign_id.clone(),
        sponsor_name: p.sponsor_name.clone(),
        cta_title: p.cta_title.clone(),
        cta_url: p.cta_url.clone(),
        promo_code: p.promo_code.clone(),
        target_mode,
        target_slugs,
        active_from: p.active_from,
        expires_at: p.expires_at,
        status: status.to_string(),
    }
}

/// Append privacy-preserving UTM query parameters to a sponsor CTA URL if they are not already
/// present so brands can verify clicks and conversions directly on their own analytics server
/// without LocalPeer embedding any viewer-tracking pixels.
fn append_utm_params(raw_url: &str, campaign_slug: &str) -> String {
    let trimmed = raw_url.trim();
    if trimmed.contains("utm_source=") {
        return trimmed.to_string();
    }
    let clean_campaign: String = campaign_slug
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .take(48)
        .collect();
    let sep = if trimmed.contains('?') { '&' } else { '?' };
    format!(
        "{trimmed}{sep}utm_source=localpeer&utm_medium=creator&utm_campaign={}",
        if clean_campaign.is_empty() {
            "sponsor"
        } else {
            clean_campaign.as_str()
        }
    )
}

/// JSON-friendly representation of a discovered P2P peer (always exposes hex `channel_id`
/// instead of raw `[u8; 32]` byte arrays so UI peer chips render cleanly and click through).
#[derive(Serialize)]
struct PeerDto {
    channel_id: String,
    handle: Option<String>,
    display_name: Option<String>,
    avatar_url: Option<String>,
    source: String,
    online: bool,
    last_seen_unix: u64,
}

fn peer_to_dto(p: &localpeer_node::DiscoveredPeer) -> PeerDto {
    let ch_hex = p.channel_id.to_hex();
    let avatar_url = p
        .avatar_blob
        .map(|b| format!("/api/thumb/{}/{}", ch_hex, b.to_hex()));
    PeerDto {
        channel_id: ch_hex,
        handle: p.handle.clone(),
        display_name: p.display_name.clone(),
        avatar_url,
        source: p.source.clone(),
        online: p.online,
        last_seen_unix: p.last_seen_unix,
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct PaymentLinkDto {
    kind: String,
    label: String,
    value: String,
}

fn payment_to_dto(p: &PaymentMethod) -> PaymentLinkDto {
    match p {
        PaymentMethod::FiatLink { label, url } => PaymentLinkDto {
            kind: "fiat".to_string(),
            label: label.clone(),
            value: url.clone(),
        },
        PaymentMethod::Bolt12Offer { offer } => PaymentLinkDto {
            kind: "bolt12".to_string(),
            label: "Bitcoin Lightning (BOLT 12)".to_string(),
            value: offer.clone(),
        },
        PaymentMethod::Monero { address } => PaymentLinkDto {
            kind: "monero".to_string(),
            label: "Monero (XMR)".to_string(),
            value: address.clone(),
        },
    }
}

fn kind_to_str(kind: &MediaKind) -> &'static str {
    match kind {
        MediaKind::Video => "video",
        MediaKind::ShortClip => "short",
        MediaKind::LiveStream => "live",
        MediaKind::Audio => "audio",
        MediaKind::Article => "article",
        MediaKind::AssetBundle => "bundle",
    }
}

fn parse_media_kind(raw: &str) -> MediaKind {
    match raw.trim().to_ascii_lowercase().as_str() {
        "short" | "shortclip" => MediaKind::ShortClip,
        "audio" | "podcast" => MediaKind::Audio,
        "article" => MediaKind::Article,
        "bundle" => MediaKind::AssetBundle,
        _ => MediaKind::Video,
    }
}

struct PeerVisualMeta {
    handle: String,
    avatar_url: Option<String>,
    first_mirror: Option<String>,
}

fn percent_encode_query_val(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 12);
    for b in raw.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

async fn build_visual_meta_map(state: &UiState) -> HashMap<ChannelId, PeerVisualMeta> {
    let mut map = HashMap::new();
    let self_ch = state.daemon.node().channel_id();
    let (local_handle, _, _, local_avatar, _, _) = current_local_profile(state).await;
    let local_mirror = state
        .daemon
        .node()
        .store()
        .get_channel_profile(&self_ch)
        .await
        .ok()
        .flatten()
        .and_then(|p| p.payload.blossom_mirrors.into_iter().next())
        .map(|s| s.trim().trim_end_matches('/').to_string())
        .filter(|m| m.starts_with("https://"));
    map.insert(
        self_ch,
        PeerVisualMeta {
            handle: local_handle,
            avatar_url: local_avatar,
            first_mirror: local_mirror,
        },
    );
    for peer in state.daemon.node().discovered_peers() {
        let hex = peer.channel_id.to_hex();
        let handle = peer
            .handle
            .unwrap_or_else(|| format!("{}…", &hex[..12]));
        let avatar_url = peer
            .avatar_blob
            .map(|b| format!("/api/thumb/{}/{}", hex, b.to_hex()));
        let first_mirror = state
            .daemon
            .node()
            .store()
            .get_channel_profile(&peer.channel_id)
            .await
            .ok()
            .flatten()
            .and_then(|p| p.payload.blossom_mirrors.into_iter().next())
            .map(|s| s.trim().trim_end_matches('/').to_string())
            .filter(|m| m.starts_with("https://"));
        map.insert(
            peer.channel_id,
            PeerVisualMeta {
                handle,
                avatar_url,
                first_mirror,
            },
        );
    }
    map
}

fn watch_later_key_set(state: &UiState) -> HashSet<(String, String)> {
    state
        .daemon
        .node()
        .store()
        .list_watch_later()
        .unwrap_or_default()
        .into_iter()
        .map(|(ch, slug, _)| (ch.to_hex(), slug))
        .collect()
}

fn manifest_to_dto(
    state: &UiState,
    env: SignedEnvelope<CreationManifest>,
    origin: &str,
    meta_map: &HashMap<ChannelId, PeerVisualMeta>,
    wl_set: &HashSet<(String, String)>,
) -> Option<CreationDto> {
    let first = env.payload.renditions.first()?;
    let blob_hex = first.blob.to_hex();
    let creator_hex = env.author.to_hex();
    let (creator_handle, creator_avatar_url) = match meta_map.get(&env.author) {
        Some(m) => (m.handle.clone(), m.avatar_url.clone()),
        None => (format!("{}…", &creator_hex[..12]), None),
    };
    let thumbnail_url = env
        .payload
        .thumbnail_blob
        .map(|tb| format!("/api/thumb/{}/{}", creator_hex, tb.to_hex()));
    let caption_url = env
        .payload
        .captions
        .first()
        .map(|c| format!("/api/vtt/{}/{}", creator_hex, c.vtt_blob.to_hex()));
    let chapters = env
        .payload
        .chapters
        .into_iter()
        .map(|c| ChapterDto {
            start_ms: c.start_ms,
            end_ms: c.end_ms,
            title: c.title,
        })
        .collect();
    let in_watch_later = wl_set.contains(&(creator_hex.clone(), env.payload.slug.clone()));

    let has_member_access = match env.payload.member_tier_key_id.as_deref() {
        Some(tier) => state.daemon.node().has_member_access(&env.author, tier),
        None => true,
    };
    let stream_url = match env.payload.member_tier_key_id.as_deref() {
        Some(tier) => format!("/api/member-stream/{creator_hex}/{blob_hex}/{tier}"),
        None => state.daemon.node().http_blob_url(&first.blob),
    };
    let renditions: Vec<RenditionDto> = env
        .payload
        .renditions
        .iter()
        .map(|r| {
            let r_blob = r.blob.to_hex();
            let r_stream = match env.payload.member_tier_key_id.as_deref() {
                Some(tier) => format!("/api/member-stream/{creator_hex}/{r_blob}/{tier}"),
                None => state.daemon.node().http_blob_url(&r.blob),
            };
            RenditionDto {
                label: r.label.clone(),
                mime_type: r.mime_type.clone(),
                blob: r_blob,
                byte_len: r.byte_len,
                width: r.width,
                height: r.height,
                stream_url: r_stream,
            }
        })
        .collect();

    let provenance_phash = env.payload.provenance_phash.map(|p| {
        let mut s = String::with_capacity(32);
        for b in p.as_bytes() {
            use std::fmt::Write;
            let _ = write!(&mut s, "{b:02x}");
        }
        s
    });
    let remixed_from = env
        .payload
        .remixed_from
        .into_iter()
        .map(|r| RemixCreditDto {
            creator: r.creator.to_hex(),
            slug: r.slug,
            relationship: "remix".to_string(),
        })
        .collect();

    // When the creator has configured a public passive HTTPS R2 / Blossom mirror on their
    // signed ChannelProfile, attach `?m=<mirror>` inside the private `#watch/...` fragment
    // so viewers on iPhone/Chrome can play immediately with zero app install!
    let share_url = match meta_map
        .get(&env.author)
        .and_then(|m| m.first_mirror.as_deref())
    {
        Some(mirror) => format!(
            "{SHARE_LINK_BASE}{creator_hex}/{blob_hex}?m={}",
            percent_encode_query_val(mirror)
        ),
        None => format!("{SHARE_LINK_BASE}{creator_hex}/{blob_hex}"),
    };

    Some(CreationDto {
        share_url,
        creator: creator_hex,
        creator_handle,
        creator_avatar_url,
        origin: origin.to_string(),
        kind: kind_to_str(&env.payload.kind).to_string(),
        slug: env.payload.slug,
        title: env.payload.title,
        description_md: env.payload.description_md,
        tags: env.payload.tags,
        byte_len: first.byte_len,
        duration_ms: env.payload.duration_ms,
        thumbnail_url,
        caption_url,
        chapters,
        stream_url,
        renditions,
        blob: blob_hex,
        published_at: env.payload.published_at,
        in_watch_later,
        youtube_mirror_video_id: env.payload.youtube_mirror_video_id,
        member_tier_key_id: env.payload.member_tier_key_id,
        has_member_access,
        provenance_phash,
        provenance_status: "original".to_string(),
        provenance_original_creator: None,
        provenance_original_slug: None,
        remixed_from,
        safety_blurred: false,
        safety_labels: Vec::new(),
        safety_reasons: Vec::new(),
        wot_score: 0,
    })
}

async fn current_local_profile(
    state: &UiState,
) -> (
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    Vec<PaymentLinkDto>,
) {
    let ch = state.daemon.node().channel_id();
    let ch_hex = ch.to_hex();
    if let Ok(Some(prof)) = state.daemon.node().store().get_channel_profile(&ch).await {
        let handle = format_handle(&prof.payload.slug, &ch).unwrap_or_else(|_| "@creator".into());
        let avatar_url = prof
            .payload
            .avatar_blob
            .map(|b| format!("/api/thumb/{}/{}", ch_hex, b.to_hex()));
        let banner_url = prof
            .payload
            .banner_blob
            .map(|b| format!("/api/thumb/{}/{}", ch_hex, b.to_hex()));
        let payments = prof
            .payload
            .payment_links
            .iter()
            .map(payment_to_dto)
            .collect();
        return (
            handle,
            prof.payload.display_name,
            prof.payload.bio,
            avatar_url,
            banner_url,
            payments,
        );
    }
    let fallback = state
        .daemon
        .status()
        .await
        .map(|s| s.handle)
        .unwrap_or_else(|_| "@creator".into());
    (
        fallback,
        "LocalPeer Creator".to_string(),
        String::new(),
        None,
        None,
        vec![],
    )
}

async fn collect_channel_creations(
    state: &UiState,
    channel: &ChannelId,
    origin: &str,
    meta_map: &HashMap<ChannelId, PeerVisualMeta>,
    wl_set: &HashSet<(String, String)>,
) -> Vec<CreationDto> {
    state
        .daemon
        .node()
        .store()
        .list_creations(channel)
        .await
        .unwrap_or_default()
        .into_iter()
        .filter_map(|env| manifest_to_dto(state, env, origin, meta_map, wl_set))
        .collect()
}

/// Collect a unified map of ALL creations known to this node (local + subscriptions + network).
async fn collect_all_known_creations(state: &UiState) -> HashMap<(String, String), CreationDto> {
    let meta_map = build_visual_meta_map(state).await;
    let wl_set = watch_later_key_set(state);
    let self_ch = state.daemon.node().channel_id();
    let subs = state
        .daemon
        .node()
        .store()
        .list_subscriptions()
        .await
        .unwrap_or_default();

    let mut out: HashMap<(String, String), CreationDto> = HashMap::new();

    for env in state.daemon.node().discovered_creations() {
        let origin = if subs.contains(&env.author) {
            "subscription"
        } else {
            "network"
        };
        if let Some(dto) = manifest_to_dto(state, env, origin, &meta_map, &wl_set) {
            out.insert((dto.creator.clone(), dto.slug.clone()), dto);
        }
    }
    for sub in &subs {
        if *sub == self_ch {
            continue;
        }
        for dto in collect_channel_creations(state, sub, "subscription", &meta_map, &wl_set).await {
            out.insert((dto.creator.clone(), dto.slug.clone()), dto);
        }
    }
    for dto in collect_channel_creations(state, &self_ch, "local", &meta_map, &wl_set).await {
        out.insert((dto.creator.clone(), dto.slug.clone()), dto);
    }

    // Evaluate first-seen perceptual provenance (`pHash`) across all known creations so later
    // freebooter re-uploads point viewers back to the original creator without central bans.
    let mut registry = ProvenanceRegistry::new();
    for dto in out.values() {
        if let Some(ref phex) = dto.provenance_phash
            && let Some(phash) = parse_phash_hex(phex)
            && let Ok(ch) = ChannelId::from_hex(&dto.creator)
        {
            registry.register(ProvenanceRecord {
                creator: ch,
                slug: dto.slug.clone(),
                first_seen_at: dto.published_at,
                phash,
            });
        }
    }
    for dto in out.values_mut() {
        if let Some(ref phex) = dto.provenance_phash
            && let Some(phash) = parse_phash_hex(phex)
            && let Ok(ch) = ChannelId::from_hex(&dto.creator)
            && let ProvenanceVerdict::LikelyFreebooterRip {
                original_creator,
                original_slug,
                ..
            } = registry.evaluate(&ch, &phash, dto.published_at)
        {
            dto.provenance_status = "likely_rip".to_string();
            dto.provenance_original_creator = Some(original_creator.to_hex());
            dto.provenance_original_slug = Some(original_slug);
        }
    }
    out
}

fn parse_phash_hex(hex: &str) -> Option<localpeer_proto::PerceptualHash> {
    let clean = hex.trim();
    if clean.len() != 32 {
        return None;
    }
    let mut arr = [0u8; 16];
    for (i, chunk) in clean.as_bytes().as_chunks::<2>().0.iter().enumerate() {
        let s = std::str::from_utf8(chunk).ok()?;
        arr[i] = u8::from_str_radix(s, 16).ok()?;
    }
    Some(localpeer_proto::PerceptualHash::from_bytes(arr))
}

async fn cleanup_staged_upload(state: &UiState, candidate: &StdPath) {
    // Use `tokio::fs::canonicalize` on BOTH `uploads_root` and `candidate` so `..` segments
    // and symlinks on Unix can NEVER escape `<data_dir>/uploads` (`W3-P0-4`).
    let Ok(uploads_root) = tokio::fs::canonicalize(state.daemon.node().data_dir().join("uploads")).await else {
        return;
    };
    let Ok(canon_candidate) = tokio::fs::canonicalize(candidate).await else {
        return;
    };
    if canon_candidate.starts_with(&uploads_root) && canon_candidate != uploads_root {
        let _ = tokio::fs::remove_file(canon_candidate).await;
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
    let (handle, display_name, bio, avatar_url, banner_url, payment_links) =
        current_local_profile(&state).await;
    let meta_map = build_visual_meta_map(&state).await;
    let wl_set = watch_later_key_set(&state);
    let creations =
        collect_channel_creations(&state, &status.channel_id, "local", &meta_map, &wl_set).await;
    let p2p_sub_ids: Vec<ChannelId> = state
        .daemon
        .node()
        .store()
        .list_subscriptions()
        .await
        .unwrap_or_default();
    let p2p_subscriptions: Vec<String> = p2p_sub_ids.iter().map(ChannelId::to_hex).collect();
    let imported_subscriptions = state.imported_subs.read().await.clone();

    let now = unix_now();
    let all_sponsors: Vec<SponsorDto> = state
        .daemon
        .node()
        .store()
        .list_all_sponsor_slots(&status.channel_id)
        .await
        .unwrap_or_default()
        .iter()
        .map(|s| sponsor_to_dto(s, now))
        .collect();
    let sponsors: Vec<SponsorDto> = state
        .daemon
        .node()
        .store()
        .active_sponsor_slots(&status.channel_id, "*", now)
        .await
        .unwrap_or_default()
        .iter()
        .map(|s| sponsor_to_dto(s, now))
        .collect();

    let peer_ticket = serde_json::to_string(&state.daemon.node().endpoint_addr()).unwrap_or_default();
    let raw_peers = state.daemon.node().discovered_peers();
    let online_peer_count = raw_peers.iter().filter(|p| p.online).count();
    let discovered_peers: Vec<PeerDto> = raw_peers.iter().map(peer_to_dto).collect();
    let verified_map = state.verified_domains.read().await.clone();
    let total_subscribers = state
        .daemon
        .node()
        .store()
        .count_subscribers(&status.channel_id)
        .unwrap_or(0);

    // Enrich every native P2P subscription with profile, online status, verified domain,
    // and creation count so the Viewer -> Subscriptions tab renders clickable channel cards.
    let mut p2p_subscribed_channels = Vec::with_capacity(p2p_sub_ids.len());
    for sub_ch in &p2p_sub_ids {
        let ch_hex = sub_ch.to_hex();
        let peer_info = raw_peers.iter().find(|p| p.channel_id == *sub_ch);
        let prof = state
            .daemon
            .node()
            .store()
            .get_channel_profile(sub_ch)
            .await
            .ok()
            .flatten();
        let vm = meta_map.get(sub_ch);
        let sub_handle = vm
            .map(|m| m.handle.clone())
            .or_else(|| peer_info.and_then(|p| p.handle.clone()))
            .or_else(|| {
                prof.as_ref()
                    .and_then(|p| format_handle(&p.payload.slug, sub_ch).ok())
            })
            .unwrap_or_else(|| format!("{}…", &ch_hex[..12]));
        let sub_name = prof
            .as_ref()
            .map(|p| p.payload.display_name.clone())
            .or_else(|| peer_info.and_then(|p| p.display_name.clone()))
            .unwrap_or_else(|| sub_handle.clone());
        let sub_avatar = vm
            .and_then(|m| m.avatar_url.clone())
            .or_else(|| {
                prof.as_ref()
                    .and_then(|p| p.payload.avatar_blob)
                    .or_else(|| peer_info.and_then(|p| p.avatar_blob))
                    .map(|b| format!("/api/thumb/{}/{}", ch_hex, b.to_hex()))
            });
        let video_count = state
            .daemon
            .node()
            .store()
            .list_creations(sub_ch)
            .await
            .map(|v| v.len())
            .unwrap_or(0);
        let sub_count = state
            .daemon
            .node()
            .store()
            .count_subscribers(sub_ch)
            .unwrap_or(0);
        p2p_subscribed_channels.push(serde_json::json!({
            "channel_id": ch_hex,
            "handle": sub_handle,
            "display_name": sub_name,
            "avatar_url": sub_avatar,
            "online": *sub_ch == status.channel_id || peer_info.is_some_and(|p| p.online),
            "verified_domain": verified_map.get(sub_ch).cloned(),
            "video_count": video_count,
            "subscriber_count": sub_count,
        }));
    }
    let local_profile = state
        .daemon
        .node()
        .store()
        .get_channel_profile(&status.channel_id)
        .await
        .ok()
        .flatten();
    let vanity_domain = local_profile
        .as_ref()
        .and_then(|p| p.payload.vanity_domain.clone());
    let verified_domain = state
        .verified_domains
        .read()
        .await
        .get(&status.channel_id)
        .cloned();

    Json(serde_json::json!({
        "channel_id": status.channel_id.to_hex(),
        "handle": handle,
        "display_name": display_name,
        "bio": bio,
        "vanity_domain": vanity_domain,
        "verified_domain": verified_domain,
        "avatar_url": avatar_url,
        "banner_url": banner_url,
        "payment_links": payment_links,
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
        "all_sponsors": all_sponsors,
        "total_subscribers": total_subscribers,
        "p2p_subscriptions": p2p_subscriptions,
        "p2p_subscribed_channels": p2p_subscribed_channels,
        "imported_subscriptions": imported_subscriptions,
    }))
    .into_response()
}

/// Returns Viewer Library (`history`, `watch_later`, `liked`).
async fn api_library(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let known = collect_all_known_creations(&state).await;
    let self_ch = state.daemon.node().channel_id();

    let history: Vec<_> = state
        .daemon
        .node()
        .store()
        .list_watch_history(50)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(ch, slug, pos, ts)| {
            let dto = known.get(&(ch.to_hex(), slug))?.clone();
            Some(serde_json::json!({
                "creation": dto,
                "last_position_sec": pos,
                "watched_at": ts,
            }))
        })
        .collect();

    let watch_later: Vec<CreationDto> = state
        .daemon
        .node()
        .store()
        .list_watch_later()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(ch, slug, _)| known.get(&(ch.to_hex(), slug)).cloned())
        .collect();

    let liked: Vec<CreationDto> = state
        .daemon
        .node()
        .store()
        .list_liked_creations(&self_ch)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(ch, slug)| known.get(&(ch.to_hex(), slug)).cloned())
        .collect();

    Json(serde_json::json!({
        "history": history,
        "watch_later": watch_later,
        "liked": liked,
    }))
    .into_response()
}

#[derive(Deserialize)]
struct HistoryBody {
    creator: String,
    slug: String,
    #[serde(default)]
    position_sec: u64,
}

async fn api_record_history(
    State(state): State<Arc<UiState>>,
    Json(body): Json<HistoryBody>,
) -> impl IntoResponse {
    let Ok(creator) = ChannelId::from_hex(body.creator.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid creator hex").into_response();
    };
    match state
        .daemon
        .node()
        .store()
        .record_watch_history(&creator, body.slug.trim(), body.position_sec, unix_now())
    {
        Ok(()) => StatusCode::OK.into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct WatchLaterBody {
    creator: String,
    slug: String,
}

async fn api_toggle_watch_later(
    State(state): State<Arc<UiState>>,
    Json(body): Json<WatchLaterBody>,
) -> impl IntoResponse {
    let Ok(creator) = ChannelId::from_hex(body.creator.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid creator hex").into_response();
    };
    match state
        .daemon
        .node()
        .store()
        .toggle_watch_later(&creator, body.slug.trim(), unix_now())
    {
        Ok(saved) => (StatusCode::OK, Json(serde_json::json!({ "saved": saved }))).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// Returns a YouTube-style Channel Page snapshot (avatar, banner, bio, tips, videos, sponsors).
async fn api_channel(
    State(state): State<Arc<UiState>>,
    Path(creator_hex): Path<String>,
) -> impl IntoResponse {
    let Ok(channel) = ChannelId::from_hex(creator_hex.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid creator ChannelId").into_response();
    };
    let self_ch = state.daemon.node().channel_id();
    let is_self = channel == self_ch;

    if !is_self {
        let _ = state.daemon.node().sync_channel_social(channel).await;
    }

    let meta_map = build_visual_meta_map(&state).await;
    let wl_set = watch_later_key_set(&state);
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
            && let Some(dto) = manifest_to_dto(&state, env, origin, &meta_map, &wl_set)
        {
            creations_map.insert(dto.slug.clone(), dto);
        }
    }
    for dto in collect_channel_creations(&state, &channel, origin, &meta_map, &wl_set).await {
        creations_map.insert(dto.slug.clone(), dto);
    }
    let mut creations: Vec<CreationDto> = creations_map.into_values().collect();
    creations.sort_by_key(|a| std::cmp::Reverse(a.published_at));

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

    let ch_hex = channel.to_hex();
    let handle = profile
        .as_ref()
        .and_then(|p| format_handle(&p.payload.slug, &channel).ok())
        .or_else(|| peer_info.as_ref().and_then(|p| p.handle.clone()))
        .unwrap_or_else(|| format!("{}…", &ch_hex[..12]));
    let display_name = profile
        .as_ref()
        .map(|p| p.payload.display_name.clone())
        .or_else(|| peer_info.as_ref().and_then(|p| p.display_name.clone()))
        .unwrap_or_else(|| handle.clone());
    let avatar_url = profile
        .as_ref()
        .and_then(|p| p.payload.avatar_blob)
        .or_else(|| peer_info.as_ref().and_then(|p| p.avatar_blob))
        .map(|b| format!("/api/thumb/{}/{}", ch_hex, b.to_hex()));
    let banner_url = profile
        .as_ref()
        .and_then(|p| p.payload.banner_blob)
        .map(|b| format!("/api/thumb/{}/{}", ch_hex, b.to_hex()));
    let payment_links: Vec<PaymentLinkDto> = profile
        .as_ref()
        .map(|p| p.payload.payment_links.iter().map(payment_to_dto).collect())
        .unwrap_or_default();
    let vanity_domain = profile.as_ref().and_then(|p| p.payload.vanity_domain.clone());
    let verified_domain = state.verified_domains.read().await.get(&channel).cloned();
    let viewed_slug = profile
        .as_ref()
        .map(|p| p.payload.slug.clone())
        .unwrap_or_else(|| {
            handle
                .trim_start_matches('@')
                .split('#')
                .next()
                .unwrap_or("")
                .to_string()
        });
    // Layer-3 Lookalike Shield: warn viewers (strictly advisory, never banning) if an unverified,
    // unsubscribed channel uses the exact same handle slug as your own or a subscribed channel.
    let mut lookalike_warning: Option<String> = None;
    if !is_self && !is_subscribed && verified_domain.is_none() && !viewed_slug.is_empty() {
        let mut trusted_ids = vec![self_ch];
        trusted_ids.extend(subs.iter().copied());
        for trusted in trusted_ids {
            if trusted == channel {
                continue;
            }
            if let Ok(Some(tprof)) = state.daemon.node().store().get_channel_profile(&trusted).await
                && tprof.payload.slug.eq_ignore_ascii_case(&viewed_slug)
            {
                let trusted_handle =
                    format_handle(&tprof.payload.slug, &trusted).unwrap_or_else(|_| tprof.payload.slug.clone());
                lookalike_warning = Some(format!(
                    "Unverified lookalike: this channel uses the same name '@{viewed_slug}' as {trusted_handle}, which has a different cryptographic ChannelId. Verify their domain or #tag before trusting."
                ));
                break;
            }
        }
    }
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
        .iter()
        .map(|s| sponsor_to_dto(s, now))
        .collect();

    let subscriber_count = state
        .daemon
        .node()
        .store()
        .count_subscribers(&channel)
        .unwrap_or(0);

    Json(serde_json::json!({
        "channel_id": ch_hex,
        "handle": handle,
        "display_name": display_name,
        "bio": bio,
        "vanity_domain": vanity_domain,
        "verified_domain": verified_domain,
        "lookalike_warning": lookalike_warning,
        "avatar_url": avatar_url,
        "banner_url": banner_url,
        "payment_links": payment_links,
        "online": online,
        "is_self": is_self,
        "is_subscribed": is_subscribed,
        "subscriber_count": subscriber_count,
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
    #[serde(default)]
    vanity_domain: Option<String>,
    #[serde(default)]
    avatar_path: Option<String>,
    #[serde(default)]
    banner_path: Option<String>,
    /// Optional so partial updates (e.g. saving `vanity_domain` during verification) preserve
    /// existing saved Ko-fi / Lightning tip links instead of wiping them to empty.
    #[serde(default)]
    payment_links: Option<Vec<PaymentLinkDto>>,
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

    let validated_payments = if let Some(raw_links) = body.payment_links {
        let mut parsed = Vec::new();
        for item in raw_links.into_iter().take(6) {
            let val = item.value.trim().to_string();
            if val.is_empty() {
                continue;
            }
            match item.kind.trim().to_ascii_lowercase().as_str() {
                "fiat" => {
                    if !is_safe_external_url(&val) {
                        return (
                            StatusCode::BAD_REQUEST,
                            "support link URL must start with https:// or http://",
                        )
                            .into_response();
                    }
                    let label = if item.label.trim().is_empty() {
                        "Support Creator".to_string()
                    } else {
                        item.label.trim().chars().take(48).collect()
                    };
                    parsed.push(PaymentMethod::FiatLink { label, url: val });
                }
                "bolt12" => parsed.push(PaymentMethod::Bolt12Offer { offer: val }),
                "monero" => parsed.push(PaymentMethod::Monero { address: val }),
                _ => {}
            }
        }
        parsed
    } else {
        // Omitted `payment_links`: preserve any existing saved tip/support links.
        let self_ch = state.daemon.node().channel_id();
        state
            .daemon
            .node()
            .store()
            .get_channel_profile(&self_ch)
            .await
            .ok()
            .flatten()
            .map(|p| p.payload.payment_links)
            .unwrap_or_default()
    };

    // Validate optional `vanity_domain` BEFORE publishing/mutating the profile so an invalid
    // address never leaves a half-saved profile update (`W3-P1-4`).
    let validated_vanity_domain: Option<Option<String>> = match body.vanity_domain.as_deref() {
        Some(raw_dom) => {
            let normalized = normalize_verification_target(raw_dom).map(|t| t.display_target);
            if !raw_dom.trim().is_empty() && normalized.is_none() {
                return (
                    StatusCode::BAD_REQUEST,
                    "invalid address (examples: github.com/yourname/repo, yourname.github.io/Repo, or yourdomain.com)",
                )
                    .into_response();
            }
            Some(normalized)
        }
        None => None,
    };

    let avatar_buf = body
        .avatar_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let banner_buf = body
        .banner_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);

    let res = state
        .daemon
        .node()
        .publish_channel_profile_full(
            display_name,
            body.slug,
            body.bio,
            avatar_buf.as_deref(),
            banner_buf.as_deref(),
            validated_payments,
        )
        .await;

    if let Some(ref ap) = avatar_buf {
        cleanup_staged_upload(&state, ap).await;
    }
    if let Some(ref bp) = banner_buf {
        cleanup_staged_upload(&state, bp).await;
    }

    match res {
        Ok(mut env) => {
            if let Some(normalized) = validated_vanity_domain
                && let Ok(updated) = state
                    .daemon
                    .node()
                    .set_channel_vanity_domain(normalized)
                    .await
            {
                env = updated;
            }
            let handle = format_handle(&env.payload.slug, &env.author).unwrap_or_default();
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "handle": handle,
                    "display_name": env.payload.display_name,
                    "vanity_domain": env.payload.vanity_domain,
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
    let seq = UPLOAD_STAGE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dest = uploads_dir.join(format!("{}-{seq}-{safe}", unix_now()));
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
                    drop(file);
                    let _ = tokio::fs::remove_file(&dest).await;
                    return (StatusCode::INTERNAL_SERVER_ERROR, format!("write upload: {e}")).into_response();
                }
                total_bytes += bytes.len() as u64;
            }
            Err(e) => {
                drop(file);
                let _ = tokio::fs::remove_file(&dest).await;
                return (StatusCode::BAD_REQUEST, format!("read upload stream: {e}")).into_response();
            }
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

async fn save_bounded_upload(
    state: &UiState,
    filename: &str,
    prefix: &str,
    max_bytes: usize,
    body: Body,
) -> Response {
    let uploads_dir = state.daemon.node().data_dir().join("uploads");
    if let Err(e) = tokio::fs::create_dir_all(&uploads_dir).await {
        return (StatusCode::INTERNAL_SERVER_ERROR, format!("mkdir uploads: {e}")).into_response();
    }
    let safe = sanitize_filename(filename);
    let seq = UPLOAD_STAGE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dest = uploads_dir.join(format!("{}-{seq}-{prefix}-{safe}", unix_now()));
    let mut file = match tokio::fs::File::create(&dest).await {
        Ok(f) => f,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, format!("create upload: {e}")).into_response(),
    };

    let mut stream = body.into_data_stream();
    let mut total_bytes: usize = 0;
    while let Some(chunk) = stream.next().await {
        match chunk {
            Ok(bytes) => {
                total_bytes += bytes.len();
                if total_bytes > max_bytes {
                    drop(file);
                    let _ = tokio::fs::remove_file(&dest).await;
                    return (StatusCode::PAYLOAD_TOO_LARGE, "uploaded file exceeds size limit")
                        .into_response();
                }
                if let Err(e) = file.write_all(&bytes).await {
                    drop(file);
                    let _ = tokio::fs::remove_file(&dest).await;
                    return (StatusCode::INTERNAL_SERVER_ERROR, format!("write upload: {e}"))
                        .into_response();
                }
            }
            Err(e) => {
                drop(file);
                let _ = tokio::fs::remove_file(&dest).await;
                return (StatusCode::BAD_REQUEST, format!("read stream: {e}")).into_response();
            }
        }
    }
    let _ = file.flush().await;
    drop(file);
    let abs_dest = std::path::absolute(&dest).unwrap_or(dest);

    (
        StatusCode::OK,
        Json(serde_json::json!({ "path": abs_dest.to_string_lossy() })),
    )
        .into_response()
}

async fn api_upload_thumbnail(
    State(state): State<Arc<UiState>>,
    Query(q): Query<UploadQuery>,
    body: Body,
) -> impl IntoResponse {
    save_bounded_upload(&state, &q.filename, "img", MAX_IMAGE_BYTES, body).await
}

async fn api_upload_caption(
    State(state): State<Arc<UiState>>,
    Query(q): Query<UploadQuery>,
    body: Body,
) -> impl IntoResponse {
    save_bounded_upload(&state, &q.filename, "vtt", MAX_CAPTION_BYTES, body).await
}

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
        .read_blob_bytes(creator, blob, MAX_IMAGE_BYTES)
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

async fn api_caption_vtt(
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
        .read_blob_bytes(creator, blob, MAX_CAPTION_BYTES)
        .await
    {
        Ok(bytes) => {
            let mut resp = Response::new(Body::from(bytes));
            resp.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/vtt; charset=utf-8"),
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
    kind: String,
    #[serde(default)]
    internet: bool,
}

async fn api_discover(
    State(state): State<Arc<UiState>>,
    Query(query): Query<DiscoverQuery>,
) -> impl IntoResponse {
    let safety_policy = state.daemon.node().load_safety_policy();
    let family_blocks_search =
        safety_policy.family_mode_enabled && safety_policy.family_disable_global_search;
    let q_trimmed = if family_blocks_search {
        ""
    } else {
        query.q.trim()
    };
    let topic_trimmed = query.topic.trim().trim_start_matches('#').to_ascii_lowercase();
    let topic_opt = if !topic_trimmed.is_empty() && topic_trimmed != "all" {
        Some(topic_trimmed.as_str())
    } else {
        None
    };

    if !family_blocks_search
        && q_trimmed.len() == 64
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
    } else if !family_blocks_search && query.internet {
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

    let raw_peers = state.daemon.node().discovered_peers();
    let online_peer_count = raw_peers.iter().filter(|p| p.online).count();
    let self_ch = state.daemon.node().channel_id();
    let self_hex = self_ch.to_hex();
    let subs: std::collections::HashSet<ChannelId> = state
        .daemon
        .node()
        .store()
        .list_subscriptions()
        .await
        .unwrap_or_default()
        .into_iter()
        .collect();

    // Use cryptographically verified `@domain` proofs cached in `state.verified_domains`
    // so unverified vanity claims can never spoof a Web-of-Trust boost.
    let verified_domains = state.verified_domains.read().await.clone();

    let mut all_items: Vec<CreationDto> = Vec::new();
    for mut item in collect_all_known_creations(&state).await.into_values() {
        let Ok(creator_ch) = ChannelId::from_hex(&item.creator) else {
            continue;
        };
        let blob_opt = BlobHash::from_hex(&item.blob).ok();
        let phash_opt = item
            .provenance_phash
            .as_deref()
            .and_then(|h| localpeer_proto::PerceptualHash::from_hex(h).ok());
        let is_self = item.creator == self_hex;
        let is_subscribed = subs.contains(&creator_ch);

        let eval = safety_policy.evaluate_creation(
            &creator_ch,
            blob_opt.as_ref(),
            phash_opt.as_ref(),
            &item.tags,
            is_subscribed,
            is_self,
        );
        if !eval.allowed {
            continue;
        }
        item.safety_blurred = eval.blurred;
        item.safety_labels = eval.labels;
        item.safety_reasons = eval.reasons;
        item.wot_score = localpeer_proto::compute_wot_discover_score(localpeer_proto::WotScoreInput {
            is_self,
            is_subscribed,
            has_verified_domain: verified_domains.contains_key(&creator_ch),
            active_peer_count: if item.origin == "local" {
                1
            } else {
                raw_peers
                    .iter()
                    .filter(|p| p.online && p.channel_id == creator_ch)
                    .count() as u32
            },
            has_advisory_label: !item.safety_labels.is_empty(),
            published_at: item.published_at,
        });
        all_items.push(item);
    }

    let scope = query.scope.trim().to_ascii_lowercase();
    if !scope.is_empty() && scope != "all" {
        all_items.retain(|item| item.origin == scope);
    }

    let kind_filter = query.kind.trim().to_ascii_lowercase();
    if !kind_filter.is_empty() && kind_filter != "all" {
        all_items.retain(|item| item.kind == kind_filter);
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
    } else if safety_policy.wot_ranking_enabled {
        all_items.sort_by_key(|a| std::cmp::Reverse(a.wot_score));
        all_items
    } else {
        all_items.sort_by_key(|a| std::cmp::Reverse(a.published_at));
        all_items
    };

    if let Some(topic) = topic_opt {
        results.retain(|item| {
            item.tags
                .iter()
                .any(|t| t.trim_start_matches('#').eq_ignore_ascii_case(topic))
        });
    }

    let peers: Vec<PeerDto> = raw_peers.iter().map(peer_to_dto).collect();

    Json(serde_json::json!({
        "items": results,
        "peers": peers,
        "online_peer_count": online_peer_count,
        "family_mode_enabled": safety_policy.family_mode_enabled,
        "family_hide_comments": safety_policy.family_hide_comments,
        "family_disable_global_search": safety_policy.family_disable_global_search,
        "safe_mode_default": safety_policy.safe_mode_default,
        "wot_ranking_enabled": safety_policy.wot_ranking_enabled,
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

/// Extracts a clean YouTube video ID from either a full YouTube URL (`watch?v=`, `youtu.be/`,
/// `shorts/`) or a bare 11-character ID. Strictly local string parsing — zero network calls.
pub fn normalize_youtube_video_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let candidate = if let Some(after_v) = trimmed.split("v=").nth(1) {
        after_v.split(&['&', '#', '?'][..]).next().unwrap_or("")
    } else if let Some(after_short) = trimmed.split("youtu.be/").nth(1) {
        after_short.split(&['&', '#', '?', '/'][..]).next().unwrap_or("")
    } else if let Some(after_shorts) = trimmed.split("/shorts/").nth(1) {
        after_shorts.split(&['&', '#', '?', '/'][..]).next().unwrap_or("")
    } else {
        trimmed
    };
    let clean = candidate.trim();
    if clean.len() >= 6
        && clean.len() <= 24
        && clean
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        Some(clean.to_string())
    } else {
        None
    }
}

/// Lightweight read-only liveness check used by the static `#watch` launcher & MV3 extension.
async fn api_health(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let (handle, display_name, _, _, _, _) = current_local_profile(&state).await;
    Json(serde_json::json!({
        "ok": true,
        "handle": handle,
        "display_name": display_name,
        "channel_id": state.daemon.node().channel_id().to_hex(),
    }))
}

#[derive(Deserialize)]
struct ResolveWatchQuery {
    target: String,
}

/// Resolves a `#watch/<creator>/<blob>` or legacy `#watch/<blob>` deep-link target into a
/// playable `CreationDto`, automatically dialing `<creator>` over P2P/DHT if not yet cached.
async fn api_resolve_watch(
    State(state): State<Arc<UiState>>,
    Query(q): Query<ResolveWatchQuery>,
) -> impl IntoResponse {
    let raw = q.target.trim().trim_start_matches("#watch/").trim_start_matches('/');
    let (creator_opt, blob_hex) = if let Some((c, b)) = raw.split_once('/') {
        (Some(c.trim().to_ascii_lowercase()), b.trim().to_ascii_lowercase())
    } else {
        (None, raw.to_ascii_lowercase())
    };

    let Ok(blob) = BlobHash::from_hex(&blob_hex) else {
        return (StatusCode::BAD_REQUEST, "invalid watch blob hash").into_response();
    };
    let creator_parsed = match creator_opt {
        Some(ref c) => match ChannelId::from_hex(c) {
            Ok(ch) => Some(ch),
            Err(_) => return (StatusCode::BAD_REQUEST, "invalid creator hex").into_response(),
        },
        None => None,
    };

    let mut known = collect_all_known_creations(&state).await;
    if let Some(found) = known.values().find(|dto| {
        dto.blob == blob_hex
            && creator_parsed
                .as_ref()
                .is_none_or(|ch| dto.creator == ch.to_hex())
    }) {
        return (StatusCode::OK, Json(found.clone())).into_response();
    }

    // If creator was provided and not yet discovered locally, dial them over P2P/DHT (5s bound).
    if let Some(ch) = creator_parsed {
        let ch_hex = ch.to_hex();
        if ch != state.daemon.node().channel_id() {
            let _ = tokio::time::timeout(
                std::time::Duration::from_secs(5),
                state.daemon.node().connect_and_discover_peer(&ch_hex),
            )
            .await;
            known = collect_all_known_creations(&state).await;
            if let Some(found) = known
                .values()
                .find(|dto| dto.blob == blob_hex && dto.creator == ch_hex)
            {
                return (StatusCode::OK, Json(found.clone())).into_response();
            }
        }

        // Synthesize a minimal playable DTO so direct creator/blob links still stream over P2P.
        let synthetic = CreationDto {
            share_url: format!("{SHARE_LINK_BASE}{ch_hex}/{blob_hex}"),
            creator: ch_hex.clone(),
            creator_handle: format!("{}…", &ch_hex[..12]),
            creator_avatar_url: None,
            origin: "network".to_string(),
            kind: "video".to_string(),
            slug: format!("p2p-{}", &blob_hex[..8]),
            title: format!("P2P Shared Media ({}…)", &blob_hex[..12]),
            description_md: "Opened directly via privacy-preserving LocalPeer #watch link.".to_string(),
            tags: vec![],
            blob: blob_hex.clone(),
            byte_len: 0,
            duration_ms: None,
            thumbnail_url: None,
            caption_url: None,
            chapters: vec![],
            stream_url: state.daemon.node().http_blob_url(&blob),
            renditions: vec![RenditionDto {
                label: "original".to_string(),
                mime_type: "video/mp4".to_string(),
                blob: blob_hex.clone(),
                byte_len: 0,
                width: None,
                height: None,
                stream_url: state.daemon.node().http_blob_url(&blob),
            }],
            published_at: unix_now(),
            in_watch_later: false,
            youtube_mirror_video_id: None,
            member_tier_key_id: None,
            has_member_access: true,
            provenance_phash: None,
            provenance_status: "original".to_string(),
            provenance_original_creator: None,
            provenance_original_slug: None,
            remixed_from: vec![],
            safety_blurred: false,
            safety_labels: Vec::new(),
            safety_reasons: Vec::new(),
            wot_score: 0,
        };
        return (StatusCode::OK, Json(synthetic)).into_response();
    }

    (
        StatusCode::NOT_FOUND,
        "blob not found in local or discovered catalogs; share links with #watch/<creator>/<blob> enable global DHT lookup",
    )
        .into_response()
}

#[derive(Deserialize)]
struct ResolveYouTubeQuery {
    #[serde(default)]
    v: String,
    #[serde(default)]
    channel: String,
    #[serde(default)]
    handle: String,
    #[serde(default)]
    t: u64,
    /// Optional explicit `localpeer:@slug#tag` handle discovered in a YouTube channel or video description.
    #[serde(default)]
    lp_handle: String,
    /// Optional explicit 64-hex LocalPeer `ChannelId` discovered via `localpeer://channel/<hex>`.
    #[serde(default)]
    lp_channel: String,
    /// Optional explicit `<64-hex>/<64-hex>` target discovered via `localpeer://watch/...` or `#watch/...`.
    #[serde(default)]
    lp_watch: String,
}

/// Read-only loopback bridge for the MV3 LocalPeer Companion extension: matches a YouTube video ID,
/// `UC...` channel ID, `@handle`, or explicit `localpeer:@slug#tag` / `localpeer://` bio link
/// strictly against this node's local + discovered P2P catalog
/// (100% offline — zero requests to YouTube or any central server).
async fn api_resolve_youtube(
    State(state): State<Arc<UiState>>,
    headers: axum::http::HeaderMap,
    Query(q): Query<ResolveYouTubeQuery>,
) -> impl IntoResponse {
    let fallback_host = match state.bound_port {
        Some(p) => format!("127.0.0.1:{p}"),
        None => "127.0.0.1:4780".to_string(),
    };
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .filter(|h| is_allowed_bound_host(h, state.bound_port))
        .unwrap_or(&fallback_host);
    let app_base = format!("http://{host}");

    let t_suffix = if q.t > 0 {
        format!("&t={}", q.t)
    } else {
        String::new()
    };

    // 0. Explicit `localpeer://watch/<64-hex>/<64-hex>` or `#watch/...` link found in description.
    let lp_watch = q.lp_watch.trim();
    if let Some((creator_hex, blob_hex)) = lp_watch.split_once('/')
        && is_hex64(creator_hex)
        && is_hex64(blob_hex)
    {
        let c_low = creator_hex.to_ascii_lowercase();
        let b_low = blob_hex.to_ascii_lowercase();
        return Json(serde_json::json!({
            "matched": true,
            "match_kind": "video",
            "creator_handle": format!("{}…", &c_low[..10]),
            "watch_url": format!("{app_base}/?watch={c_low}/{b_low}{t_suffix}"),
            "channel_url": format!("{app_base}/?channel={c_low}"),
            "app_url": format!("{app_base}/"),
        }))
        .into_response();
    }

    let known = collect_all_known_creations(&state).await;
    let video_id = normalize_youtube_video_id(&q.v);

    // 1. Exact video match by `youtube_mirror_video_id` (best experience: preserves timestamp `t`).
    if let Some(ref vid) = video_id
        && let Some(dto) = known.values().find(|c| {
            c.youtube_mirror_video_id
                .as_deref()
                .is_some_and(|m| m.eq_ignore_ascii_case(vid))
        })
    {
        return Json(serde_json::json!({
            "matched": true,
            "match_kind": "video",
            "title": dto.title,
            "creator_handle": dto.creator_handle,
            "watch_url": format!("{app_base}/?watch={}/{}{t_suffix}", dto.creator, dto.blob),
            "channel_url": format!("{app_base}/?channel={}", dto.creator),
            "app_url": format!("{app_base}/"),
        }))
        .into_response();
    }

    // 1b. Explicit `localpeer://channel/<64-hex>` declared in the creator's bio/description.
    let lp_channel = q.lp_channel.trim();
    if is_hex64(lp_channel) {
        let ch_low = lp_channel.to_ascii_lowercase();
        let meta = build_visual_meta_map(&state).await;
        let handle_label = ChannelId::from_hex(&ch_low)
            .ok()
            .and_then(|cid| meta.get(&cid).map(|m| m.handle.clone()))
            .unwrap_or_else(|| format!("{}…", &ch_low[..10]));
        return Json(serde_json::json!({
            "matched": true,
            "match_kind": "channel",
            "creator_handle": handle_label,
            "channel_url": format!("{app_base}/?channel={ch_low}"),
            "app_url": format!("{app_base}/"),
        }))
        .into_response();
    }

    // 1c. Explicit `localpeer:@slug#tag` handle declared in the creator's YouTube bio/description.
    // Validate strictly to safe ASCII handle characters so hostile page text cannot inject query params.
    let lp_handle_clean = q
        .lp_handle
        .trim()
        .strip_prefix("localpeer:")
        .unwrap_or(q.lp_handle.trim())
        .trim();
    if lp_handle_clean.starts_with('@')
        && lp_handle_clean.contains('#')
        && lp_handle_clean.len() <= 80
        && lp_handle_clean
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '@' | '#' | '-' | '_' | '.'))
    {
        let meta = build_visual_meta_map(&state).await;
        if let Some((ch, info)) = meta
            .iter()
            .find(|(_, m)| m.handle.eq_ignore_ascii_case(lp_handle_clean))
        {
            return Json(serde_json::json!({
                "matched": true,
                "match_kind": "channel",
                "creator_handle": info.handle,
                "channel_url": format!("{app_base}/?channel={}", ch.to_hex()),
                "app_url": format!("{app_base}/"),
            }))
            .into_response();
        }
        // Not yet in local SQLite cache: deep-link directly into LocalPeer's DHT/mesh search for this handle.
        let encoded = lp_handle_clean.replace('#', "%23");
        return Json(serde_json::json!({
            "matched": true,
            "match_kind": "bio_handle",
            "creator_handle": lp_handle_clean,
            "channel_url": format!("{app_base}/?search={encoded}"),
            "app_url": format!("{app_base}/"),
        }))
        .into_response();
    }

    // 2. Match by imported YouTube `UC...` channel ID that has been Lifeboat-linked to LocalPeer.
    let yt_chan = q.channel.trim();
    if !yt_chan.is_empty() {
        let imported = state.imported_subs.read().await;
        if let Some(sub) = imported.iter().find(|s| {
            s.external_channel_id.eq_ignore_ascii_case(yt_chan)
                && s.linked_localpeer_channel.is_some()
        }) && let Some(ch) = sub.linked_localpeer_channel
        {
            let ch_hex = ch.to_hex();
            return Json(serde_json::json!({
                "matched": true,
                "match_kind": "channel",
                "creator_handle": sub.title,
                "channel_url": format!("{app_base}/?channel={ch_hex}"),
                "app_url": format!("{app_base}/"),
            }))
            .into_response();
        }
    }

    // 3. Match by `@handle` slug against local + discovered LocalPeer creators.
    let yt_handle = q.handle.trim().trim_start_matches('@').to_ascii_lowercase();
    if !yt_handle.is_empty() {
        let meta = build_visual_meta_map(&state).await;
        if let Some((ch, info)) = meta.iter().find(|(_, m)| {
            let slug = m
                .handle
                .trim_start_matches('@')
                .split('#')
                .next()
                .unwrap_or("");
            slug.eq_ignore_ascii_case(&yt_handle)
        }) {
            return Json(serde_json::json!({
                "matched": true,
                "match_kind": "channel",
                "creator_handle": info.handle,
                "channel_url": format!("{app_base}/?channel={}", ch.to_hex()),
                "app_url": format!("{app_base}/"),
            }))
            .into_response();
        }
    }

    Json(serde_json::json!({
        "matched": false,
        "app_url": format!("{app_base}/"),
    }))
    .into_response()
}

#[derive(Deserialize)]
struct WatchBody {
    creator: String,
    blob: String,
    #[serde(default)]
    byte_len: u64,
    #[serde(default)]
    member_tier_key_id: Option<String>,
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

    // Look up known metadata (byte length & member tier lock) if caller omitted either field.
    let mut total_size = body.byte_len;
    let mut member_tier = body
        .member_tier_key_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if total_size == 0 || member_tier.is_none() {
        let known = collect_all_known_creations(&state).await;
        let blob_hex = blob.to_hex();
        if let Some(found) = known.values().find(|c| c.blob == blob_hex) {
            if total_size == 0 {
                total_size = found.byte_len;
            }
            if member_tier.is_none() {
                member_tier = found.member_tier_key_id.clone();
            }
        }
    }

    if let Some(tier) = member_tier {
        if !state.daemon.node().has_member_access(&creator, &tier) {
            return (
                StatusCode::FORBIDDEN,
                format!("Members-only video (tier: {tier}). Import a creator LP_PASS1 pass to unlock."),
            )
                .into_response();
        }
        return (
            StatusCode::OK,
            Json(serde_json::json!({
                "stream_url": format!("/api/member-stream/{}/{}/{tier}", creator.to_hex(), blob.to_hex()),
                "fetched_from_network": creator != state.daemon.node().channel_id(),
                "progressive": false,
                "member_decrypted": true,
            })),
        )
            .into_response();
    }

    match state
        .daemon
        .node()
        .prepare_progressive_stream(creator, blob, total_size)
        .await
    {
        Ok(fetched_from_network) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "stream_url": state.daemon.node().http_blob_url(&blob),
                "fetched_from_network": fetched_from_network,
                "progressive": total_size > 0,
            })),
        )
            .into_response(),
        Err(e) => (StatusCode::BAD_GATEWAY, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct ChapterInput {
    start_ms: u64,
    #[serde(default)]
    end_ms: u64,
    title: String,
}

#[derive(Deserialize)]
struct PublishBody {
    file_path: String,
    #[serde(default)]
    thumbnail_path: Option<String>,
    #[serde(default)]
    caption_vtt_path: Option<String>,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    optimize_mode: String,
    title: String,
    #[serde(default)]
    description_md: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    duration_ms: Option<u64>,
    #[serde(default)]
    chapters: Vec<ChapterInput>,
    #[serde(default)]
    youtube_mirror_video_id: Option<String>,
    #[serde(default)]
    member_tier_id: Option<String>,
    #[serde(default)]
    remixed_from: Vec<RemixCreditDto>,
}

/// Optional local GPU / `-movflags +faststart` packaging before importing into `iroh-blobs`.
/// Returns `(effective_media_path, encoder_used, optional_temp_file_to_cleanup)`.
async fn maybe_optimize_media(
    state: &UiState,
    input: &StdPath,
    optimize_mode: &str,
) -> Result<(PathBuf, Option<String>, Option<PathBuf>), String> {
    let mode = optimize_mode.trim().to_ascii_lowercase();
    if mode.is_empty() || mode == "original" {
        return Ok((input.to_path_buf(), None, None));
    }

    let profile = match mode.as_str() {
        "faststart" => EncodeProfile {
            label: format!("faststart-{}", unix_now()),
            max_width: None,
            max_height: None,
            target_bitrate_bps: 0,
            stream_copy: true,
        },
        "gpu_av1" | "gpu_1080p" => EncodeProfile {
            label: format!("gpu1080p-{}", unix_now()),
            max_width: Some(1920),
            max_height: Some(1080),
            target_bitrate_bps: 4_500_000,
            stream_copy: false,
        },
        _ => return Ok((input.to_path_buf(), None, None)),
    };

    let stage_dir = state.daemon.node().data_dir().join("uploads");
    let pipeline = FfmpegMediaPipeline::default();
    let packaged = pipeline
        .package_vod(input, &stage_dir, &profile)
        .await
        .map_err(|e| format!("GPU/faststart optimization failed: {e}"))?;
    let out = packaged.output_path.clone();
    Ok((
        out.clone(),
        Some(packaged.encoder_used.ffmpeg_name().to_string()),
        Some(out),
    ))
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
        return (StatusCode::BAD_REQUEST, "description exceeds 256 KiB limit").into_response();
    }

    let opt_mode_lower = body.optimize_mode.trim().to_ascii_lowercase();
    let media_kind = parse_media_kind(&body.kind);
    let clean_tags = sanitize_tags(body.tags);
    let orig_media_path = PathBuf::from(body.file_path.trim());
    let (effective_media_path, encoder_used, opt_temp) =
        match maybe_optimize_media(&state, &orig_media_path, &body.optimize_mode).await {
            Ok(v) => v,
            Err(e) => return (StatusCode::BAD_REQUEST, e).into_response(),
        };

    // If creator requested `multi_rendition` on a public video, generate a best-effort local 720p
    // streaming rendition via FFmpeg BEFORE staging cleanup so viewers get a Quality Switcher!
    let extra_720p_temp = if opt_mode_lower == "multi_rendition"
        && body
            .member_tier_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_none()
        && media_kind == MediaKind::Video
    {
        let stage_dir = state.daemon.node().data_dir().join("uploads");
        let prof_720 = EncodeProfile {
            label: format!("720p-{}", unix_now()),
            max_width: Some(1280),
            max_height: Some(720),
            target_bitrate_bps: 2_500_000,
            stream_copy: false,
        };
        FfmpegMediaPipeline::default()
            .package_vod(&orig_media_path, &stage_dir, &prof_720)
            .await
            .ok()
            .map(|p| p.output_path)
    } else {
        None
    };

    let thumb_buf = body
        .thumbnail_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let vtt_buf = body
        .caption_vtt_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let chapters: Vec<ChapterSegment> = body
        .chapters
        .into_iter()
        .take(50)
        .filter(|c| !c.title.trim().is_empty())
        .map(|c| ChapterSegment {
            start_ms: c.start_ms,
            end_ms: c.end_ms.max(c.start_ms),
            title: c.title.trim().chars().take(80).collect(),
        })
        .collect();

    let member_tier = body
        .member_tier_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let res = if let Some(tier_id) = member_tier {
        state
            .daemon
            .node()
            .publish_member_only_media(
                &effective_media_path,
                thumb_buf.as_deref(),
                vtt_buf.as_deref(),
                title,
                body.description_md,
                parse_media_kind(&body.kind),
                clean_tags,
                body.duration_ms,
                chapters,
                tier_id,
            )
            .await
    } else {
        state
            .daemon
            .node()
            .publish_media_full(
                &effective_media_path,
                thumb_buf.as_deref(),
                vtt_buf.as_deref(),
                title,
                body.description_md,
                parse_media_kind(&body.kind),
                None,
                clean_tags,
                body.duration_ms,
                chapters,
            )
            .await
    };

    // Compute 16-byte perceptual fingerprint (`pHash`) BEFORE staging cleanup so every published
    // creation carries signed first-seen anti-freebooter provenance.
    let computed_phash = DefaultPerceptualHasher
        .compute_phash(&effective_media_path)
        .await
        .ok();
    let remix_refs: Vec<CreationRef> = body
        .remixed_from
        .into_iter()
        .take(12)
        .filter_map(|r| {
            let ch = ChannelId::from_hex(r.creator.trim()).ok()?;
            let slug = r.slug.trim().to_string();
            if slug.is_empty() {
                return None;
            }
            let ref_blob = BlobHash::of_bytes(format!("{}/{slug}", ch.to_hex()).as_bytes());
            Some(CreationRef {
                creator: ch,
                slug,
                blob: ref_blob,
            })
        })
        .collect();

    let transcript_for_search = if let Some(ref vp) = vtt_buf {
        tokio::fs::read_to_string(vp)
            .await
            .ok()
            .map(|raw| extract_plain_transcript(&raw))
            .filter(|t| !t.trim().is_empty())
    } else {
        None
    };

    cleanup_staged_upload(&state, &orig_media_path).await;
    if let Some(ref opt) = opt_temp {
        cleanup_staged_upload(&state, opt).await;
    }
    if let Some(ref tp) = thumb_buf {
        cleanup_staged_upload(&state, tp).await;
    }
    if let Some(ref vp) = vtt_buf {
        cleanup_staged_upload(&state, vp).await;
    }

    match res {
        Ok(mut env) => {
            if (computed_phash.is_some() || !remix_refs.is_empty())
                && let Ok(updated) = state
                    .daemon
                    .node()
                    .set_creation_provenance_and_remixes(
                        &env.payload.slug,
                        computed_phash,
                        remix_refs,
                    )
                    .await
            {
                env = updated;
            }
            if let Some(ref extra_720p) = extra_720p_temp {
                if let Ok(updated) = state
                    .daemon
                    .node()
                    .add_creation_rendition(
                        &env.payload.slug,
                        "720p".to_string(),
                        extra_720p,
                        Some(1280),
                        Some(720),
                    )
                    .await
                {
                    env = updated;
                }
                cleanup_staged_upload(&state, extra_720p).await;
            }
            if let Some(yt_id) = body
                .youtube_mirror_video_id
                .as_deref()
                .and_then(normalize_youtube_video_id)
                && let Ok(updated) = state
                    .daemon
                    .node()
                    .set_creation_youtube_mirror_id(&env.payload.slug, Some(yt_id))
                    .await
            {
                env = updated;
            }
            let _ = state
                .search
                .index_creation(env.author, &env.payload, transcript_for_search.as_deref())
                .await;

            // Optional 24/7 creator-owned R2 / S3 / Blossom auto-mirror hook (`Phase C`).
            // Best-effort: local P2P publish ALWAYS succeeds even if the external bucket is offline.
            let mirror_cfg =
                localpeerd::mirror_sync::load_mirror_upload_config(state.daemon.node().data_dir());
            let (mirror_uploaded, mirror_error) =
                if mirror_cfg.enabled && env.payload.member_tier_key_id.is_none() {
                    match localpeerd::mirror_sync::mirror_creation_blobs(
                        state.daemon.node(),
                        &mirror_cfg,
                        &env.payload,
                    )
                    .await
                    {
                        Ok(rep) => {
                            let err_msg = if rep.errors.is_empty() {
                                None
                            } else {
                                Some(rep.errors.join("; "))
                            };
                            (rep.uploaded, err_msg)
                        }
                        Err(e) => (0, Some(e.to_string())),
                    }
                } else {
                    (0, None)
                };

            // Optional 1-click auto-announce hook to creator's configured Mastodon/Fediverse
            // instance (`W3-P1-4`). Best-effort and strictly skipped for members-only uploads.
            let social_cfg = load_social_announce_config(state.daemon.node().data_dir());
            let first_blob_hex = env
                .payload
                .renditions
                .first()
                .map(|r| r.blob.to_hex())
                .unwrap_or_default();
            let (announced_url, announce_error) = if social_cfg.auto_announce_on_publish
                && env.payload.member_tier_key_id.is_none()
                && social_cfg.validate_mastodon().is_ok()
            {
                let watch_url = if !social_cfg.public_base_url.trim().is_empty() {
                    format!(
                        "{}/watch/{}",
                        social_cfg.public_base_url.trim().trim_end_matches('/'),
                        env.payload.slug
                    )
                } else {
                    format!(
                        "https://ricafort.github.io/LocalPeer/#watch/{}/{}",
                        env.author.to_hex(),
                        first_blob_hex
                    )
                };
                let text = localpeer_bridge::build_announcement_text(
                    &env.payload.title,
                    &watch_url,
                    &env.payload.tags,
                );
                match localpeer_bridge::MastodonAnnouncer::new()
                    .post_status(&social_cfg, &text)
                    .await
                {
                    Ok(rec) => (rec.status_url.or(Some(rec.status_id)), None),
                    Err(e) => (None, Some(e.to_string())),
                }
            } else {
                (None, None)
            };

            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "slug": env.payload.slug,
                    "blob": first_blob_hex,
                    "rendition_count": env.payload.renditions.len(),
                    "has_thumbnail": env.payload.thumbnail_blob.is_some(),
                    "encoder_used": encoder_used,
                    "youtube_mirror_video_id": env.payload.youtube_mirror_video_id,
                    "mirror_uploaded": mirror_uploaded,
                    "mirror_error": mirror_error,
                    "announced_url": announced_url,
                    "announce_error": announce_error,
                })),
            )
                .into_response()
        }
        Err(e) => {
            if let Some(ref extra_720p) = extra_720p_temp {
                cleanup_staged_upload(&state, extra_720p).await;
            }
            (StatusCode::BAD_REQUEST, e.to_string()).into_response()
        }
    }
}

fn clean_title_from_path(path: &StdPath) -> String {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Imported Video");
    let cleaned = stem.replace(['_', '-'], " ");
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "Imported Video".to_string()
    } else {
        trimmed.chars().take(MAX_TITLE_CHARS).collect()
    }
}

fn is_supported_batch_media(path: &StdPath) -> Option<MediaKind> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "mp4" | "mkv" | "webm" | "mov" | "m4v" => Some(MediaKind::Video),
        "flac" | "mp3" | "opus" | "m4a" | "wav" => Some(MediaKind::Audio),
        _ => None,
    }
}

async fn batch_publish_media_files(
    state: &UiState,
    files: Vec<PathBuf>,
    tags: Vec<String>,
    optimize_mode: &str,
) -> (usize, usize) {
    let pipeline = FfmpegMediaPipeline::default();
    let thumb_dir = state.daemon.node().data_dir().join("uploads");
    let mut published = 0usize;
    let mut failed = 0usize;

    for file in files.into_iter().take(100) {
        let Some(kind) = is_supported_batch_media(&file) else {
            continue;
        };
        let title = clean_title_from_path(&file);
        let (media_path, _, opt_temp) = match maybe_optimize_media(state, &file, optimize_mode).await {
            Ok(v) => v,
            Err(_) => (file.clone(), None, None),
        };

        // Best-effort auto-thumbnail extraction via local FFmpeg for video files.
        let thumb_temp = if kind == MediaKind::Video {
            let t_dest = thumb_dir.join(format!("batch-thumb-{}-{published}.jpg", unix_now()));
            pipeline.extract_thumbnail(&media_path, &t_dest).await.ok()
        } else {
            None
        };

        let res = state
            .daemon
            .node()
            .publish_media_full(
                &media_path,
                thumb_temp.as_deref(),
                None,
                title,
                "Imported via LocalPeer Channel Insurance Batch Importer.".to_string(),
                kind,
                None,
                tags.clone(),
                None,
                vec![],
            )
            .await;

        if let Some(ref opt) = opt_temp {
            cleanup_staged_upload(state, opt).await;
        }
        if let Some(ref tp) = thumb_temp {
            cleanup_staged_upload(state, tp).await;
        }

        match res {
            Ok(env) => {
                let _ = state
                    .search
                    .index_creation(env.author, &env.payload, None)
                    .await;
                published += 1;
            }
            Err(_) => failed += 1,
        }
    }
    (published, failed)
}

#[derive(Deserialize)]
struct TakeoutZipBody {
    zip_path: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    optimize_mode: String,
}

/// 100% offline Google Takeout `.zip` archive batch importer (videos + playlists + subscriptions).
async fn api_import_takeout_zip(
    State(state): State<Arc<UiState>>,
    Json(body): Json<TakeoutZipBody>,
) -> impl IntoResponse {
    let zip_path = PathBuf::from(body.zip_path.trim());
    if !zip_path.exists() {
        return (StatusCode::BAD_REQUEST, "Takeout .zip file not found").into_response();
    }
    let stage = state
        .daemon
        .node()
        .data_dir()
        .join("uploads")
        .join(format!("takeout-{}", unix_now()));

    let report = match ZipTakeoutImporter::new()
        .import_takeout_zip(&zip_path, &stage)
        .await
    {
        Ok(r) => r,
        Err(e) => {
            cleanup_staged_upload(&state, &zip_path).await;
            return (StatusCode::BAD_REQUEST, e.to_string()).into_response();
        }
    };

    // Import extracted `subscriptions.csv` if present.
    let subs_csv = stage.join("subscriptions").join("subscriptions.csv");
    if let Ok(csv_bytes) = tokio::fs::read(&subs_csv).await
        && let Ok(parsed) = UniversalSubscriptionImporter::new().import_subscriptions(&csv_bytes)
    {
        let snapshot = {
            let mut guard = state.imported_subs.write().await;
            for item in parsed {
                if !guard
                    .iter()
                    .any(|e| e.external_channel_id == item.external_channel_id)
                {
                    guard.push(item);
                }
            }
            guard.clone()
        };
        let _ = save_imported_subscriptions(state.daemon.node().data_dir(), &snapshot);
    }

    let mut video_files = Vec::new();
    if let Ok(mut rd) = tokio::fs::read_dir(stage.join("videos")).await {
        while let Ok(Some(entry)) = rd.next_entry().await {
            let p = entry.path();
            if p.is_file() {
                video_files.push(p);
            }
        }
    }

    let clean_tags = sanitize_tags(body.tags);
    let (videos_published, failed) =
        batch_publish_media_files(&state, video_files, clean_tags, &body.optimize_mode).await;

    let _ = tokio::fs::remove_dir_all(&stage).await;
    cleanup_staged_upload(&state, &zip_path).await;

    (
        StatusCode::OK,
        Json(serde_json::json!({
            "videos_published": videos_published,
            "playlists_imported": report.playlists_imported,
            "subscriptions_imported": report.subscriptions_imported,
            "failed": failed,
        })),
    )
        .into_response()
}

#[derive(Deserialize)]
struct ImportFolderBody {
    folder_path: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    optimize_mode: String,
}

/// 1-click batch importer scanning a creator's local master video folder into their P2P vault.
async fn api_import_folder(
    State(state): State<Arc<UiState>>,
    Json(body): Json<ImportFolderBody>,
) -> impl IntoResponse {
    let dir = PathBuf::from(body.folder_path.trim());
    if !dir.is_dir() {
        return (StatusCode::BAD_REQUEST, "folder path does not exist or is not a directory")
            .into_response();
    }

    let mut media_files = Vec::new();
    if let Ok(mut rd) = tokio::fs::read_dir(&dir).await {
        while let Ok(Some(entry)) = rd.next_entry().await {
            let p = entry.path();
            if p.is_file() && is_supported_batch_media(&p).is_some() {
                media_files.push(p);
            }
        }
    }
    media_files.sort();
    let total_found = media_files.len();
    let clean_tags = sanitize_tags(body.tags);
    let (videos_published, failed) =
        batch_publish_media_files(&state, media_files, clean_tags, &body.optimize_mode).await;

    (
        StatusCode::OK,
        Json(serde_json::json!({
            "total_found": total_found,
            "videos_published": videos_published,
            "failed": failed,
        })),
    )
        .into_response()
}

/// Exports the channel's checksummed `LP1-...` recovery key (POST-only + CSRF-protected).
async fn api_recovery_export(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    Json(serde_json::json!({
        "channel_id": state.daemon.node().channel_id().to_hex(),
        "recovery_key": state.daemon.node().export_recovery_key(),
    }))
}

#[derive(Deserialize)]
struct RecoveryRestoreBody {
    /// Accepts either a checksummed `LP1-...` recovery key OR a 12+ word recovery passphrase.
    recovery_input: String,
}

/// Restores a channel identity into `<data_dir>/identity.key` (backing up any existing key first).
async fn api_recovery_restore(
    State(state): State<Arc<UiState>>,
    Json(body): Json<RecoveryRestoreBody>,
) -> impl IntoResponse {
    let trimmed = body.recovery_input.trim();
    let restored = if trimmed.to_ascii_uppercase().starts_with("LP1") {
        decode_recovery_key(trimmed)
    } else {
        derive_identity_from_passphrase(trimmed)
    };

    let identity = match restored {
        Ok(id) => id,
        Err(e) => return (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    };

    let data_dir = state.daemon.node().data_dir();
    let key_path = data_dir.join("identity.key");
    if key_path.exists() {
        let backup_path = data_dir.join(format!("identity.key.bak.{}", unix_now()));
        let old_bytes = match tokio::fs::read(&key_path).await {
            Ok(b) => b,
            Err(e) => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("failed to read existing key for backup: {e}"),
                )
                    .into_response();
            }
        };
        if let Err(e) = localpeer_node::atomic_write_file(&backup_path, &old_bytes, true) {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("failed to back up existing key: {e}"),
            )
                .into_response();
        }
    }

    let mut seed = identity.to_seed_bytes();
    let write_res = localpeer_node::atomic_write_file(&key_path, &seed, true);
    seed.fill(0);
    if let Err(e) = write_res {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to write restored key: {e}"),
        )
            .into_response();
    }

    (
        StatusCode::OK,
        Json(serde_json::json!({
            "restored_channel_id": identity.channel_id().to_hex(),
            "message": "Channel identity restored! Restart LocalPeer to activate your restored channel.",
        })),
    )
        .into_response()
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
    #[serde(default)]
    youtube_mirror_video_id: Option<String>,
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
        return (StatusCode::BAD_REQUEST, "description exceeds 256 KiB limit").into_response();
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
        Ok(mut env) => {
            if let Some(raw_yt) = body.youtube_mirror_video_id.as_deref() {
                let normalized = normalize_youtube_video_id(raw_yt);
                if let Ok(updated) = state
                    .daemon
                    .node()
                    .set_creation_youtube_mirror_id(&env.payload.slug, normalized)
                    .await
                {
                    env = updated;
                }
            }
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
    /// When `true`, subscribes locally only without emitting a public `SubscribeEntry` receipt.
    #[serde(default)]
    private_only: bool,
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
            // Emit a signed, Micro-PoW verified public subscription receipt unless viewer chose Private Subscribe.
            let receipt_synced = if !body.private_only && channel != state.daemon.node().channel_id() {
                state
                    .daemon
                    .node()
                    .publish_subscription_receipt(channel, true)
                    .await
                    .map(|(_, synced)| synced)
                    .unwrap_or(false)
            } else {
                false
            };
            let subscriber_count = state
                .daemon
                .node()
                .store()
                .count_subscribers(&channel)
                .unwrap_or(0);
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "channel_id": channel.to_hex(),
                    "records_ingested": summary.records_ingested,
                    "blobs_pinned": summary.blobs_pinned,
                    "private_only": body.private_only,
                    "receipt_synced": receipt_synced,
                    "subscriber_count": subscriber_count,
                })),
            )
                .into_response()
        }
        Err(e) => (StatusCode::BAD_GATEWAY, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct UnsubscribeBody {
    channel_id: String,
    #[serde(default = "default_true")]
    send_receipt: bool,
}

async fn api_unsubscribe(
    State(state): State<Arc<UiState>>,
    Json(body): Json<UnsubscribeBody>,
) -> impl IntoResponse {
    let Ok(channel) = ChannelId::from_hex(body.channel_id.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid channel_id").into_response();
    };
    match state
        .daemon
        .node()
        .unsubscribe_channel(channel, body.send_receipt)
        .await
    {
        Ok(synced) => {
            let subscriber_count = state
                .daemon
                .node()
                .store()
                .count_subscribers(&channel)
                .unwrap_or(0);
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "channel_id": channel.to_hex(),
                    "receipt_synced": synced,
                    "subscriber_count": subscriber_count,
                })),
            )
                .into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

/// Lists active cryptographically verified public subscribers to the local creator's channel.
async fn api_subscribers(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let self_ch = state.daemon.node().channel_id();
    let store = state.daemon.node().store();
    let total = store.count_subscribers(&self_ch).unwrap_or(0);
    let rows = store.list_subscribers(&self_ch, 200).unwrap_or_default();
    let meta_map = build_visual_meta_map(&state).await;
    let peers = state.daemon.node().discovered_peers();

    let mut items = Vec::with_capacity(rows.len());
    for (sub_ch, ts) in rows {
        let hex = sub_ch.to_hex();
        let peer_info = peers.iter().find(|p| p.channel_id == sub_ch);
        let vm = meta_map.get(&sub_ch);
        let handle = vm
            .map(|m| m.handle.clone())
            .or_else(|| peer_info.and_then(|p| p.handle.clone()))
            .unwrap_or_else(|| format!("{}…", &hex[..12]));
        let display_name = peer_info
            .and_then(|p| p.display_name.clone())
            .unwrap_or_else(|| handle.clone());
        let avatar_url = vm.and_then(|m| m.avatar_url.clone()).or_else(|| {
            peer_info
                .and_then(|p| p.avatar_blob)
                .map(|b| format!("/api/thumb/{}/{}", hex, b.to_hex()))
        });
        items.push(serde_json::json!({
            "channel_id": hex,
            "handle": handle,
            "display_name": display_name,
            "avatar_url": avatar_url,
            "online": peer_info.is_some_and(|p| p.online),
            "subscribed_at": ts,
        }));
    }

    Json(serde_json::json!({
        "total_subscribers": total,
        "subscribers": items,
    }))
    .into_response()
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
            let (total, snapshot) = {
                let mut guard = state.imported_subs.write().await;
                for item in parsed {
                    if !guard
                        .iter()
                        .any(|e| e.external_channel_id == item.external_channel_id)
                    {
                        guard.push(item);
                    }
                }
                (guard.len(), guard.clone())
            };
            let _ = save_imported_subscriptions(state.daemon.node().data_dir(), &snapshot);
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "imported": count,
                    "total": total,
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

    if channel != state.daemon.node().channel_id() {
        let _ = state.daemon.node().sync_channel_social(channel).await;
    }

    let meta_map = build_visual_meta_map(&state).await;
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

    let self_ch = state.daemon.node().channel_id();
    let subs: HashSet<ChannelId> = state
        .daemon
        .node()
        .store()
        .list_subscriptions()
        .await
        .unwrap_or_default()
        .into_iter()
        .collect();
    let labeler = HeuristicAdvisoryLabeler;

    let safety_policy = state.daemon.node().load_safety_policy();
    let hide_comments_family =
        safety_policy.family_mode_enabled && safety_policy.family_hide_comments;

    let raw_comments = if hide_comments_family {
        Vec::new()
    } else {
        state
            .daemon
            .node()
            .store()
            .list_comments(&channel, &slug)
            .await
            .unwrap_or_default()
    };
    let mut comments = Vec::with_capacity(raw_comments.len());
    for c in raw_comments {
        let cid = c.payload.comment_id;
        let author_hex = c.author.to_hex();
        let (author_handle, author_avatar_url) = match meta_map.get(&c.author) {
            Some(m) => (m.handle.clone(), m.avatar_url.clone()),
            None => (format!("{}…", &author_hex[..12]), None),
        };
        let is_channel_owner = localpeer_proto::is_channel_owner_comment(&c.author, &channel);
        // Non-ban invariant: direct subscriptions & channel owner ALWAYS bypass heuristic spam filters.
        let advisory_labels: Vec<String> =
            if is_channel_owner || c.author == self_ch || subs.contains(&c.author) {
                vec![]
            } else {
                labeler
                    .classify(cid, &c.payload.body_md)
                    .await
                    .unwrap_or_default()
                    .into_iter()
                    .map(|l| l.label)
                    .collect()
            };
        comments.push(serde_json::json!({
            "comment_id": cid.to_hex(),
            "parent_id": c.payload.parent_id.map(|p| p.to_hex()),
            "author": author_hex,
            "author_handle": author_handle,
            "author_avatar_url": author_avatar_url,
            "is_channel_owner": is_channel_owner,
            "body_md": c.payload.body_md,
            "created_at": c.created_at,
            "pinned": pinned_id == Some(cid),
            "hearted": hearted.contains(&cid),
            "hidden": hidden.contains(&cid),
            "advisory_labels": advisory_labels,
        }));
    }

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
    let mut sponsors: Vec<SponsorDto> = state
        .daemon
        .node()
        .store()
        .active_sponsor_slots(&channel, &slug, now)
        .await
        .unwrap_or_default()
        .iter()
        .map(|s| sponsor_to_dto(s, now))
        .collect();
    // Show video-specific targeted sponsors ahead of catalog-wide fallback banners.
    sponsors.sort_by_key(|s| if s.target_mode == "slugs" { 0u8 } else { 1u8 });

    let payment_links: Vec<PaymentLinkDto> = state
        .daemon
        .node()
        .store()
        .get_channel_profile(&channel)
        .await
        .ok()
        .flatten()
        .map(|p| p.payload.payment_links.iter().map(payment_to_dto).collect())
        .unwrap_or_default();

    let view_stats = state
        .daemon
        .node()
        .store()
        .video_view_stats(&channel, &slug)
        .unwrap_or_default();

    Json(serde_json::json!({
        "likes": likes,
        "dislikes": dislikes,
        "views": view_stats,
        "comments": comments,
        "active_sponsors": if hide_comments_family { Vec::new() } else { sponsors },
        "payment_links": if hide_comments_family { Vec::new() } else { payment_links },
        "is_owner": channel == state.daemon.node().channel_id(),
        "family_mode_enabled": safety_policy.family_mode_enabled,
        "comments_disabled_by_family_mode": hide_comments_family,
    }))
    .into_response()
}

#[derive(Deserialize)]
struct CommentBody {
    creator: String,
    slug: String,
    body_md: String,
    #[serde(default)]
    parent_id: Option<String>,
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
    let parent = match body.parent_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(hex) => match BlobHash::from_hex(hex) {
            Ok(h) => Some(h),
            Err(_) => return (StatusCode::BAD_REQUEST, "invalid parent_id hex").into_response(),
        },
        None => None,
    };

    match state
        .daemon
        .node()
        .post_comment_and_sync_with_parent(channel, body.slug, text, parent)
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

async fn api_inbox(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let self_ch = state.daemon.node().channel_id();
    let meta_map = build_visual_meta_map(&state).await;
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
        let author_handle = meta_map
            .get(&c.author)
            .map(|m| m.handle.clone())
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
        let view_stats = state
            .daemon
            .node()
            .store()
            .video_view_stats(&self_ch, slug)
            .unwrap_or_default();
        let thumb_url = env
            .payload
            .thumbnail_blob
            .map(|tb| format!("/api/thumb/{}/{}", self_ch.to_hex(), tb.to_hex()));
        per_video.push(serde_json::json!({
            "slug": slug,
            "title": env.payload.title,
            "thumbnail_url": thumb_url,
            "byte_len": byte_len,
            "views": view_stats.total_views,
            "direct_p2p_streams": view_stats.direct_p2p_streams,
            "swarm_views": view_stats.swarm_views,
            "web_portal_views": view_stats.web_portal_views,
            "outbound_bytes_seeded": view_stats.outbound_bytes_seeded,
            "likes": likes,
            "dislikes": dislikes,
            "comments": comments,
            "published_at": env.payload.published_at,
        }));
    }

    let ep_addr = state.daemon.node().endpoint_addr();
    let local_addrs: Vec<String> = ep_addr.ip_addrs().map(|a| a.to_string()).collect();
    let relay_urls: Vec<String> = ep_addr.relay_urls().map(|u| u.to_string()).collect();
    let (vault_budget_bytes, auto_pin_enabled) = state.daemon.node().vault_settings();
    let mut lan_mdns = 0usize;
    let mut gossip = 0usize;
    let mut dht = 0usize;
    let mut bootstrap = 0usize;
    let mut other_src = 0usize;
    for p in &peers {
        match p.source.as_str() {
            "lan-mdns" => lan_mdns += 1,
            "gossip" => gossip += 1,
            "dht" => dht += 1,
            "bootstrap" => bootstrap += 1,
            _ => other_src += 1,
        }
    }

    Json(serde_json::json!({
        "summary": summary,
        "online_peer_count": online_peer_count,
        "total_peers_seen": peers.len(),
        "session_blobs_fetched": session_blobs_fetched,
        "session_bytes_fetched": session_bytes_fetched,
        "per_video": per_video,
        "swarm_health": {
            "endpoint_id": ep_addr.id.to_string(),
            "local_addrs": local_addrs,
            "relay_urls": relay_urls,
            "public_discovery": state.daemon.node().is_public_discovery_enabled(),
            "vault_budget_bytes": vault_budget_bytes,
            "auto_pin_enabled": auto_pin_enabled,
            "peers_by_source": {
                "lan_mdns": lan_mdns,
                "gossip": gossip,
                "dht": dht,
                "bootstrap": bootstrap,
                "other": other_src,
            },
        },
    }))
    .into_response()
}

#[derive(Deserialize)]
struct SponsorBody {
    campaign_id: Option<String>,
    sponsor_name: String,
    cta_title: String,
    cta_url: String,
    promo_code: Option<String>,
    /// Targeting scope: `"all"` (entire catalog), `"slugs"` (picked videos), or `"tag"` (videos matching `#topic`).
    target_mode: Option<String>,
    target_slugs: Option<Vec<String>>,
    target_tag: Option<String>,
    /// Campaign duration in days (clamped to `1..=365`, defaults to `30`).
    duration_days: Option<u64>,
    /// When `true` (default), appends standard UTM parameters for brand-side conversion verification.
    append_utm: Option<bool>,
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
    let sponsor_name: String = body.sponsor_name.trim().chars().take(80).collect();
    if sponsor_name.is_empty() {
        return (StatusCode::BAD_REQUEST, "sponsor name is required").into_response();
    }
    let cta_title: String = body.cta_title.trim().chars().take(140).collect();
    if cta_title.is_empty() {
        return (StatusCode::BAD_REQUEST, "offer headline is required").into_response();
    }

    let now = unix_now();
    let self_ch = state.daemon.node().channel_id();
    let existing_slots = state
        .daemon
        .node()
        .store()
        .list_all_sponsor_slots(&self_ch)
        .await
        .unwrap_or_default();

    let campaign_id = body
        .campaign_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(64).collect::<String>())
        .unwrap_or_else(|| {
            // Include a short brand slug alongside the timestamp so two sponsors created
            // back-to-back within the same second never collide on `campaign_id`.
            let slug: String = sponsor_name
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .map(|c| c.to_ascii_lowercase())
                .take(18)
                .collect();
            let ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(now as u128 * 1000);
            format!(
                "camp-{}-{ms}",
                if slug.is_empty() { "sponsor" } else { slug.as_str() }
            )
        });

    // Ensure monotonic `seq` so editing an existing campaign always supersedes prior copies across peers.
    let next_seq = existing_slots
        .iter()
        .find(|s| s.payload.campaign_id == campaign_id)
        .map(|s| s.payload.seq.saturating_add(1).max(now))
        .unwrap_or(now);

    let mode = body
        .target_mode
        .as_deref()
        .unwrap_or("all")
        .trim()
        .to_ascii_lowercase();
    let target = match mode.as_str() {
        "slugs" => {
            let slugs: Vec<String> = body
                .target_slugs
                .unwrap_or_default()
                .into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if slugs.is_empty() {
                return (
                    StatusCode::BAD_REQUEST,
                    "select at least one video when targeting specific videos",
                )
                    .into_response();
            }
            SponsorTarget::Slugs(slugs)
        }
        "tag" => {
            let wanted_tag = body
                .target_tag
                .as_deref()
                .unwrap_or("")
                .trim()
                .trim_start_matches('#')
                .to_ascii_lowercase();
            if wanted_tag.is_empty() {
                return (
                    StatusCode::BAD_REQUEST,
                    "enter a #topic tag to target matching videos",
                )
                    .into_response();
            }
            // Resolve matching slugs locally so existing wire schema (`SponsorTarget::Slugs`) works seamlessly.
            let creations = state
                .daemon
                .node()
                .store()
                .list_creations(&self_ch)
                .await
                .unwrap_or_default();
            let matched: Vec<String> = creations
                .into_iter()
                .filter(|env| {
                    env.payload.tags.iter().any(|t| {
                        t.trim()
                            .trim_start_matches('#')
                            .eq_ignore_ascii_case(&wanted_tag)
                    })
                })
                .map(|env| env.payload.slug)
                .collect();
            if matched.is_empty() {
                return (
                    StatusCode::BAD_REQUEST,
                    format!("no videos in your catalog are tagged #{wanted_tag}"),
                )
                    .into_response();
            }
            SponsorTarget::Slugs(matched)
        }
        _ => SponsorTarget::AllCatalog,
    };

    let duration_days = body.duration_days.unwrap_or(30).clamp(1, 365);
    let final_url = if body.append_utm.unwrap_or(true) {
        append_utm_params(&body.cta_url, &sponsor_name)
    } else {
        body.cta_url.trim().to_string()
    };

    let manifest = SponsorSlotManifest {
        campaign_id,
        target,
        sponsor_name,
        clip_blob: None,
        insert_at_chapter_index: None,
        insert_at_ms: None,
        cta_title,
        cta_url: final_url,
        promo_code: body
            .promo_code
            .map(|c| c.trim().chars().take(40).collect::<String>())
            .filter(|c| !c.is_empty()),
        active_from: now.saturating_sub(5),
        expires_at: now + duration_days * 24 * 3600,
        seq: next_seq,
    };
    match state.daemon.set_sponsor_slot(manifest).await {
        Ok(env) => Json(sponsor_to_dto(&env, now)).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct EndSponsorBody {
    campaign_id: String,
}

/// Cryptographically ends an active sponsor campaign across all peers by publishing an updated
/// manifest with `expires_at = now` and an incremented monotonic `seq`.
async fn api_sponsor_end(
    State(state): State<Arc<UiState>>,
    Json(body): Json<EndSponsorBody>,
) -> impl IntoResponse {
    let cid = body.campaign_id.trim();
    if cid.is_empty() {
        return (StatusCode::BAD_REQUEST, "campaign_id is required").into_response();
    }
    let self_ch = state.daemon.node().channel_id();
    let existing = state
        .daemon
        .node()
        .store()
        .list_all_sponsor_slots(&self_ch)
        .await
        .unwrap_or_default()
        .into_iter()
        .find(|s| s.payload.campaign_id == cid);

    let Some(env) = existing else {
        return (StatusCode::NOT_FOUND, "sponsor campaign not found").into_response();
    };
    let now = unix_now();
    let mut updated = env.payload;
    updated.expires_at = now;
    updated.seq = updated.seq.saturating_add(1).max(now);
    match state.daemon.set_sponsor_slot(updated).await {
        Ok(signed) => Json(sponsor_to_dto(&signed, now)).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

/// Builds a 100%-local Sponsor Media Kit & Local-LLM pitch prompt from the creator's vault.
///
/// Why: Brands verify clicks and conversions directly via UTM links & promo codes (zero viewer
/// spyware, zero click fraud), while the creator's own local LLM (Ollama / MCP) uses this clean
/// inventory snapshot to price sponsorships, match back-catalog topics, and analyze ROI privately.
async fn api_earn_media_kit(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let status = match state.daemon.status().await {
        Ok(s) => s,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };
    let self_ch = status.channel_id;
    let now = unix_now();
    let store = state.daemon.node().store();

    let profile = store.get_channel_profile(&self_ch).await.ok().flatten();
    let display_name = profile
        .as_ref()
        .map(|p| p.payload.display_name.clone())
        .unwrap_or_else(|| status.handle.clone());
    let vanity_domain = profile
        .as_ref()
        .and_then(|p| p.payload.vanity_domain.clone());
    let verified_domain = state
        .verified_domains
        .read()
        .await
        .get(&self_ch)
        .cloned();
    let payment_links_count = profile
        .as_ref()
        .map(|p| p.payload.payment_links.len())
        .unwrap_or(0);

    let creations = store.list_creations(&self_ch).await.unwrap_or_default();
    let mut topic_counts: std::collections::BTreeMap<String, usize> =
        std::collections::BTreeMap::new();
    let mut total_duration_ms: u64 = 0;
    let mut total_likes: u64 = 0;
    let mut total_comments: usize = 0;
    for env in &creations {
        total_duration_ms = total_duration_ms.saturating_add(env.payload.duration_ms.unwrap_or(0));
        for t in &env.payload.tags {
            let norm = t.trim().trim_start_matches('#').to_ascii_lowercase();
            if !norm.is_empty() {
                *topic_counts.entry(norm).or_insert(0) += 1;
            }
        }
        if let Ok((likes, _)) = store.reaction_tally(&self_ch, &env.payload.slug) {
            total_likes = total_likes.saturating_add(likes);
        }
        if let Ok(cmts) = store.list_comments(&self_ch, &env.payload.slug).await {
            total_comments = total_comments.saturating_add(cmts.len());
        }
    }

    let mut top_topics: Vec<(String, usize)> = topic_counts.into_iter().collect();
    top_topics.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    let all_sponsors = store
        .list_all_sponsor_slots(&self_ch)
        .await
        .unwrap_or_default();
    let active_sponsor_count = all_sponsors
        .iter()
        .filter(|s| now >= s.payload.active_from && now < s.payload.expires_at)
        .count();
    let summary = store.channel_analytics_summary(&self_ch).unwrap_or_default();
    let online_peers = state
        .daemon
        .node()
        .discovered_peers()
        .into_iter()
        .filter(|p| p.online)
        .count();

    let topics_md = if top_topics.is_empty() {
        "- General / Uncategorized".to_string()
    } else {
        top_topics
            .iter()
            .take(10)
            .map(|(tag, count)| format!("- `#{tag}` — {count} video(s) available for targeted sponsor slots"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let domain_line = verified_domain
        .as_deref()
        .or(vanity_domain.as_deref())
        .map(|d| format!("- **Verified Domain:** `{d}`\n"))
        .unwrap_or_default();
    let total_minutes = total_duration_ms / 60_000;

    let seeded_out_mb = summary.total_outbound_bytes_seeded as f64 / (1024.0 * 1024.0);
    let markdown = format!(
        "# Sponsor Media Kit — {display_name} ({handle})\n\n\
         {domain_line}\
         - **Channel ID:** `{channel_id}`\n\
         - **Direct Catalog Inventory:** {video_count} videos ({total_minutes} total minutes)\n\
         - **Honest 3-Tier Views:** {total_views} total views (Direct P2P: {direct_p2p} · 30s PoW Swarm: {swarm_views} · Web Portal: {web_views}) · {seeded_out_mb:.1} MB seeded outbound\n\
         - **Verified Public Subscribers:** {total_subscribers} (Ed25519 + BLAKE3 Micro-PoW verified)\n\
         - **Community Engagement:** {total_likes} likes · {total_comments} comments · {online_peers} active swarm peers\n\
         - **Active Sponsor Slots:** {active_sponsor_count} (0% platform cut · hot-swappable across back catalog)\n\
         - **Direct Tip Methods Configured:** {payment_links_count}\n\n\
         ## Targetable `#Topic` Inventory (Available for Multi-Sponsor Bundles)\n\
         {topics_md}\n\n\
         ## How Sponsorship Attribution Works (100% Fraud-Proof & Privacy-First)\n\
         - **Clicks & Conversions:** Verified directly on your brand's analytics/checkout server using your **Unique UTM Link** (`?utm_source=localpeer&utm_medium=creator&utm_campaign=...`) and **Unique Promo Code**.\n\
         - **Zero Ad-Block Loss & Zero Spyware:** Native creator-signed sponsor cards render directly inside LocalPeer without third-party tracking pixels.\n\
         - **Flexible Placement:** Run across the entire back catalog or strictly on targeted `#topic` videos for 7, 30, 90, or 365 days.\n",
        handle = status.handle,
        channel_id = self_ch.to_hex(),
        video_count = creations.len(),
        total_views = summary.total_views,
        direct_p2p = summary.total_direct_p2p_streams,
        swarm_views = summary.total_swarm_views,
        web_views = summary.total_web_portal_views,
        total_subscribers = summary.total_subscribers,
    );

    let llm_prompt = format!(
        "You are my private local sponsorship manager (running on my own GPU — keep all data local).\n\
         Here is my verified LocalPeer channel inventory:\n\n\
         {markdown}\n\
         Tasks:\n\
         1. Suggest 3 realistic sponsor package tiers (Entire Catalog, Single #Topic Bundle, and Cross-Platform YouTube + Twitch + LocalPeer Bundle) using standard niche CPM ranges.\n\
         2. Draft a concise, high-converting 120-word sponsor pitch email I can send to brands in my top #topics.\n\
         3. When I paste a brand's end-of-month UTM + Promo Code conversion CSV later, calculate true ROAS and draft a renewal pitch.\n"
    );

    Json(serde_json::json!({
        "display_name": display_name,
        "handle": status.handle,
        "video_count": creations.len(),
        "total_minutes": total_minutes,
        "total_likes": total_likes,
        "total_comments": total_comments,
        "online_peers": online_peers,
        "active_sponsor_count": active_sponsor_count,
        "total_sponsor_campaigns": all_sponsors.len(),
        "payment_links_count": payment_links_count,
        "vault_bytes": summary.vault_bytes,
        "top_topics": top_topics.into_iter().take(12).map(|(tag, count)| serde_json::json!({ "tag": tag, "count": count })).collect::<Vec<_>>(),
        "markdown": markdown,
        "llm_prompt": llm_prompt,
    }))
    .into_response()
}

/// Lists active local + P2P-discovered live streams along with OBS RTMP/Overlay URLs.
async fn api_live_streams(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let active_session = state.daemon.node().active_live_session().await;
    let rtmp_running = state.rtmp_ingest.lock().await.is_some();
    let gw_base = state.daemon.node().http_gateway_base_url();
    let self_ch = state.daemon.node().channel_id();
    let meta_map = build_visual_meta_map(&state).await;

    let mut streams: Vec<_> = state
        .daemon
        .node()
        .live_streams()
        .into_iter()
        .map(|s| {
            let creator_hex = s.creator.to_hex();
            let handle = meta_map
                .get(&s.creator)
                .map(|m| m.handle.clone())
                .unwrap_or_else(|| format!("{}…", &creator_hex[..12]));
            let title = if active_session
                .as_ref()
                .is_some_and(|a| a.slug == s.stream_slug && s.creator == self_ch)
            {
                active_session
                    .as_ref()
                    .map(|a| a.title.clone())
                    .unwrap_or_else(|| s.stream_slug.clone())
            } else {
                s.stream_slug.replace('-', " ")
            };
            serde_json::json!({
                "creator": creator_hex,
                "creator_handle": handle,
                "stream_slug": s.stream_slug,
                "title": title,
                "latest_seq": s.latest_seq,
                "latest_blob": s.latest_blob.to_hex(),
                "segment_count": s.segment_count,
                "ended": s.ended,
                "updated_at": s.updated_at,
                "is_local": s.creator == self_ch,
            })
        })
        .collect();

    // Include a freshly started local session even before segment 0 arrives so Studio & Viewer see it.
    if let Some(ref sess) = active_session
        && !streams
            .iter()
            .any(|v| v["stream_slug"].as_str() == Some(sess.slug.as_str()))
    {
        let self_hex = self_ch.to_hex();
        let handle = meta_map
            .get(&self_ch)
            .map(|m| m.handle.clone())
            .unwrap_or_else(|| "@creator".to_string());
        streams.insert(
            0,
            serde_json::json!({
                "creator": self_hex,
                "creator_handle": handle,
                "stream_slug": sess.slug,
                "title": sess.title,
                "latest_seq": 0,
                "latest_blob": "",
                "segment_count": sess.segment_count,
                "ended": false,
                "updated_at": sess.started_at,
                "is_local": true,
            }),
        );
    }

    Json(serde_json::json!({
        "active_session": active_session,
        "rtmp_running": rtmp_running,
        "obs_overlay_url": format!("{gw_base}/obs-overlay"),
        "obs_alerts_url": format!("{gw_base}/obs-alerts"),
        "streams": streams,
    }))
}

#[derive(Deserialize)]
struct LiveStartBody {
    title: String,
    #[serde(default)]
    description_md: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    simulcast_rtmp_url: Option<String>,
    #[serde(default)]
    start_rtmp_listener: bool,
}

async fn stop_running_rtmp(state: &UiState) {
    let mut guard = state.rtmp_ingest.lock().await;
    if let Some(mut running) = guard.take() {
        running.watcher.abort();
        running.ingest.stop().await;
    }
}

/// Start a new P2P live stream session and optionally spawn local FFmpeg RTMP ingest (`127.0.0.1:19350`).
async fn api_live_start(
    State(state): State<Arc<UiState>>,
    Json(body): Json<LiveStartBody>,
) -> impl IntoResponse {
    let title = body.title.trim().to_string();
    if title.is_empty() || title.chars().count() > MAX_TITLE_CHARS {
        return (StatusCode::BAD_REQUEST, "stream title must be 1..200 characters").into_response();
    }
    let clean_tags = sanitize_tags(body.tags);
    let simulcast = body
        .simulcast_rtmp_url
        .as_deref()
        .map(str::trim)
        .filter(|u| u.starts_with("rtmp://") || u.starts_with("rtmps://"))
        .map(str::to_string);

    stop_running_rtmp(&state).await;

    let session = match state
        .daemon
        .node()
        .start_live_stream(title, body.description_md, clean_tags, simulcast.clone())
        .await
    {
        Ok(s) => s,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };

    let mut rtmp_started = false;
    let mut rtmp_note = "Ready for OBS RTMP or Browser Go-Live.".to_string();

    if body.start_rtmp_listener {
        let seg_dir = state
            .daemon
            .node()
            .data_dir()
            .join("live-ingest")
            .join(&session.slug);
        let cfg = LiveIngestConfig {
            rtmp_base_url: session.rtmp_server_url.clone(),
            stream_key: session.stream_key.clone(),
            output_dir: seg_dir.clone(),
            segment_secs: 2,
            simulcast_rtmp_url: simulcast,
        };
        match FfmpegLiveIngest::spawn("ffmpeg", &cfg).await {
            Ok(ingest) => {
                // Background watcher reads newly completed 2s CMAF segments from `seg_dir` and
                // publishes each one to `ChunkedBlobLive` + `iroh-gossip` automatically.
                let st_watch = state.clone();
                let slug_watch = session.slug.clone();
                let watcher = tokio::spawn(async move {
                    let mut published_files: HashSet<String> = HashSet::new();
                    let mut next_seq: u64 = 0;
                    loop {
                        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                        let Ok(mut rd) = tokio::fs::read_dir(&seg_dir).await else {
                            continue;
                        };
                        let mut candidates: Vec<(String, PathBuf)> = Vec::new();
                        while let Ok(Some(entry)) = rd.next_entry().await {
                            let p = entry.path();
                            if let Some(name) = p.file_name().and_then(|n| n.to_str())
                                && (name == "init.mp4" || name.ends_with(".m4s"))
                                && !published_files.contains(name)
                            {
                                candidates.push((name.to_string(), p));
                            }
                        }
                        // Ensure `init.mp4` publishes before `seg_000000.m4s`, etc.
                        candidates.sort_by(|a, b| {
                            let a_init = a.0 == "init.mp4";
                            let b_init = b.0 == "init.mp4";
                            b_init.cmp(&a_init).then_with(|| a.0.cmp(&b.0))
                        });
                        for (name, path) in candidates {
                            if let Ok(bytes) = tokio::fs::read(&path).await
                                && !bytes.is_empty()
                            {
                                let _ = st_watch
                                    .daemon
                                    .node()
                                    .publish_live_segment(&slug_watch, next_seq, bytes, 2000, false)
                                    .await;
                                next_seq += 1;
                                published_files.insert(name);
                            }
                        }
                    }
                });
                *state.rtmp_ingest.lock().await = Some(RunningRtmpIngest { ingest, watcher });
                rtmp_started = true;
                rtmp_note = format!(
                    "OBS RTMP listener active on {}/{}",
                    session.rtmp_server_url, session.stream_key
                );
            }
            Err(e) => {
                rtmp_note = format!(
                    "FFmpeg RTMP listener unavailable ({e}); Browser Go-Live is still ready!"
                );
            }
        }
    }

    let gw_base = state.daemon.node().http_gateway_base_url();
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "session": session,
            "rtmp_started": rtmp_started,
            "rtmp_note": rtmp_note,
            "obs_overlay_url": format!("{gw_base}/obs-overlay"),
        })),
    )
        .into_response()
}

#[derive(Deserialize)]
struct LiveIngestQuery {
    slug: String,
    #[serde(default)]
    seq: u64,
    #[serde(default = "default_seg_ms")]
    duration_ms: u32,
}

fn default_seg_ms() -> u32 {
    2000
}

/// Ingest a live media segment directly (used by Browser `MediaRecorder` Go-Live and offline tests).
async fn api_live_ingest_segment(
    State(state): State<Arc<UiState>>,
    Query(q): Query<LiveIngestQuery>,
    body: axum::body::Bytes,
) -> impl IntoResponse {
    if body.is_empty() || body.len() > 16 * 1024 * 1024 {
        return (StatusCode::BAD_REQUEST, "segment must be 1 byte .. 16 MiB").into_response();
    }
    match state
        .daemon
        .node()
        .publish_live_segment(q.slug.trim(), q.seq, body.to_vec(), q.duration_ms, false)
        .await
    {
        Ok(env) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "stream_slug": env.payload.stream_slug,
                "segment_seq": env.payload.segment_seq,
                "segment_blob": env.payload.segment_blob.to_hex(),
            })),
        )
            .into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct LiveEndBody {
    #[serde(default)]
    slug: String,
}

/// Stop active RTMP ingest and finalize the live stream into a permanent BLAKE3 VOD replay.
async fn api_live_end(
    State(state): State<Arc<UiState>>,
    Json(body): Json<LiveEndBody>,
) -> impl IntoResponse {
    stop_running_rtmp(&state).await;
    match state.daemon.node().end_live_stream(body.slug.trim()).await {
        Ok(Some(env)) => {
            let _ = state
                .search
                .index_creation(env.author, &env.payload, None)
                .await;
            let blob = env
                .payload
                .renditions
                .first()
                .map(|r| r.blob.to_hex())
                .unwrap_or_default();
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "ended": true,
                    "vod_slug": env.payload.slug,
                    "vod_blob": blob,
                    "vod_title": env.payload.title,
                })),
            )
                .into_response()
        }
        Ok(None) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "ended": true,
                "vod_slug": null,
                "vod_blob": null,
            })),
        )
            .into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

/// Returns ordered live segments and verified creator-countersigned SuperChat boosts for a stream.
async fn api_live_segments(
    State(state): State<Arc<UiState>>,
    Path((creator_hex, slug)): Path<(String, String)>,
) -> impl IntoResponse {
    let Ok(creator) = ChannelId::from_hex(creator_hex.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid creator hex").into_response();
    };
    let (segments, ended) = state
        .daemon
        .node()
        .live_stream_segments(&creator, &slug)
        .unwrap_or_else(|| (vec![], false));

    let encoded_slug: String = slug
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect();

    let seg_dtos: Vec<_> = segments
        .into_iter()
        .map(|(seq, blob)| {
            let hex = blob.to_hex();
            serde_json::json!({
                "seq": seq,
                "blob": hex,
                "url": format!("/api/live/segment/{creator_hex}/{hex}?slug={encoded_slug}&seq={seq}"),
            })
        })
        .collect();

    let boosts: Vec<_> = state
        .daemon
        .node()
        .store()
        .list_boosts(&creator, &slug, 50)
        .unwrap_or_default()
        .into_iter()
        .map(|b| {
            let tier = classify_superchat_tier(&b.display_amount);
            serde_json::json!({
                "sender": b.sender.to_hex(),
                "message": b.message,
                "display_amount": b.display_amount,
                "payment_rail": b.payment_rail,
                "tier": tier,
                "verified_at": b.verified_at,
            })
        })
        .collect();

    let online_viewers = state
        .daemon
        .node()
        .discovered_peers()
        .iter()
        .filter(|p| p.online)
        .count()
        + 1;
    let payment_links: Vec<PaymentLinkDto> = state
        .daemon
        .node()
        .store()
        .get_channel_profile(&creator)
        .await
        .ok()
        .flatten()
        .map(|p| p.payload.payment_links.iter().map(payment_to_dto).collect())
        .unwrap_or_default();

    let mesh_seeders = state
        .daemon
        .node()
        .live_mesh_seeder_count(&creator, &slug);

    Json(serde_json::json!({
        "creator": creator_hex,
        "slug": slug,
        "ended": ended,
        "online_viewers": online_viewers,
        "mesh_seeders": mesh_seeders,
        "payment_links": payment_links,
        "segments": seg_dtos,
        "boosts": boosts,
    }))
    .into_response()
}

/// Map a human-readable donation amount (e.g. `"$25.00"`, `"5,000 sats"`, `"€10"`) to a clean-room
/// color tier (`"amber"` high, `"emerald"` mid, `"cyan"` standard) for Live Chat & OBS alerts.
fn classify_superchat_tier(display_amount: &str) -> &'static str {
    let lower = display_amount.to_ascii_lowercase();
    let numeric_str: String = lower
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let val = numeric_str.parse::<f64>().unwrap_or(0.0);
    if lower.contains("sat") {
        if val >= 20_000.0 {
            "amber"
        } else if val >= 5_000.0 {
            "emerald"
        } else {
            "cyan"
        }
    } else if val >= 20.0 {
        "amber"
    } else if val >= 5.0 {
        "emerald"
    } else {
        "cyan"
    }
}

async fn api_live_webhooks_get(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let configured = state
        .daemon
        .node()
        .store()
        .get_setting("live_webhook_token")
        .ok()
        .flatten()
        .is_some_and(|s| !s.trim().is_empty());
    Json(serde_json::json!({
        "configured": configured,
        "kofi_path": "/api/webhooks/kofi",
        "stripe_path": "/api/webhooks/stripe",
    }))
}

#[derive(Deserialize)]
struct SaveWebhookConfigBody {
    #[serde(default)]
    token: Option<String>,
    #[serde(default)]
    generate_random: bool,
}

async fn api_live_webhooks_save(
    State(state): State<Arc<UiState>>,
    Json(body): Json<SaveWebhookConfigBody>,
) -> impl IntoResponse {
    let token = if body.generate_random {
        let rand = localpeer_node::iroh_secret_key_random();
        let mut hex = String::with_capacity(32);
        for b in &rand[..16] {
            use std::fmt::Write;
            let _ = write!(&mut hex, "{b:02x}");
        }
        format!("lp_wh_{hex}")
    } else {
        body.token.unwrap_or_default().trim().to_string()
    };
    if token.len() < 8 {
        return (
            StatusCode::BAD_REQUEST,
            "webhook secret token must be at least 8 characters (or set generate_random: true)",
        )
            .into_response();
    }
    if let Err(e) = state
        .daemon
        .node()
        .store()
        .set_setting("live_webhook_token", &token)
    {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    Json(serde_json::json!({
        "configured": true,
        "token": token,
        "kofi_path": "/api/webhooks/kofi",
        "stripe_path": "/api/webhooks/stripe",
    }))
    .into_response()
}

fn verify_stored_webhook_token(state: &UiState, supplied: &str) -> bool {
    let Ok(Some(expected)) = state
        .daemon
        .node()
        .store()
        .get_setting("live_webhook_token")
    else {
        return false;
    };
    !expected.trim().is_empty() && expected.trim() == supplied.trim()
}

#[derive(Deserialize)]
struct KofiWebhookBody {
    verification_token: String,
    #[serde(default)]
    from_name: String,
    #[serde(default)]
    message: String,
    #[serde(default)]
    amount: String,
    #[serde(default = "default_usd")]
    currency: String,
    #[serde(default)]
    slug: Option<String>,
}

fn default_usd() -> String {
    "USD".to_string()
}

/// Hands-free Ko-fi donation webhook receiver: verifies the creator's secret `verification_token`,
/// countersigns an Ed25519 `SignedBoost`, persists it in SQLite, and pops the OBS SuperChat alert.
async fn api_webhook_kofi(
    State(state): State<Arc<UiState>>,
    Json(body): Json<KofiWebhookBody>,
) -> impl IntoResponse {
    if !verify_stored_webhook_token(&state, &body.verification_token) {
        return (StatusCode::UNAUTHORIZED, "invalid Ko-fi verification_token").into_response();
    }
    let slug = match body.slug.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => s.to_string(),
        None => state
            .daemon
            .node()
            .active_live_session()
            .await
            .map(|s| s.slug)
            .unwrap_or_else(|| "live-channel".to_string()),
    };
    let display_amount = format!("{} {}", body.amount.trim(), body.currency.trim())
        .trim()
        .to_string();
    let display_amount = if display_amount.is_empty() {
        "$5.00".to_string()
    } else {
        display_amount
    };
    let clean_msg = if body.from_name.trim().is_empty() {
        body.message.trim().to_string()
    } else if body.message.trim().is_empty() {
        format!("{} sent a Ko-fi support tip!", body.from_name.trim())
    } else {
        format!("{}: {}", body.from_name.trim(), body.message.trim())
    };
    let sender = state.daemon.node().channel_id();
    match state
        .daemon
        .node()
        .issue_superchat_boost(
            slug.clone(),
            sender,
            clean_msg.chars().take(400).collect(),
            display_amount.chars().take(40).collect(),
            "kofi".to_string(),
        )
        .await
    {
        Ok(boost) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "slug": slug,
                "receipt_hash": boost.receipt_hash.to_hex(),
                "display_amount": boost.display_amount,
                "tier": classify_superchat_tier(&boost.display_amount),
            })),
        )
            .into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct StripeWebhookBody {
    webhook_token: String,
    #[serde(default)]
    sender_name: String,
    #[serde(default)]
    message: String,
    display_amount: String,
    #[serde(default = "default_stripe_rail")]
    payment_rail: String,
    #[serde(default)]
    slug: Option<String>,
}

fn default_stripe_rail() -> String {
    "stripe".to_string()
}

/// Hands-free Stripe / BTCPay / custom donation webhook receiver: verifies `webhook_token`,
/// countersigns an Ed25519 `SignedBoost`, and fires the live Chat & OBS SuperChat alert.
async fn api_webhook_stripe(
    State(state): State<Arc<UiState>>,
    Json(body): Json<StripeWebhookBody>,
) -> impl IntoResponse {
    if !verify_stored_webhook_token(&state, &body.webhook_token) {
        return (StatusCode::UNAUTHORIZED, "invalid webhook_token").into_response();
    }
    let slug = match body.slug.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => s.to_string(),
        None => state
            .daemon
            .node()
            .active_live_session()
            .await
            .map(|s| s.slug)
            .unwrap_or_else(|| "live-channel".to_string()),
    };
    let msg = if body.sender_name.trim().is_empty() {
        body.message.trim().to_string()
    } else {
        format!("{}: {}", body.sender_name.trim(), body.message.trim())
    };
    let sender = state.daemon.node().channel_id();
    match state
        .daemon
        .node()
        .issue_superchat_boost(
            slug.clone(),
            sender,
            msg.chars().take(400).collect(),
            body.display_amount.trim().chars().take(40).collect(),
            body.payment_rail.trim().chars().take(24).collect(),
        )
        .await
    {
        Ok(boost) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "slug": slug,
                "receipt_hash": boost.receipt_hash.to_hex(),
                "display_amount": boost.display_amount,
                "tier": classify_superchat_tier(&boost.display_amount),
            })),
        )
            .into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct LiveSegmentQuery {
    #[serde(default)]
    slug: String,
    #[serde(default)]
    seq: u64,
}

/// Serves a single verified 2-second live segment via peer-tree viewer re-seeding
/// (prefers sibling viewers already caching the segment over QUIC, falls back to broadcaster,
/// verifies BLAKE3 integrity, and re-seeds to downstream viewers).
async fn api_live_segment_bytes(
    State(state): State<Arc<UiState>>,
    Path((creator_hex, blob_hex)): Path<(String, String)>,
    Query(q): Query<LiveSegmentQuery>,
) -> impl IntoResponse {
    let Ok(creator) = ChannelId::from_hex(creator_hex.trim()) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let Ok(blob) = BlobHash::from_hex(blob_hex.trim()) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    match state
        .daemon
        .node()
        .fetch_live_segment_mesh(creator, q.slug.trim(), q.seq, blob, 16 * 1024 * 1024)
        .await
    {
        Ok(bytes) => {
            let content_type = if bytes.starts_with(b"\x1A\x45\xDF\xA3") {
                "video/webm"
            } else {
                "video/mp4"
            };
            let mut resp = Response::new(Body::from(bytes));
            resp.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static(content_type),
            );
            resp
        }
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

#[derive(Deserialize)]
struct LiveBoostBody {
    slug: String,
    message: String,
    display_amount: String,
    #[serde(default = "default_payment_rail")]
    payment_rail: String,
}

fn default_payment_rail() -> String {
    "bolt12".to_string()
}

/// Creator-verified SuperChat boost endpoint — countersigns `SignedBoost` with the creator's key,
/// stores it in SQLite, and fires the live `/obs-alerts` SSE + `/obs-overlay` OBS Browser Source.
async fn api_live_boost(
    State(state): State<Arc<UiState>>,
    Json(body): Json<LiveBoostBody>,
) -> impl IntoResponse {
    let slug = body.slug.trim();
    let msg = body.message.trim();
    let amount = body.display_amount.trim();
    if slug.is_empty() || msg.is_empty() || msg.len() > 500 || amount.is_empty() || amount.len() > 40
    {
        return (StatusCode::BAD_REQUEST, "invalid SuperChat slug, amount, or message")
            .into_response();
    }
    let sender = state.daemon.node().channel_id();
    match state
        .daemon
        .node()
        .issue_superchat_boost(
            slug.to_string(),
            sender,
            msg.to_string(),
            amount.to_string(),
            body.payment_rail.trim().chars().take(24).collect(),
        )
        .await
    {
        Ok(boost) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "receipt_hash": boost.receipt_hash.to_hex(),
                "display_amount": boost.display_amount,
                "payment_rail": boost.payment_rail,
                "verified_at": boost.verified_at,
            })),
        )
            .into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

/// Reports local on-device Whisper availability (`SPEC.md` §8.4 — zero cloud AI endpoints).
async fn api_ai_status(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let models_dir = state.daemon.node().data_dir().join("models");
    let status = probe_local_whisper(&models_dir).await;
    Json(status)
}

#[derive(Deserialize)]
struct SuggestChaptersBody {
    vtt_text: String,
}

/// Suggests timestamped chapters from a WebVTT transcript 100% locally & offline.
async fn api_ai_suggest_chapters(Json(body): Json<SuggestChaptersBody>) -> impl IntoResponse {
    if body.vtt_text.len() > MAX_CAPTION_BYTES {
        return (StatusCode::PAYLOAD_TOO_LARGE, "VTT exceeds 2 MiB limit").into_response();
    }
    let suggester = HeuristicChapterSuggester;
    match suggester.suggest_chapters(&body.vtt_text).await {
        Ok(chapters) => {
            let chapters_text = format_chapters_text(&chapters);
            let transcript = extract_plain_transcript(&body.vtt_text);
            let dtos: Vec<ChapterDto> = chapters
                .into_iter()
                .map(|c| ChapterDto {
                    start_ms: c.start_ms,
                    end_ms: c.end_ms,
                    title: c.title,
                })
                .collect();
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "chapters": dtos,
                    "chapters_text": chapters_text,
                    "transcript_words": transcript.split_whitespace().count(),
                })),
            )
                .into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct AutoCaptionBody {
    file_path: String,
    #[serde(default)]
    language: Option<String>,
}

/// Runs 100% on-device Whisper speech-to-text on a local media file, saves the `.vtt` into
/// staging, and auto-suggests chapters via `HeuristicChapterSuggester`.
async fn api_ai_auto_caption(
    State(state): State<Arc<UiState>>,
    Json(body): Json<AutoCaptionBody>,
) -> impl IntoResponse {
    let media_path = PathBuf::from(body.file_path.trim());
    if !media_path.is_file() {
        return (StatusCode::BAD_REQUEST, "media file not found").into_response();
    }

    let models_dir = state.daemon.node().data_dir().join("models");
    let status = probe_local_whisper(&models_dir).await;
    if !status.available {
        return (
            StatusCode::PRECONDITION_FAILED,
            format!(
                "Local Whisper not detected yet. Install whisper.cpp (`whisper-cli`) and drop a free GGML model (e.g. ggml-base.en.bin) into: {}",
                status.models_dir
            ),
        )
            .into_response();
    }

    let vtt_text = if status.backend == "whisper-cli"
        && let Some(ref model_path) = status.model_path
    {
        let captioner = WhisperCliCaptionGenerator::new("whisper-cli", model_path);
        match captioner
            .generate_vtt(&media_path, body.language.as_deref())
            .await
        {
            Ok(v) => v,
            Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
        }
    } else {
        // Fallback: local Python `whisper` CLI (100% on-device).
        let out_dir = state.daemon.node().data_dir().join("uploads");
        let _ = tokio::fs::create_dir_all(&out_dir).await;
        let mut cmd = tokio::process::Command::new("whisper");
        cmd.kill_on_drop(true)
            .args(["--output_format", "vtt", "--output_dir"])
            .arg(&out_dir);
        if let Some(ref lang) = body.language {
            let trimmed_lang = lang.trim();
            if !trimmed_lang.is_empty()
                && !trimmed_lang.starts_with('-')
                && trimmed_lang.len() <= 16
                && trimmed_lang
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
            {
                cmd.args(["--language", trimmed_lang]);
            }
        }
        // `--` terminates option parsing so filenames starting with `-` cannot inject CLI flags.
        cmd.arg("--").arg(&media_path);
        match cmd.output().await {
            Ok(o) if o.status.success() => {
                let stem = media_path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("audio");
                let generated = out_dir.join(format!("{stem}.vtt"));
                match tokio::fs::read_to_string(&generated).await {
                    Ok(t) => {
                        let _ = tokio::fs::remove_file(&generated).await;
                        t
                    }
                    Err(e) => {
                        return (StatusCode::INTERNAL_SERVER_ERROR, format!("read vtt: {e}"))
                            .into_response();
                    }
                }
            }
            Ok(o) => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    String::from_utf8_lossy(&o.stderr).into_owned(),
                )
                    .into_response();
            }
            Err(e) => {
                return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
            }
        }
    };

    let uploads_dir = state.daemon.node().data_dir().join("uploads");
    let _ = tokio::fs::create_dir_all(&uploads_dir).await;
    let vtt_dest = uploads_dir.join(format!("{}-whisper.vtt", unix_now()));
    if let Err(e) = tokio::fs::write(&vtt_dest, &vtt_text).await {
        return (StatusCode::INTERNAL_SERVER_ERROR, format!("save vtt: {e}")).into_response();
    }
    let abs_vtt = std::path::absolute(&vtt_dest).unwrap_or(vtt_dest);

    let chapters = HeuristicChapterSuggester
        .suggest_chapters(&vtt_text)
        .await
        .unwrap_or_default();
    let chapters_text = format_chapters_text(&chapters);

    (
        StatusCode::OK,
        Json(serde_json::json!({
            "vtt_path": abs_vtt.to_string_lossy(),
            "vtt_text": vtt_text,
            "chapters_text": chapters_text,
            "chapter_count": chapters.len(),
        })),
    )
        .into_response()
}

/// Lists all local playlists with their resolved playable `CreationDto` episode items.
async fn api_list_playlists(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let known = collect_all_known_creations(&state).await;
    let raw = state
        .daemon
        .node()
        .store()
        .list_playlists()
        .unwrap_or_default();
    let playlists: Vec<_> = raw
        .into_iter()
        .map(|p| {
            let items: Vec<CreationDto> = p
                .items
                .into_iter()
                .filter_map(|(ch, slug)| known.get(&(ch.to_hex(), slug)).cloned())
                .collect();
            serde_json::json!({
                "playlist_id": p.playlist_id,
                "owner": p.owner_id.to_hex(),
                "title": p.title,
                "description": p.description,
                "created_at": p.created_at,
                "updated_at": p.updated_at,
                "items": items,
            })
        })
        .collect();
    Json(serde_json::json!({ "playlists": playlists }))
}

#[derive(Deserialize)]
struct CreatePlaylistBody {
    title: String,
    #[serde(default)]
    description: String,
}

async fn api_create_playlist(
    State(state): State<Arc<UiState>>,
    Json(body): Json<CreatePlaylistBody>,
) -> impl IntoResponse {
    let title = body.title.trim();
    if title.is_empty() || title.chars().count() > 100 {
        return (StatusCode::BAD_REQUEST, "playlist title must be 1..100 characters").into_response();
    }
    let now = unix_now();
    let rand = localpeer_node::iroh_secret_key_random();
    let pid = format!("pl-{now}-{:02x}{:02x}{:02x}", rand[0], rand[1], rand[2]);
    let owner = state.daemon.node().channel_id();
    match state
        .daemon
        .node()
        .store()
        .create_playlist(&pid, &owner, title, body.description.trim(), now)
    {
        Ok(pl) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "playlist_id": pl.playlist_id,
                "title": pl.title,
            })),
        )
            .into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct PlaylistItemBody {
    playlist_id: String,
    creator: String,
    slug: String,
}

async fn api_add_playlist_item(
    State(state): State<Arc<UiState>>,
    Json(body): Json<PlaylistItemBody>,
) -> impl IntoResponse {
    let Ok(creator) = ChannelId::from_hex(body.creator.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid creator hex").into_response();
    };
    match state.daemon.node().store().add_playlist_item(
        body.playlist_id.trim(),
        &creator,
        body.slug.trim(),
        unix_now(),
    ) {
        Ok(()) => StatusCode::OK.into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

async fn api_remove_playlist_item(
    State(state): State<Arc<UiState>>,
    Json(body): Json<PlaylistItemBody>,
) -> impl IntoResponse {
    let Ok(creator) = ChannelId::from_hex(body.creator.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid creator hex").into_response();
    };
    match state.daemon.node().store().remove_playlist_item(
        body.playlist_id.trim(),
        &creator,
        body.slug.trim(),
        unix_now(),
    ) {
        Ok(()) => StatusCode::OK.into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct DeletePlaylistBody {
    playlist_id: String,
}

async fn api_delete_playlist(
    State(state): State<Arc<UiState>>,
    Json(body): Json<DeletePlaylistBody>,
) -> impl IntoResponse {
    match state
        .daemon
        .node()
        .store()
        .delete_playlist(body.playlist_id.trim())
    {
        Ok(deleted) => (StatusCode::OK, Json(serde_json::json!({ "deleted": deleted })))
            .into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

/// Lists this creator's configured membership tiers plus issued & held `MembershipPass`es.
async fn api_memberships(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let self_ch = state.daemon.node().channel_id();
    let tiers: Vec<_> = state
        .daemon
        .node()
        .store()
        .list_membership_tiers(&self_ch)
        .unwrap_or_default()
        .into_iter()
        .map(|(tier_id, created_at)| serde_json::json!({ "tier_id": tier_id, "created_at": created_at }))
        .collect();
    let now = unix_now();
    let passes: Vec<_> = state
        .daemon
        .node()
        .store()
        .list_membership_passes()
        .unwrap_or_default()
        .into_iter()
        .map(|env| {
            let p = env.payload;
            serde_json::json!({
                "creator": p.creator.to_hex(),
                "member": p.member.to_hex(),
                "tier_id": p.tier_id,
                "valid_until": p.valid_until,
                "active": p.is_active_at(now),
                "is_issued_by_me": p.creator == self_ch,
                "is_held_by_me": p.member == self_ch,
            })
        })
        .collect();
    Json(serde_json::json!({
        "my_channel_id": self_ch.to_hex(),
        "tiers": tiers,
        "passes": passes,
    }))
}

#[derive(Deserialize)]
struct IssuePassBody {
    member_channel_id: String,
    #[serde(default = "default_tier_id")]
    tier_id: String,
    #[serde(default = "default_valid_days")]
    valid_days: u64,
}

fn default_tier_id() -> String {
    "supporter".to_string()
}

fn default_valid_days() -> u64 {
    30
}

async fn api_issue_membership_pass(
    State(state): State<Arc<UiState>>,
    Json(body): Json<IssuePassBody>,
) -> impl IntoResponse {
    let Ok(member) = ChannelId::from_hex(body.member_channel_id.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid supporter 64-hex ChannelId").into_response();
    };
    match state
        .daemon
        .node()
        .issue_member_pass_token(member, body.tier_id.trim(), body.valid_days)
    {
        Ok((env, token)) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "tier_id": env.payload.tier_id,
                "member": env.payload.member.to_hex(),
                "valid_until": env.payload.valid_until,
                "pass_token": token,
            })),
        )
            .into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct ImportPassBody {
    pass_token: String,
}

async fn api_import_membership_pass(
    State(state): State<Arc<UiState>>,
    Json(body): Json<ImportPassBody>,
) -> impl IntoResponse {
    match state
        .daemon
        .node()
        .import_member_pass_token(body.pass_token.trim())
    {
        Ok(env) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "creator": env.payload.creator.to_hex(),
                "tier_id": env.payload.tier_id,
                "valid_until": env.payload.valid_until,
            })),
        )
            .into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

/// Sniff a safe media MIME type from decrypted member-only bytes so audio/WebM/Ogg files
/// stream accurately instead of always claiming `video/mp4` (`W3-P0-7`).
fn sniff_member_media_mime(bytes: &[u8]) -> &'static str {
    if bytes.len() >= 8
        && (&bytes[4..8] == b"ftyp" || &bytes[4..8] == b"styp" || &bytes[4..8] == b"moof")
    {
        return "video/mp4";
    }
    if bytes.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return "video/webm";
    }
    if bytes.starts_with(b"OggS") {
        return "video/ogg";
    }
    if bytes.starts_with(b"fLaC") {
        return "audio/flac";
    }
    if bytes.starts_with(b"ID3") || (bytes.len() >= 2 && bytes[0] == 0xFF && (bytes[1] & 0xE0) == 0xE0)
    {
        return "audio/mpeg";
    }
    "video/mp4"
}

/// Decrypts an `XChaCha20-Poly1305` members-only blob locally and streams it with HTTP `206`
/// byte-range support so `<video>` seeks smoothly (0% platform cut, zero cloud DRM servers).
async fn api_member_stream(
    State(state): State<Arc<UiState>>,
    Path((creator_hex, blob_hex, tier_id)): Path<(String, String, String)>,
    headers: axum::http::HeaderMap,
) -> impl IntoResponse {
    let Ok(creator) = ChannelId::from_hex(creator_hex.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid creator hex").into_response();
    };
    let Ok(blob) = BlobHash::from_hex(blob_hex.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid blob hex").into_response();
    };
    let plaintext = match state
        .daemon
        .node()
        .read_decrypted_member_blob(creator, blob, tier_id.trim())
        .await
    {
        Ok(bytes) => bytes,
        Err(e) => return (StatusCode::FORBIDDEN, e.to_string()).into_response(),
    };

    let content_type = sniff_member_media_mime(&plaintext);
    let total = plaintext.len();
    if total == 0 {
        return Response::builder()
            .status(StatusCode::OK)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CONTENT_LENGTH, "0")
            .body(Body::empty())
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    }

    // Parse optional `Range: bytes=start-end` header for smooth seeking inside decrypted videos.
    if let Some(raw_range) = headers.get(header::RANGE).and_then(|v| v.to_str().ok())
        && let Some(spec) = raw_range.trim().strip_prefix("bytes=")
        && let Some((raw_s, raw_e)) = spec.split(',').next().and_then(|f| f.trim().split_once('-'))
        && let Ok(start) = raw_s.parse::<usize>()
        && start < total
    {
        let end = if raw_e.is_empty() {
            total - 1
        } else {
            raw_e.parse::<usize>().unwrap_or(total - 1).min(total - 1)
        };
        if end >= start {
            let slice = plaintext[start..=end].to_vec();
            return Response::builder()
                .status(StatusCode::PARTIAL_CONTENT)
                .header(header::ACCEPT_RANGES, "bytes")
                .header(header::CONTENT_TYPE, content_type)
                .header(header::CONTENT_LENGTH, slice.len().to_string())
                .header(
                    header::CONTENT_RANGE,
                    format!("bytes {start}-{end}/{total}"),
                )
                .body(Body::from(slice))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
        }
    }

    Response::builder()
        .status(StatusCode::OK)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CONTENT_LENGTH, total.to_string())
        .body(Body::from(plaintext))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

#[derive(Deserialize)]
struct PollRssBody {
    /// Optional explicit feed URLs (used for 100% offline testing against `mock-youtube` or
    /// custom RSS feeds; when empty, polls all imported subscriptions' public Atom feeds).
    #[serde(default)]
    feed_urls: Vec<String>,
}

/// Polls public unauthenticated Atom XML feeds (zero cookies, zero Google login) and upgrades
/// any video mirrored on LocalPeer into a direct native P2P watch link.
async fn api_poll_subscriptions_rss(
    State(state): State<Arc<UiState>>,
    Json(body): Json<PollRssBody>,
) -> impl IntoResponse {
    let urls: Vec<(String, String)> = if !body.feed_urls.is_empty() {
        body.feed_urls
            .into_iter()
            .filter(|u| is_safe_external_url(u))
            .take(25)
            .map(|u| ("RSS Feed".to_string(), u))
            .collect()
    } else {
        state
            .imported_subs
            .read()
            .await
            .iter()
            .filter_map(|s| {
                let url = s.feed_url.clone()?;
                if is_safe_external_url(&url) {
                    Some((s.title.clone(), url))
                } else {
                    None
                }
            })
            .take(25)
            .collect()
    };

    let known = collect_all_known_creations(&state).await;
    let poller = UnauthenticatedAtomPoller::new();
    let mut feed_items = Vec::new();
    let mut errors = 0usize;

    for (ch_title, url) in &urls {
        match tokio::time::timeout(
            std::time::Duration::from_secs(5),
            poller.poll_atom_feed(url),
        )
        .await
        {
            Ok(Ok(items)) => {
                for item in items.into_iter().take(10) {
                    let native_match = known.values().find(|c| {
                        c.youtube_mirror_video_id
                            .as_deref()
                            .is_some_and(|m| m.eq_ignore_ascii_case(&item.video_id))
                    });
                    feed_items.push(serde_json::json!({
                        "video_id": item.video_id,
                        "channel_id": item.channel_id,
                        "channel_title": ch_title,
                        "title": item.title,
                        "watch_url": item.watch_url,
                        "published_rfc3339": item.published_rfc3339,
                        "native_p2p_match": native_match.map(|c| serde_json::json!({
                            "creator": c.creator,
                            "creator_handle": c.creator_handle,
                            "blob": c.blob,
                            "slug": c.slug,
                            "watch_target": format!("{}/{}", c.creator, c.blob),
                        })),
                    }));
                }
            }
            _ => errors += 1,
        }
    }

    feed_items.sort_by(|a, b| {
        b["published_rfc3339"]
            .as_str()
            .unwrap_or("")
            .cmp(a["published_rfc3339"].as_str().unwrap_or(""))
    });

    Json(serde_json::json!({
        "feeds_polled": urls.len(),
        "errors": errors,
        "items": feed_items,
    }))
}

/// Returns `true` if per-user OS login auto-start (`--background`) is currently enabled.
pub fn is_autostart_enabled() -> bool {
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("reg")
            .args([
                "query",
                r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
                "/v",
                "LocalPeer",
            ])
            .output()
            .is_ok_and(|o| o.status.success())
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var("HOME")
            .ok()
            .is_some_and(|h| PathBuf::from(h).join("Library/LaunchAgents/io.localpeer.agent.plist").exists())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::env::var("HOME")
            .ok()
            .is_some_and(|h| PathBuf::from(h).join(".config/autostart/localpeer.desktop").exists())
    }
}

/// Enables or disables per-user OS login auto-start (`LocalPeer --background`, zero admin rights).
pub fn set_autostart_enabled(enabled: bool) -> Result<(), String> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("resolve current executable: {e}"))?
        .to_string_lossy()
        .to_string();

    #[cfg(target_os = "windows")]
    {
        let out = if enabled {
            let cmd = format!("\"{exe}\" --background");
            std::process::Command::new("reg")
                .args([
                    "add",
                    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
                    "/v",
                    "LocalPeer",
                    "/t",
                    "REG_SZ",
                    "/d",
                    &cmd,
                    "/f",
                ])
                .output()
        } else {
            std::process::Command::new("reg")
                .args([
                    "delete",
                    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
                    "/v",
                    "LocalPeer",
                    "/f",
                ])
                .output()
        };
        match out {
            Ok(o) if o.status.success() || !enabled => Ok(()),
            Ok(o) => Err(String::from_utf8_lossy(&o.stderr).trim().to_string()),
            Err(e) => Err(format!("reg.exe failed: {e}")),
        }
    }

    #[cfg(target_os = "macos")]
    {
        let home = std::env::var("HOME").map_err(|_| "HOME not set".to_string())?;
        let agents_dir = PathBuf::from(home).join("Library/LaunchAgents");
        let plist_path = agents_dir.join("io.localpeer.agent.plist");
        if enabled {
            std::fs::create_dir_all(&agents_dir).map_err(|e| e.to_string())?;
            // XML-escape the executable path so spaces/ampersands never produce an invalid plist.
            let escaped_exe = exe
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('"', "&quot;")
                .replace('\'', "&apos;");
            let plist = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict><key>Label</key><string>io.localpeer.agent</string><key>ProgramArguments</key><array><string>{escaped_exe}</string><string>--background</string></array><key>RunAtLoad</key><true/></dict></plist>\n"
            );
            std::fs::write(&plist_path, plist).map_err(|e| e.to_string())
        } else {
            let _ = std::fs::remove_file(&plist_path);
            Ok(())
        }
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let home = std::env::var("HOME").map_err(|_| "HOME not set".to_string())?;
        let dir = PathBuf::from(home).join(".config/autostart");
        let desktop_path = dir.join("localpeer.desktop");
        if enabled {
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let desktop = format!(
                "[Desktop Entry]\nType=Application\nName=LocalPeer\nExec=\"{exe}\" --background\nX-GNOME-Autostart-enabled=true\n"
            );
            std::fs::write(&desktop_path, desktop).map_err(|e| e.to_string())
        } else {
            let _ = std::fs::remove_file(&desktop_path);
            Ok(())
        }
    }
}

async fn api_get_autostart() -> impl IntoResponse {
    Json(serde_json::json!({
        "enabled": is_autostart_enabled(),
        "supported": true,
    }))
}

#[derive(Deserialize)]
struct AutoStartBody {
    enabled: bool,
}

async fn api_set_autostart(Json(body): Json<AutoStartBody>) -> impl IntoResponse {
    match set_autostart_enabled(body.enabled) {
        Ok(()) => (
            StatusCode::OK,
            Json(serde_json::json!({ "enabled": body.enabled })),
        )
            .into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

/// Gracefully shuts down the local LocalPeer launcher & seeding daemon (POST + CSRF-protected).
async fn api_shutdown(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    if let Some(ref tx) = state.shutdown_tx {
        let _ = tx.send(true);
        (
            StatusCode::OK,
            Json(serde_json::json!({ "shutting_down": true })),
        )
            .into_response()
    } else {
        (
            StatusCode::OK,
            Json(serde_json::json!({ "shutting_down": false, "note": "embedded test mode" })),
        )
            .into_response()
    }
}

/// Pure semver comparator (`"0.2.0"` vs `"v0.3.0"` -> `true`) for verified update checks.
pub fn is_newer_semver(current: &str, latest: &str) -> bool {
    let parse = |s: &str| -> (u64, u64, u64) {
        let clean = s.trim().trim_start_matches(['v', 'V']);
        let core = clean.split('-').next().unwrap_or(clean);
        let mut parts = core.split('.').map(|p| p.parse::<u64>().unwrap_or(0));
        (
            parts.next().unwrap_or(0),
            parts.next().unwrap_or(0),
            parts.next().unwrap_or(0),
        )
    };
    parse(latest) > parse(current)
}

/// Returns live storage vault breakdown (creator's own uploads vs auto-pinned fan cache).
async fn api_vault_info(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let self_ch = state.daemon.node().channel_id();
    let summary = state
        .daemon
        .node()
        .store()
        .channel_analytics_summary(&self_ch)
        .unwrap_or_default();
    let (budget_bytes, enabled) = state.daemon.node().vault_settings();
    Json(serde_json::json!({
        "own_uploads_bytes": summary.vault_bytes,
        "auto_pinned_bytes": summary.auto_pinned_bytes,
        "auto_pinned_blobs": summary.auto_pinned_blobs,
        "auto_pin_budget_bytes": budget_bytes,
        "auto_pin_budget_gb": (budget_bytes / (1024 * 1024 * 1024)).max(1),
        "auto_pin_enabled": enabled,
        "data_dir": state.daemon.node().data_dir().to_string_lossy(),
    }))
}

#[derive(Deserialize)]
struct VaultSettingsBody {
    budget_gb: u64,
    auto_pin_enabled: bool,
}

async fn api_vault_settings(
    State(state): State<Arc<UiState>>,
    Json(body): Json<VaultSettingsBody>,
) -> impl IntoResponse {
    let clamped_gb = body.budget_gb.clamp(1, 500);
    let budget_bytes = clamped_gb * 1024 * 1024 * 1024;
    match state
        .daemon
        .node()
        .update_vault_settings(budget_bytes, body.auto_pin_enabled)
        .await
    {
        Ok(evicted) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "auto_pin_budget_bytes": budget_bytes,
                "auto_pin_budget_gb": clamped_gb,
                "auto_pin_enabled": body.auto_pin_enabled,
                "evicted_blobs": evicted,
            })),
        )
            .into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

async fn api_vault_clear_cache(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    match state.daemon.node().clear_cached_auto_pins().await {
        Ok(cleared) => (
            StatusCode::OK,
            Json(serde_json::json!({ "cleared_blobs": cleared })),
        )
            .into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// Canonical compile-time target triple used to select platform release binaries.
fn current_target_triple() -> &'static str {
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        "x86_64-pc-windows-msvc"
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        "aarch64-apple-darwin"
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        "x86_64-apple-darwin"
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        "x86_64-unknown-linux-gnu"
    }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    {
        "aarch64-unknown-linux-gnu"
    }
    #[cfg(not(any(
        all(target_os = "windows", target_arch = "x86_64"),
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "aarch64")
    )))]
    {
        "unknown"
    }
}

/// Dual-rail on-demand update checker comparing current build version against BOTH:
/// 1. GitHub Releases HTTPS rail (direct matching OS asset + SHA256SUMS.txt), and
/// 2. Peer-seeded P2P `ReleaseManifest` rail stored in local SQLite (`iroh 1.5`).
///
/// Never polls automatically in the background.
async fn api_check_update(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let current = env!("CARGO_PKG_VERSION");
    let target_triple = current_target_triple();

    // Rail 2: Check locally known verified peer-seeded `ReleaseManifest` envelopes first (100% offline).
    let p2p_latest = state
        .daemon
        .node()
        .store()
        .list_release_manifests()
        .unwrap_or_default()
        .into_iter()
        .find(|env| is_newer_semver(current, &env.payload.version))
        .map(|env| {
            let matching_artifact = env
                .payload
                .artifacts
                .iter()
                .find(|a| a.target_triple == target_triple)
                .map(|a| {
                    serde_json::json!({
                        "target_triple": a.target_triple,
                        "blob_hash": a.blob_hash.to_hex(),
                        "byte_len": a.byte_len,
                        "https_mirror_url": a.https_mirror_url,
                    })
                });
            serde_json::json!({
                "version": env.payload.version,
                "author": env.author.to_hex(),
                "notes_md": env.payload.notes_md,
                "artifact": matching_artifact,
            })
        });

    let client = match reqwest::Client::builder()
        .user_agent("LocalPeer-Updater/0.6")
        .timeout(std::time::Duration::from_secs(4))
        .build()
    {
        Ok(c) => c,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };

    match client
        .get("https://api.github.com/repos/ricafort/LocalPeer/releases/latest")
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => {
            let body: serde_json::Value = resp.json().await.unwrap_or_default();
            let latest = body["tag_name"]
                .as_str()
                .unwrap_or(current)
                .trim_start_matches(['v', 'V'])
                .to_string();
            let release_url = body["html_url"]
                .as_str()
                .unwrap_or("https://github.com/ricafort/LocalPeer/releases")
                .to_string();
            let asset_hint = match target_triple {
                "x86_64-pc-windows-msvc" => "windows-x86_64.zip",
                "aarch64-apple-darwin" => "aarch64-apple-darwin.dmg",
                "x86_64-unknown-linux-gnu" => "x86_64-unknown-linux-gnu.tar.gz",
                _ => "",
            };
            let asset_download_url = body["assets"]
                .as_array()
                .and_then(|arr| {
                    arr.iter().find_map(|a| {
                        let name = a["name"].as_str()?;
                        if !asset_hint.is_empty() && name.contains(asset_hint) {
                            a["browser_download_url"].as_str().map(str::to_string)
                        } else {
                            None
                        }
                    })
                });
            let available = is_newer_semver(current, &latest) || p2p_latest.is_some();
            Json(serde_json::json!({
                "current_version": current,
                "target_triple": target_triple,
                "latest_version": latest,
                "update_available": available,
                "release_url": release_url,
                "asset_download_url": asset_download_url,
                "p2p_manifest": p2p_latest,
            }))
            .into_response()
        }
        _ => Json(serde_json::json!({
            "current_version": current,
            "target_triple": target_triple,
            "latest_version": p2p_latest
                .as_ref()
                .and_then(|m| m["version"].as_str())
                .unwrap_or(current),
            "update_available": p2p_latest.is_some(),
            "release_url": "https://github.com/ricafort/LocalPeer/releases",
            "p2p_manifest": p2p_latest,
            "offline": true,
        }))
        .into_response(),
    }
}

#[derive(Deserialize)]
struct VerifyUpdateBody {
    /// JSON-serialized `SignedEnvelope<ReleaseManifest>`.
    manifest_json: String,
    /// Pinned 64-hex trusted Ed25519 release signing public key.
    trusted_release_key_hex: String,
    /// Optional target triple override (defaults to current host triple).
    #[serde(default)]
    target_triple: Option<String>,
    /// Optional local downloaded file path (GitHub Releases HTTPS rail).
    #[serde(default)]
    artifact_path: Option<String>,
    /// Optional 64-hex peer ChannelId to fetch the artifact blob from via `iroh-blobs` (P2P rail).
    #[serde(default)]
    peer_hex: Option<String>,
}

/// Cryptographically verify & stage a dual-rail release artifact (`Ed25519` + exact `BLAKE3`
/// length/hash check via `verify_release_artifact`) from either local disk or P2P `iroh-blobs`.
async fn api_verify_update(
    State(state): State<Arc<UiState>>,
    Json(body): Json<VerifyUpdateBody>,
) -> impl IntoResponse {
    let Ok(trusted_key) = ChannelId::from_hex(body.trusted_release_key_hex.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid trusted_release_key_hex").into_response();
    };
    let manifest_env: SignedEnvelope<localpeer_proto::ReleaseManifest> =
        match serde_json::from_str(&body.manifest_json) {
            Ok(env) => env,
            Err(e) => {
                return (
                    StatusCode::BAD_REQUEST,
                    format!("invalid ReleaseManifest envelope JSON: {e}"),
                )
                    .into_response();
            }
        };
    let target: String = body
        .target_triple
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| current_target_triple().to_string());
    let local_path = body
        .artifact_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(std::path::PathBuf::from);
    let peer_source = match body
        .peer_hex
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(hex) => match ChannelId::from_hex(hex) {
            Ok(ch) => Some(ch),
            Err(_) => return (StatusCode::BAD_REQUEST, "invalid peer_hex").into_response(),
        },
        None => None,
    };

    let version = manifest_env.payload.version.clone();
    match state
        .daemon
        .node()
        .verify_and_stage_release_update(
            manifest_env,
            trusted_key,
            &target,
            local_path.as_deref(),
            peer_source,
        )
        .await
    {
        Ok((staged_path, blake3_hash, byte_len)) => Json(serde_json::json!({
            "verified": true,
            "version": version,
            "target_triple": target,
            "blake3": blake3_hash.to_hex(),
            "byte_len": byte_len,
            "staged_path": staged_path.to_string_lossy(),
        }))
        .into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

/// Detects the machine's primary LAN IPv4 address via offline OS routing table lookup (sends zero packets).
fn detect_lan_ipv4() -> String {
    if let Ok(sock) = std::net::UdpSocket::bind("0.0.0.0:0")
        && sock.connect("192.0.2.1:80").is_ok()
        && let Ok(addr) = sock.local_addr()
        && let std::net::IpAddr::V4(ip) = addr.ip()
        && !ip.is_loopback()
    {
        return ip.to_string();
    }
    "127.0.0.1".to_string()
}

/// Rate-limiter state guarding the 6-digit LAN Companion PIN against online brute force (`W3-P0-2`).
#[derive(Default)]
struct LanPinLimiter {
    failed_attempts: u32,
    locked_until: Option<std::time::Instant>,
}

const LAN_MAX_PIN_FAILURES: u32 = 5;
const LAN_LOCKOUT_SECS: u64 = 60;

#[derive(Clone)]
struct LanState {
    ui: Arc<UiState>,
    pin: String,
    session_token: String,
    pin_limiter: Arc<std::sync::Mutex<LanPinLimiter>>,
}

#[derive(Deserialize)]
struct LanAuthQuery {
    #[serde(default)]
    pin: String,
}

enum LanAuthOutcome {
    Authorized,
    Unauthorized,
    RateLimited,
}

/// Constant-time byte slice equality preventing timing leaks on LAN PINs and session tokens.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn check_lan_authorization(
    state: &LanState,
    headers: &axum::http::HeaderMap,
    q_pin: &str,
) -> LanAuthOutcome {
    // 1. Check exact `;`-delimited `lp_lan=<token>` cookie first (constant-time comparison).
    if let Some(cookie_hdr) = headers.get(header::COOKIE).and_then(|v| v.to_str().ok()) {
        for pair in cookie_hdr.split(';') {
            if let Some((k, v)) = pair.trim().split_once('=')
                && k.trim() == "lp_lan"
                && constant_time_eq(v.trim().as_bytes(), state.session_token.as_bytes())
            {
                return LanAuthOutcome::Authorized;
            }
        }
    }

    // 2. If a PIN was supplied, enforce lockout + brute-force cap before accepting.
    let pin_trimmed = q_pin.trim();
    if pin_trimmed.is_empty() {
        return LanAuthOutcome::Unauthorized;
    }
    let now = std::time::Instant::now();
    let mut lim = state
        .pin_limiter
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(until) = lim.locked_until {
        if now < until {
            return LanAuthOutcome::RateLimited;
        }
        lim.locked_until = None;
        lim.failed_attempts = 0;
    }
    if constant_time_eq(pin_trimmed.as_bytes(), state.pin.as_bytes()) {
        lim.failed_attempts = 0;
        lim.locked_until = None;
        return LanAuthOutcome::Authorized;
    }
    lim.failed_attempts = lim.failed_attempts.saturating_add(1);
    if lim.failed_attempts >= LAN_MAX_PIN_FAILURES {
        lim.locked_until = Some(now + std::time::Duration::from_secs(LAN_LOCKOUT_SECS));
        return LanAuthOutcome::RateLimited;
    }
    LanAuthOutcome::Unauthorized
}

/// Hardened security headers applied to every response on the LAN Mobile Companion server.
async fn lan_security_middleware(req: Request, next: Next) -> Response {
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
            "default-src 'self'; img-src 'self' data:; media-src 'self'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; frame-ancestors 'none'; object-src 'none'; base-uri 'self'",
        ),
    );
    resp
}

/// Read-only Mobile/Tablet LAN Companion UI gated by a rotating 6-digit pairing PIN.
async fn lan_mobile_home(
    State(lan): State<LanState>,
    headers: axum::http::HeaderMap,
    Query(q): Query<LanAuthQuery>,
) -> Response {
    match check_lan_authorization(&lan, &headers, &q.pin) {
        LanAuthOutcome::RateLimited => {
            return (
                StatusCode::TOO_MANY_REQUESTS,
                "Too many incorrect PIN attempts. Wait 60 seconds and try again.",
            )
                .into_response();
        }
        LanAuthOutcome::Unauthorized => {
            return Html(
                r#"<!DOCTYPE html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>LocalPeer Mobile Companion</title><style>body{background:#070b14;color:#e2e8f0;font-family:sans-serif;display:flex;align-items:center;justify-content:center;min-height:100vh;margin:0;padding:20px}.card{background:#0f172a;border:1px solid #24324a;border-radius:16px;padding:24px;max-width:360px;width:100%}input{width:100%;padding:12px;border-radius:10px;border:1px solid #24324a;background:#162033;color:#fff;font-size:18px;letter-spacing:6px;text-align:center;box-sizing:border-box}button{width:100%;margin-top:12px;padding:12px;border:none;border-radius:10px;background:linear-gradient(135deg,#22d3ee,#10b981);color:#041019;font-weight:700;font-size:15px}</style></head><body><form class="card" method="GET" action="/"><h2 style="margin-top:0;color:#22d3ee">LocalPeer Mobile</h2><p style="color:#94a3b8;font-size:14px">Enter the 6-digit pairing PIN shown on your PC to stream your library over Wi-Fi (read-only).</p><input name="pin" inputmode="numeric" maxlength="6" placeholder="000000" required /><button type="submit">Pair &amp; Watch</button></form></body></html>"#,
            )
            .into_response();
        }
        LanAuthOutcome::Authorized => {}
    }

    // Why DOM `createElement` + `.textContent` instead of `innerHTML`:
    // Remote peer `title` and `creator_handle` strings are untrusted P2P metadata; using
    // `.textContent` makes DOM XSS on the mobile companion impossible (`W3-P0-2`).
    let mut resp = Html(
        r#"<!DOCTYPE html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>LocalPeer Mobile Viewer</title><style>body{background:#070b14;color:#e2e8f0;font-family:-apple-system,BlinkMacSystemFont,sans-serif;margin:0;padding:14px}h2{margin:0 0 12px;color:#22d3ee}video{width:100%;border-radius:12px;background:#000;max-height:55vh}.grid{display:grid;grid-template-columns:1fr;gap:10px;margin-top:14px}.item{background:#0f172a;border:1px solid #24324a;border-radius:12px;padding:12px;cursor:pointer}.item strong{display:block;font-size:15px}.item span{color:#94a3b8;font-size:12px}</style></head><body><h2>LocalPeer Wi-Fi Viewer</h2><video id="p" controls playsinline></video><div id="t" style="margin:8px 0;font-weight:600"></div><div id="list" class="grid">Loading library...</div><script>fetch('/lan/videos').then(r=>r.json()).then(d=>{const list=document.getElementById('list');list.textContent='';for(const v of d.items||[]){const el=document.createElement('div');el.className='item';const strong=document.createElement('strong');strong.textContent=v.title||'Untitled';const span=document.createElement('span');span.textContent=v.creator_handle||'';el.appendChild(strong);el.appendChild(span);el.onclick=()=>{document.getElementById('p').src='/lan/blob/'+encodeURIComponent(v.creator)+'/'+encodeURIComponent(v.blob);document.getElementById('t').textContent=v.title||'';document.getElementById('p').play().catch(()=>{});};list.appendChild(el);}if(!(d.items||[]).length)list.textContent='No videos in vault yet.';});</script></body></html>"#,
    )
    .into_response();
    if let Ok(cookie) = HeaderValue::from_str(&format!(
        "lp_lan={}; HttpOnly; SameSite=Strict; Path=/",
        lan.session_token
    )) {
        resp.headers_mut().insert(header::SET_COOKIE, cookie);
    }
    resp
}

async fn lan_mobile_videos(
    State(lan): State<LanState>,
    headers: axum::http::HeaderMap,
    Query(q): Query<LanAuthQuery>,
) -> Response {
    match check_lan_authorization(&lan, &headers, &q.pin) {
        LanAuthOutcome::RateLimited => {
            return (StatusCode::TOO_MANY_REQUESTS, "PIN rate limit exceeded").into_response();
        }
        LanAuthOutcome::Unauthorized => {
            return (StatusCode::UNAUTHORIZED, "pairing PIN required").into_response();
        }
        LanAuthOutcome::Authorized => {}
    }
    let mut items: Vec<CreationDto> = collect_all_known_creations(&lan.ui)
        .await
        .into_values()
        .filter(|c| c.member_tier_key_id.is_none())
        .collect();
    items.sort_by_key(|a| std::cmp::Reverse(a.published_at));
    Json(serde_json::json!({ "items": items })).into_response()
}

async fn lan_mobile_blob(
    State(lan): State<LanState>,
    Path((creator_hex, blob_hex)): Path<(String, String)>,
    headers: axum::http::HeaderMap,
    Query(q): Query<LanAuthQuery>,
) -> Response {
    match check_lan_authorization(&lan, &headers, &q.pin) {
        LanAuthOutcome::RateLimited => {
            return (StatusCode::TOO_MANY_REQUESTS, "PIN rate limit exceeded").into_response();
        }
        LanAuthOutcome::Unauthorized => {
            return (StatusCode::UNAUTHORIZED, "pairing PIN required").into_response();
        }
        LanAuthOutcome::Authorized => {}
    }
    let Ok(creator) = ChannelId::from_hex(&creator_hex) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let Ok(blob) = BlobHash::from_hex(&blob_hex) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let _ = lan.ui.daemon.node().ensure_blob_available(creator, blob).await;
    let gw_url = lan.ui.daemon.node().http_blob_url(&blob);
    let mut req = lan.ui.http_client.get(&gw_url);
    if let Some(range) = headers.get(header::RANGE).and_then(|v| v.to_str().ok()) {
        req = req.header(reqwest::header::RANGE, range);
    }
    match req.send().await {
        Ok(upstream) => {
            let status = StatusCode::from_u16(upstream.status().as_u16()).unwrap_or(StatusCode::OK);
            let mut builder = Response::builder().status(status);
            for key in [
                header::CONTENT_TYPE,
                header::CONTENT_LENGTH,
                header::CONTENT_RANGE,
                header::ACCEPT_RANGES,
            ] {
                if let Some(val) = upstream.headers().get(key.as_str())
                    && let Ok(hv) = HeaderValue::from_bytes(val.as_bytes())
                {
                    builder = builder.header(key, hv);
                }
            }
            let stream = upstream.bytes_stream();
            builder
                .body(Body::from_stream(stream))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
        }
        Err(_) => StatusCode::BAD_GATEWAY.into_response(),
    }
}

async fn api_lan_pair_status(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let guard = state.lan_companion.lock().await;
    match guard.as_ref() {
        Some(active) => Json(serde_json::json!({
            "active": true,
            "url": active.url,
            "pin": active.pin,
        })),
        None => Json(serde_json::json!({
            "active": false,
            "url": null,
            "pin": null,
        })),
    }
}

#[derive(Deserialize)]
struct LanPairToggleBody {
    enabled: bool,
}

async fn api_lan_pair_toggle(
    State(state): State<Arc<UiState>>,
    Json(body): Json<LanPairToggleBody>,
) -> impl IntoResponse {
    let mut guard = state.lan_companion.lock().await;
    if !body.enabled {
        if let Some(running) = guard.take() {
            running.handle.abort();
        }
        return (
            StatusCode::OK,
            Json(serde_json::json!({ "active": false, "url": null, "pin": null })),
        )
            .into_response();
    }

    if let Some(running) = guard.as_ref() {
        return (
            StatusCode::OK,
            Json(serde_json::json!({
                "active": true,
                "url": running.url,
                "pin": running.pin,
            })),
        )
            .into_response();
    }

    let listener = match TcpListener::bind(SocketAddr::from(([0, 0, 0, 0], 0))).await {
        Ok(l) => l,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, format!("bind LAN listener: {e}")).into_response(),
    };
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
    let rand = localpeer_node::iroh_secret_key_random();
    let pin_num = u32::from_le_bytes([rand[0], rand[1], rand[2], rand[3]]) % 900_000 + 100_000;
    let pin = format!("{pin_num:06}");
    let mut token = String::with_capacity(32);
    for b in &rand[4..20] {
        use std::fmt::Write;
        let _ = write!(&mut token, "{b:02x}");
    }
    let ip = detect_lan_ipv4();
    let url = format!("http://{ip}:{port}/?pin={pin}");

    let lan_state = LanState {
        ui: state.clone(),
        pin: pin.clone(),
        session_token: token,
        pin_limiter: Arc::new(std::sync::Mutex::new(LanPinLimiter::default())),
    };
    let lan_router = Router::new()
        .route("/", get(lan_mobile_home))
        .route("/lan/videos", get(lan_mobile_videos))
        .route("/lan/blob/{creator}/{blob}", get(lan_mobile_blob))
        .layer(middleware::from_fn(lan_security_middleware))
        .with_state(lan_state);

    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, lan_router).await;
    });

    *guard = Some(RunningLanCompanion {
        url: url.clone(),
        pin: pin.clone(),
        handle,
    });

    (
        StatusCode::OK,
        Json(serde_json::json!({
            "active": true,
            "url": url,
            "pin": pin,
        })),
    )
        .into_response()
}

async fn api_seedbox_status(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let saved = state
        .daemon
        .node()
        .store()
        .get_setting("remote_seedbox_target")
        .ok()
        .flatten();
    Json(serde_json::json!({
        "paired_target": saved,
    }))
}

#[derive(Deserialize)]
struct SeedboxPairBody {
    target: String,
}

async fn api_seedbox_pair(
    State(state): State<Arc<UiState>>,
    Json(body): Json<SeedboxPairBody>,
) -> impl IntoResponse {
    let target = body.target.trim();
    if target.is_empty() {
        return (StatusCode::BAD_REQUEST, "enter a 64-hex ChannelId or Peer Ticket JSON")
            .into_response();
    }
    match state.daemon.node().sync_to_remote_seedbox(target).await {
        Ok((seedbox_ch, accepted, rejected)) => {
            let _ = state
                .daemon
                .node()
                .store()
                .set_setting("remote_seedbox_target", target);
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "seedbox_channel_id": seedbox_ch.to_hex(),
                    "records_pushed": accepted,
                    "records_rejected": rejected,
                })),
            )
                .into_response()
        }
        Err(e) => (StatusCode::BAD_GATEWAY, e.to_string()).into_response(),
    }
}

/// Export an owned creation as an interoperable Nostr NIP-71 (`kind: 21`) event template +
/// Blossom SHA-256 digest for optional cross-protocol censorship resistance.
async fn api_export_nip71(
    State(state): State<Arc<UiState>>,
    Path(slug): Path<String>,
) -> impl IntoResponse {
    let self_ch = state.daemon.node().channel_id();
    let Ok(Some(env)) = state.daemon.node().store().get_creation(&self_ch, slug.trim()) else {
        return (StatusCode::NOT_FOUND, "creation not found").into_response();
    };
    let Some(first) = env.payload.renditions.first() else {
        return (StatusCode::BAD_REQUEST, "creation has no renditions").into_response();
    };
    let sha256 = if first.byte_len <= 128 * 1024 * 1024 {
        state
            .daemon
            .node()
            .read_blob_bytes(self_ch, first.blob, 128 * 1024 * 1024)
            .await
            .ok()
            .map(|b| sha256_hex(&b))
    } else {
        None
    };

    let share_url = format!("{SHARE_LINK_BASE}{}/{}", self_ch.to_hex(), first.blob.to_hex());
    let blossom_mirrors = state
        .daemon
        .node()
        .store()
        .get_channel_profile(&self_ch)
        .await
        .ok()
        .flatten()
        .map(|p| p.payload.blossom_mirrors)
        .unwrap_or_default();
    let blossom_urls: Vec<String> = match sha256.as_deref() {
        Some(sha) => blossom_mirrors
            .iter()
            .map(|base| format!("{}/{sha}", base.trim_end_matches('/')))
            .collect(),
        None => vec![],
    };

    let event = build_nip71_video_event(
        &self_ch,
        &env.payload,
        sha256.as_deref(),
        &blossom_urls,
        &share_url,
    );
    Json(serde_json::json!({
        "slug": env.payload.slug,
        "blake3": first.blob.to_hex(),
        "sha256": sha256,
        "nip71_event": event,
    }))
    .into_response()
}

#[derive(Deserialize)]
struct PublishPostBody {
    title: String,
    body_md: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    thumbnail_path: Option<String>,
}

/// Publish a text/Markdown Community Post or Devlog (`MediaKind::Article`) directly without
/// needing a video file, indexing its full Markdown text into local `tantivy` search.
async fn api_publish_post(
    State(state): State<Arc<UiState>>,
    Json(body): Json<PublishPostBody>,
) -> impl IntoResponse {
    let title = body.title.trim().to_string();
    if title.is_empty() || title.chars().count() > MAX_TITLE_CHARS {
        return (StatusCode::BAD_REQUEST, "post title must be 1..200 characters").into_response();
    }
    let body_md = body.body_md.trim().to_string();
    if body_md.is_empty() || body_md.len() > 256 * 1024 {
        return (StatusCode::BAD_REQUEST, "post body must be 1..262144 bytes").into_response();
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
        .publish_article_post(title, body_md.clone(), clean_tags, thumb_buf.as_deref())
        .await;

    if let Some(ref tp) = thumb_buf {
        cleanup_staged_upload(&state, tp).await;
    }

    match res {
        Ok(env) => {
            let _ = state
                .search
                .index_creation(env.author, &env.payload, Some(&body_md))
                .await;
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "slug": env.payload.slug,
                    "kind": "article",
                    "blob": env.payload.renditions[0].blob.to_hex(),
                })),
            )
                .into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

/// Serve a verified Markdown Community Post / Devlog body (`<= 2 MiB`) over local/P2P `iroh-blobs`.
async fn api_article_body(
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
        .read_blob_bytes(creator, blob, 2 * 1024 * 1024)
        .await
    {
        Ok(bytes) => {
            let text = String::from_utf8_lossy(&bytes).into_owned();
            Json(serde_json::json!({
                "blob": blob.to_hex(),
                "body_md": text,
                "byte_len": bytes.len(),
            }))
            .into_response()
        }
        Err(e) => (StatusCode::NOT_FOUND, e.to_string()).into_response(),
    }
}

/// Verified download endpoint for `MediaKind::AssetBundle` drops (public or decrypted members-only)
/// returning `Content-Disposition: attachment` + cryptographic `X-LocalPeer-BLAKE3` verification header.
async fn api_download_asset(
    State(state): State<Arc<UiState>>,
    Path((creator_hex, blob_hex, filename)): Path<(String, String, String)>,
) -> impl IntoResponse {
    let Ok(creator) = ChannelId::from_hex(&creator_hex) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let Ok(blob) = BlobHash::from_hex(&blob_hex) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let safe_name = sanitize_filename(&filename);

    // Check if this blob belongs to a members-only asset drop so supporters get decrypted downloads!
    let known = collect_all_known_creations(&state).await;
    let member_tier = known
        .values()
        .find(|c| c.creator == creator_hex && c.blob == blob_hex)
        .and_then(|c| c.member_tier_key_id.clone());

    let bytes = if let Some(tier) = member_tier {
        match state
            .daemon
            .node()
            .read_decrypted_member_blob(creator, blob, &tier)
            .await
        {
            Ok(b) => b,
            Err(e) => return (StatusCode::FORBIDDEN, e.to_string()).into_response(),
        }
    } else {
        match state
            .daemon
            .node()
            .read_blob_bytes(creator, blob, 256 * 1024 * 1024)
            .await
        {
            Ok(b) => b,
            Err(e) => return (StatusCode::NOT_FOUND, e.to_string()).into_response(),
        }
    };

    let mut resp = Response::new(Body::from(bytes));
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    if let Ok(disp) = HeaderValue::from_str(&format!("attachment; filename=\"{safe_name}\"")) {
        resp.headers_mut().insert(header::CONTENT_DISPOSITION, disp);
    }
    if let Ok(hval) = HeaderValue::from_str(&blob.to_hex()) {
        resp.headers_mut().insert("x-localpeer-blake3", hval);
    }
    resp
}

#[derive(Deserialize)]
struct AddRenditionBody {
    slug: String,
    label: String,
    file_path: String,
    #[serde(default)]
    width: Option<u32>,
    #[serde(default)]
    height: Option<u32>,
}

/// Attach an additional quality rendition (e.g. `"720p"`, `"1080p"`) to an owned video so viewers
/// get a seamless quality selector dropdown inside the Watch Page player.
async fn api_add_rendition(
    State(state): State<Arc<UiState>>,
    Json(body): Json<AddRenditionBody>,
) -> impl IntoResponse {
    let label = body.label.trim().chars().take(32).collect::<String>();
    if label.is_empty() {
        return (StatusCode::BAD_REQUEST, "rendition label is required").into_response();
    }
    let path = PathBuf::from(body.file_path.trim());
    let res = state
        .daemon
        .node()
        .add_creation_rendition(body.slug.trim(), label, &path, body.width, body.height)
        .await;
    cleanup_staged_upload(&state, &path).await;
    match res {
        Ok(env) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "slug": env.payload.slug,
                "rendition_count": env.payload.renditions.len(),
            })),
        )
            .into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

/// List peer-to-peer human-to-human `DisputeNotice` messages in this channel's Studio Inbox.
async fn api_list_disputes(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    match state.daemon.node().list_dispute_notices() {
        Ok(list) => {
            let items: Vec<_> = list
                .into_iter()
                .map(|d| {
                    serde_json::json!({
                        "dispute_id": d.dispute_id.to_hex(),
                        "resolved": d.resolved,
                        "sender": d.envelope.author.to_hex(),
                        "created_at": d.envelope.created_at,
                        "target_blob": d.envelope.payload.target_blob.to_hex(),
                        "target_slug": d.envelope.payload.target_slug,
                        "claimant_name": d.envelope.payload.claimant_name,
                        "claimant_contact": d.envelope.payload.claimant_contact,
                        "claim_summary": d.envelope.payload.claim_summary,
                        "evidence_url": d.envelope.payload.evidence_url,
                    })
                })
                .collect();
            Json(serde_json::json!({ "disputes": items })).into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct SubmitDisputeBody {
    target_creator: String,
    target_blob: String,
    target_slug: String,
    claimant_name: String,
    claimant_contact: String,
    claim_summary: String,
    #[serde(default)]
    evidence_url: Option<String>,
}

/// Submit a signed human-to-human `DisputeNotice` (never bans any account or auto-deletes blobs).
async fn api_submit_dispute(
    State(state): State<Arc<UiState>>,
    Json(body): Json<SubmitDisputeBody>,
) -> impl IntoResponse {
    let Ok(target_creator) = ChannelId::from_hex(body.target_creator.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid target_creator hex").into_response();
    };
    let Ok(target_blob) = BlobHash::from_hex(body.target_blob.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid target_blob hex").into_response();
    };
    let claimant_name = body.claimant_name.trim().chars().take(120).collect::<String>();
    let claimant_contact = body
        .claimant_contact
        .trim()
        .chars()
        .take(160)
        .collect::<String>();
    let claim_summary = body
        .claim_summary
        .trim()
        .chars()
        .take(2000)
        .collect::<String>();
    if claimant_name.is_empty() || claimant_contact.is_empty() || claim_summary.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            "claimant_name, claimant_contact, and claim_summary are required",
        )
            .into_response();
    }
    let evidence_url = body
        .evidence_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if let Some(ref url) = evidence_url
        && !is_safe_external_url(url)
    {
        return (
            StatusCode::BAD_REQUEST,
            "evidence_url must start with https:// or http://",
        )
            .into_response();
    }

    match state.daemon.node().submit_dispute_notice(
        target_creator,
        target_blob,
        body.target_slug.trim().to_string(),
        claimant_name,
        claimant_contact,
        claim_summary,
        evidence_url,
    ) {
        Ok((id, _)) => (
            StatusCode::OK,
            Json(serde_json::json!({ "dispute_id": id.to_hex() })),
        )
            .into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct ResolveDisputeBody {
    dispute_id: String,
    resolved: bool,
}

async fn api_resolve_dispute(
    State(state): State<Arc<UiState>>,
    Json(body): Json<ResolveDisputeBody>,
) -> impl IntoResponse {
    let Ok(id) = BlobHash::from_hex(body.dispute_id.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid dispute_id hex").into_response();
    };
    match state.daemon.node().resolve_dispute_notice(&id, body.resolved) {
        Ok(updated) => (
            StatusCode::OK,
            Json(serde_json::json!({ "updated": updated, "resolved": body.resolved })),
        )
            .into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// Normalize a creator-entered domain or URL (e.g. `https://ricafort.github.io/LocalPeer` -> `ricafort.github.io`).
pub fn normalize_domain_name(raw: &str) -> Option<String> {
    let mut s = raw.trim().to_ascii_lowercase();
    for prefix in ["https://", "http://"] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.to_string();
        }
    }
    let host = s.split('/').next().unwrap_or("").trim().trim_end_matches('.');
    // Strip optional port only if non-empty host remains (reject IP literals & spaces).
    let host_no_port = host.split(':').next().unwrap_or("");
    if host_no_port.len() < 4 || host_no_port.len() > 253 || !host_no_port.contains('.') {
        return None;
    }
    if !host_no_port
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.')
    {
        return None;
    }
    if host_no_port.starts_with('.')
        || host_no_port.starts_with('-')
        || host_no_port.contains("..")
    {
        return None;
    }
    Some(host_no_port.to_string())
}

/// Normalized verification target supporting:
/// - Bare domains (`yourdomain.com`, `ricafort.github.io`)
/// - Project GitHub/GitLab/Codeberg Pages (`ricafort.github.io/LocalPeer`)
/// - GitHub Repos or Profile READMEs (`github.com/ricafort/LocalPeer`, `github.com/ricafort`)
///
/// Why preserve exact case on `path_prefix`: GitHub Pages project URLs (`/LocalPeer`) and
/// `raw.githubusercontent.com` paths are case-sensitive, whereas DNS hostnames are case-insensitive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NormalizedVerificationTarget {
    pub host: String,
    pub path_prefix: Option<String>,
    pub display_target: String,
    pub well_known_url: String,
    pub github_raw_readme_url: Option<String>,
    pub target_kind: &'static str,
}

/// Normalize a creator-entered domain, Project Pages URL, or GitHub repo/profile URL.
pub fn normalize_verification_target(raw: &str) -> Option<NormalizedVerificationTarget> {
    let mut s = raw.trim().trim_start_matches('@').to_string();
    for prefix in ["https://", "http://", "HTTPS://", "HTTP://"] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.to_string();
            break;
        }
    }
    // Strip query string / fragment and trailing slashes.
    let without_frag = s.split('#').next().unwrap_or("");
    let without_query = without_frag.split('?').next().unwrap_or("");
    let trimmed = without_query.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }

    let (raw_host, raw_path) = match trimmed.split_once('/') {
        Some((h, p)) => (h, Some(p)),
        None => (trimmed, None),
    };
    let mut host = normalize_domain_name(raw_host)?;
    if host == "www.github.com" {
        host = "github.com".to_string();
    }

    let path_prefix = if let Some(p) = raw_path {
        let mut segs = Vec::new();
        for seg in p.split('/').filter(|part| !part.is_empty()) {
            if seg == "."
                || seg == ".."
                || seg.len() > 80
                || !seg
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            {
                return None;
            }
            segs.push(seg);
        }
        if segs.len() > 4 {
            return None;
        }
        if segs.is_empty() {
            None
        } else {
            let joined = segs.join("/");
            if joined.len() > 120 {
                return None;
            }
            Some(joined)
        }
    } else {
        None
    };

    // Detect `github.com/<owner>` (profile README repo `<owner>/<owner>`) or `github.com/<owner>/<repo>`.
    let github_raw_readme_url = if host == "github.com" {
        let segs: Vec<&str> = path_prefix
            .as_deref()
            .map(|p| p.split('/').collect())
            .unwrap_or_default();
        match segs.as_slice() {
            [owner] => Some(format!(
                "https://raw.githubusercontent.com/{owner}/{owner}/HEAD/README.md"
            )),
            [owner, repo] => Some(format!(
                "https://raw.githubusercontent.com/{owner}/{repo}/HEAD/README.md"
            )),
            _ => return None,
        }
    } else {
        None
    };

    let display_target = match &path_prefix {
        Some(p) => format!("{host}/{p}"),
        None => host.clone(),
    };
    let well_known_url = format!("https://{display_target}/.well-known/localpeer.json");
    let target_kind = if github_raw_readme_url.is_some() {
        "github_readme"
    } else if path_prefix.is_some() {
        "project_pages"
    } else {
        "domain"
    };

    Some(NormalizedVerificationTarget {
        host,
        path_prefix,
        display_target,
        well_known_url,
        github_raw_readme_url,
        target_kind,
    })
}

/// Load persisted verified-domain mappings from `<data_dir>/verified_domains.json` so
/// creators keep their green `✓ Verified` badge across app restarts.
fn load_verified_domains(data_dir: &StdPath) -> HashMap<ChannelId, String> {
    let path = data_dir.join("verified_domains.json");
    let Ok(text) = std::fs::read_to_string(path) else {
        return HashMap::new();
    };
    let Ok(raw) = serde_json::from_str::<HashMap<String, String>>(&text) else {
        return HashMap::new();
    };
    raw.into_iter()
        .filter_map(|(hex, dom)| ChannelId::from_hex(&hex).ok().map(|ch| (ch, dom)))
        .collect()
}

/// Persist verified domains to `<data_dir>/verified_domains.json` atomically (`W3-P0-8`).
async fn record_verified_domain(state: &UiState, ch: ChannelId, domain: String) {
    let snapshot: HashMap<String, String> = {
        let mut map = state.verified_domains.write().await;
        map.insert(ch, domain);
        map.iter().map(|(k, v)| (k.to_hex(), v.clone())).collect()
    };
    let path = state.daemon.node().data_dir().join("verified_domains.json");
    if let Ok(json) = serde_json::to_string_pretty(&snapshot) {
        let _ = localpeer_node::atomic_write_file(&path, json.as_bytes(), false);
    }
}

/// Live DNS-over-HTTPS TXT lookup for `_localpeer.<host>` (`v=lp1; id=<64-hex>`).
///
/// Why Cloudflare DoH JSON: requires zero extra OS/C DNS crates while letting Option B
/// (Custom Domain DNS TXT) verify live in 1 click from Windows, macOS, and Linux.
async fn check_live_dns_txt(
    client: &reqwest::Client,
    host: &str,
    target_ch: &ChannelId,
) -> Option<bool> {
    let url = format!("https://cloudflare-dns.com/dns-query?name=_localpeer.{host}&type=TXT");
    let resp = client
        .get(&url)
        .header("Accept", "application/dns-json")
        .timeout(std::time::Duration::from_secs(4))
        .send()
        .await
        .ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let body: serde_json::Value = resp.json().await.ok()?;
    let answers = body.get("Answer")?.as_array()?;
    for ans in answers {
        let Some(raw) = ans.get("data").and_then(|v| v.as_str()) else {
            continue;
        };
        // DNS TXT JSON answers wrap chunks in quotes (e.g. `"v=lp1; id=..."` or `"part1" "part2"`).
        let unquoted = raw.replace("\" \"", "").trim_matches('"').to_string();
        if parse_dns_txt_record(&unquoted).is_ok_and(|parsed| parsed == *target_ch) {
            return Some(true);
        }
    }
    Some(false)
}

#[derive(Deserialize)]
struct DomainKitQuery {
    #[serde(default)]
    domain: String,
}

/// Generate a 1-click Layer-2 Domain Verification Kit (`.well-known/localpeer.json`, DNS TXT record,
/// and Markdown README identity badge) so any creator can lock down their official channel name.
async fn api_domain_verify_kit(
    State(state): State<Arc<UiState>>,
    Query(q): Query<DomainKitQuery>,
) -> impl IntoResponse {
    let (handle, _, _, _, _, _) = current_local_profile(&state).await;
    let ch_hex = state.daemon.node().channel_id().to_hex();
    let raw_input = if q.domain.trim().is_empty() {
        state
            .daemon
            .node()
            .store()
            .get_channel_profile(&state.daemon.node().channel_id())
            .await
            .ok()
            .flatten()
            .and_then(|p| p.payload.vanity_domain)
            .unwrap_or_else(|| "yourdomain.com".to_string())
    } else {
        q.domain.clone()
    };

    let Some(target) = normalize_verification_target(&raw_input) else {
        return (
            StatusCode::BAD_REQUEST,
            "invalid address (examples: github.com/yourname/repo, yourname.github.io/Repo, or yourdomain.com)",
        )
            .into_response();
    };

    let Ok((dns_txt, proof_cbor_hex, well_known_json)) = state
        .daemon
        .node()
        .generate_domain_verification_proof(&target.display_target)
    else {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            "failed to sign domain verification proof",
        )
            .into_response();
    };

    let readme_badge_md = if target.github_raw_readme_url.is_some() {
        format!(
            "**Official LocalPeer Channel:** `{handle}` (`@{}`)  \n**Permanent ChannelId:** `{ch_hex}`  \n`{dns_txt}`",
            target.display_target
        )
    } else {
        format!(
            "**Official LocalPeer Channel:** `{handle}` (`@{}`)  \n**Permanent ChannelId:** `{ch_hex}`  \n*Verify at `{}`*",
            target.display_target, target.well_known_url
        )
    };

    Json(serde_json::json!({
        "domain": target.display_target,
        "host": target.host,
        "target_kind": target.target_kind,
        "is_github_repo": target.github_raw_readme_url.is_some(),
        "github_readme_url": target.github_raw_readme_url,
        "handle": handle,
        "channel_id": ch_hex,
        "dns_txt_host": format!("_localpeer.{}", target.host),
        "dns_txt_value": dns_txt,
        "well_known_url": target.well_known_url,
        "well_known_json": well_known_json,
        "proof_cbor_hex": proof_cbor_hex,
        "readme_badge_md": readme_badge_md,
    }))
    .into_response()
}

#[derive(Deserialize)]
struct DomainVerifyCheckBody {
    domain: String,
    #[serde(default)]
    channel_id: Option<String>,
    /// Optional loopback-only base URL (`http://127.0.0.1:<port>`) for 100% offline testing.
    #[serde(default)]
    custom_base_url: Option<String>,
    /// Optional raw DNS TXT string (`v=lp1; id=...`) for offline DNS verification tests.
    #[serde(default)]
    dns_txt_override: Option<String>,
}

/// Cryptographically verify a channel's Layer-2 identity binding via:
/// 1. GitHub README (`github.com/<owner>` or `github.com/<owner>/<repo>`),
/// 2. Website / GitHub Project Pages (`/.well-known/localpeer.json`), OR
/// 3. Live DNS TXT (`_localpeer.<host>` -> `v=lp1; id=<channel_id>`).
async fn api_domain_verify_check(
    State(state): State<Arc<UiState>>,
    Json(body): Json<DomainVerifyCheckBody>,
) -> impl IntoResponse {
    let Some(target) = normalize_verification_target(&body.domain) else {
        return (
            StatusCode::BAD_REQUEST,
            "invalid address (examples: github.com/yourname/repo, yourname.github.io/Repo, or yourdomain.com)",
        )
            .into_response();
    };
    let domain = target.display_target.clone();
    let target_ch = match body.channel_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(hex) => match ChannelId::from_hex(hex) {
            Ok(ch) => ch,
            Err(_) => return (StatusCode::BAD_REQUEST, "invalid channel_id hex").into_response(),
        },
        None => state.daemon.node().channel_id(),
    };

    // Fast path 1 (debug/test builds ONLY — `W3-P0-5`): explicit DNS TXT record override
    // (`v=lp1; id=<hex>`). Strictly compiled out of `--release` production binaries so no caller
    // can forge a verified Layer-2 badge without real DNS/GitHub/.well-known proof.
    #[cfg(any(test, debug_assertions))]
    if let Some(ref raw_txt) = body.dns_txt_override {
        let matched = parse_dns_txt_record(raw_txt).is_ok_and(|parsed| parsed == target_ch);
        if matched {
            record_verified_domain(&state, target_ch, domain.clone()).await;
        }
        return Json(serde_json::json!({
            "verified": matched,
            "domain": domain,
            "method": "dns_txt",
            "message": if matched {
                format!("Verified @{domain} via DNS TXT record!")
            } else {
                "DNS TXT record does not match this channel's cryptographic ChannelId.".to_string()
            }
        }))
        .into_response();
    }
    #[cfg(not(any(test, debug_assertions)))]
    if body.dns_txt_override.is_some() {
        return (
            StatusCode::BAD_REQUEST,
            "dns_txt_override is disabled in release builds",
        )
            .into_response();
    }

    let client = &state.http_client;

    // Validate optional loopback-only test base URL before branching (prevents SSRF).
    let custom_loopback = if let Some(ref custom) = body.custom_base_url {
        let trimmed = custom.trim().trim_end_matches('/').to_string();
        if !trimmed.starts_with("http://127.0.0.1:") {
            return (
                StatusCode::BAD_REQUEST,
                "custom_base_url is restricted strictly to http://127.0.0.1:<port>",
            )
                .into_response();
        }
        Some(trimmed)
    } else {
        None
    };

    // Fast path 2: GitHub Repo or Profile README verification (`github.com/<owner>[/<repo>]`).
    if let Some(ref raw_readme_url) = target.github_raw_readme_url {
        let fetch_url = match &custom_loopback {
            Some(base) => format!("{base}/README.md"),
            None => raw_readme_url.clone(),
        };
        let resp = match client.get(&fetch_url).send().await {
            Ok(r) if r.status().is_success() => r,
            Ok(r) => {
                return Json(serde_json::json!({
                    "verified": false,
                    "domain": domain,
                    "method": "github_readme",
                    "message": format!(
                        "Could not read {fetch_url} (HTTP {}). Make sure the GitHub repository is public and has a README.md file.",
                        r.status().as_u16()
                    ),
                }))
                .into_response();
            }
            Err(e) => {
                return Json(serde_json::json!({
                    "verified": false,
                    "domain": domain,
                    "method": "github_readme",
                    "message": format!("Could not reach {fetch_url}: {e}"),
                }))
                .into_response();
            }
        };

        let readme_text = resp.text().await.unwrap_or_default().to_ascii_lowercase();
        let ch_hex = target_ch.to_hex().to_ascii_lowercase();
        let verified = readme_text.contains(&ch_hex);
        if verified {
            record_verified_domain(&state, target_ch, domain.clone()).await;
        }
        return Json(serde_json::json!({
            "verified": verified,
            "domain": domain,
            "method": "github_readme",
            "message": if verified {
                format!("✓ Verified @{domain} via your public GitHub README!")
            } else {
                format!(
                    "Found README.md at {fetch_url}, but it doesn't contain your ChannelId yet. Paste the Markdown snippet from Step 2 into README.md, commit/push, and click Verify Live Now again."
                )
            }
        }))
        .into_response();
    }

    // Path 3: Website / GitHub Project Pages (`/.well-known/localpeer.json`).
    let fetch_url = match &custom_loopback {
        Some(base) => format!("{base}/.well-known/localpeer.json"),
        None => target.well_known_url.clone(),
    };

    let wk_result = client.get(&fetch_url).send().await;
    match wk_result {
        Ok(r) if r.status().is_success() => {
            let Ok(doc) = r.json::<serde_json::Value>().await else {
                return Json(serde_json::json!({
                    "verified": false,
                    "domain": domain,
                    "method": "well_known",
                    "message": format!("Invalid JSON at {fetch_url}"),
                }))
                .into_response();
            };

            let json_ch_matches = doc["channel_id"]
                .as_str()
                .and_then(|s| ChannelId::from_hex(s).ok())
                .is_some_and(|c| c == target_ch);

            // Accept an Ed25519 VanityDomainProof signed for either the full Project Pages path
            // (`ricafort.github.io/LocalPeer`) OR its bare host (`ricafort.github.io`).
            let proof_ok = match doc["proof_cbor_hex"].as_str() {
                Some(hex) => {
                    localpeer_node::LocalPeerNode::verify_domain_proof_cbor_hex(
                        hex,
                        &target_ch,
                        &target.display_target,
                    ) || localpeer_node::LocalPeerNode::verify_domain_proof_cbor_hex(
                        hex,
                        &target_ch,
                        &target.host,
                    )
                }
                None => true,
            };

            let verified = json_ch_matches && proof_ok;
            if verified {
                record_verified_domain(&state, target_ch, domain.clone()).await;
            }
            Json(serde_json::json!({
                "verified": verified,
                "domain": domain,
                "method": "well_known",
                "message": if verified {
                    format!("✓ Cryptographically verified @{domain} via /.well-known/localpeer.json!")
                } else {
                    "Verification failed: channel_id or Ed25519 proof signature in localpeer.json did not match this channel.".to_string()
                }
            }))
            .into_response()
        }
        other => {
            // Path 4: If `/.well-known/localpeer.json` isn't found on a bare custom domain (live mode),
            // automatically check `_localpeer.<host>` TXT via DNS-over-HTTPS so Option B works in 1 click!
            if custom_loopback.is_none()
                && target.path_prefix.is_none()
                && check_live_dns_txt(client, &target.host, &target_ch).await == Some(true)
            {
                record_verified_domain(&state, target_ch, domain.clone()).await;
                return Json(serde_json::json!({
                    "verified": true,
                    "domain": domain,
                    "method": "dns_txt",
                    "message": format!("✓ Verified @{domain} via live DNS TXT record (_localpeer.{})!", target.host),
                }))
                .into_response();
            }

            let base_err = match other {
                Ok(r) => format!("Could not find {fetch_url} (HTTP {}).", r.status().as_u16()),
                Err(e) => format!("Could not reach {fetch_url}: {e}."),
            };
            let hint = if target.host.ends_with(".github.io") && target.path_prefix.is_none() {
                format!(
                    " Tip: If your GitHub Pages site is a project repo (like {}/RepoName), include /RepoName in the box above — or enter github.com/username/repo to verify in 30 seconds via your GitHub README!",
                    target.host
                )
            } else if target.host.ends_with(".github.io") {
                " Tip: Make sure you uploaded both docs/.well-known/localpeer.json and an empty docs/.nojekyll file, and wait ~60s for GitHub Pages to finish deploying.".to_string()
            } else {
                " Upload localpeer.json there (Website tab) or add the _localpeer TXT record (DNS tab), then click Verify Live Now.".to_string()
            };

            Json(serde_json::json!({
                "verified": false,
                "domain": domain,
                "method": "well_known",
                "message": format!("{base_err}{hint}"),
            }))
            .into_response()
        }
    }
}

// ============================================================================
// Two-Way & Per-Video YouTube <-> LocalPeer Sync Bridge
// (Strict Offline Quarantine: zero embedded Google OAuth secrets; BYO target or dry-run)
// ============================================================================

#[derive(Clone, Debug, Serialize, Deserialize)]
struct SyncConfigDto {
    /// `"localpeer_to_youtube"` | `"youtube_to_localpeer"` | `"bidirectional"`
    direction: String,
    youtube_channel_id: String,
    upload_api_base_url: String,
    has_bearer_token: bool,
    outbox_folder: String,
}

fn load_sync_config(state: &UiState) -> (SyncConfigDto, Option<String>) {
    let store = state.daemon.node().store();
    let direction = store
        .get_setting("sync_direction")
        .ok()
        .flatten()
        .filter(|d| matches!(d.as_str(), "localpeer_to_youtube" | "youtube_to_localpeer" | "bidirectional"))
        .unwrap_or_else(|| "bidirectional".to_string());
    let youtube_channel_id = store
        .get_setting("sync_youtube_channel_id")
        .ok()
        .flatten()
        .unwrap_or_default();
    let upload_api_base_url = store
        .get_setting("sync_upload_api_base_url")
        .ok()
        .flatten()
        .unwrap_or_default();
    let bearer = store
        .get_setting("sync_bearer_token")
        .ok()
        .flatten()
        .filter(|s| !s.trim().is_empty());
    let outbox_folder = store
        .get_setting("sync_outbox_folder")
        .ok()
        .flatten()
        .unwrap_or_default();

    let dto = SyncConfigDto {
        direction,
        youtube_channel_id,
        upload_api_base_url,
        has_bearer_token: bearer.is_some(),
        outbox_folder,
    };
    (dto, bearer)
}

async fn api_sync_get_config(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let (dto, _) = load_sync_config(&state);
    Json(dto)
}

#[derive(Deserialize)]
struct SaveSyncConfigBody {
    #[serde(default)]
    direction: String,
    #[serde(default)]
    youtube_channel_id: String,
    #[serde(default)]
    upload_api_base_url: String,
    #[serde(default)]
    bearer_token: Option<String>,
    #[serde(default)]
    clear_bearer_token: bool,
    #[serde(default)]
    outbox_folder: String,
}

async fn api_sync_save_config(
    State(state): State<Arc<UiState>>,
    Json(body): Json<SaveSyncConfigBody>,
) -> impl IntoResponse {
    let dir = match body.direction.trim() {
        "localpeer_to_youtube" => "localpeer_to_youtube",
        "youtube_to_localpeer" => "youtube_to_localpeer",
        _ => "bidirectional",
    };
    let upload_url = body.upload_api_base_url.trim().to_string();
    if !upload_url.is_empty() && !is_safe_external_url(&upload_url) {
        return (
            StatusCode::BAD_REQUEST,
            "upload_api_base_url must start with https:// or http://",
        )
            .into_response();
    }

    let store = state.daemon.node().store();
    let _ = store.set_setting("sync_direction", dir);
    let _ = store.set_setting("sync_youtube_channel_id", body.youtube_channel_id.trim());
    let _ = store.set_setting("sync_upload_api_base_url", &upload_url);
    let _ = store.set_setting("sync_outbox_folder", body.outbox_folder.trim());
    if body.clear_bearer_token {
        let _ = store.set_setting("sync_bearer_token", "");
    } else if let Some(tok) = body.bearer_token.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let _ = store.set_setting("sync_bearer_token", tok);
    }

    let (dto, _) = load_sync_config(&state);
    (StatusCode::OK, Json(dto)).into_response()
}

/// Push a single owned LocalPeer creation outward via `ResumableUploadClient` (or safe dry-run)
/// and automatically attach the returned `remote_id` as `youtube_mirror_video_id`.
async fn push_single_creation_to_target(
    state: &UiState,
    slug: &str,
    privacy_status: &str,
    dry_run: bool,
) -> Result<(String, String, bool), String> {
    let self_ch = state.daemon.node().channel_id();
    let env = state
        .daemon
        .node()
        .store()
        .get_creation(&self_ch, slug)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("creation '{slug}' not found"))?;
    let first = env
        .payload
        .renditions
        .first()
        .ok_or_else(|| "creation has no media rendition".to_string())?;

    let (cfg, bearer) = load_sync_config(state);
    if dry_run || cfg.upload_api_base_url.is_empty() {
        if !dry_run {
            return Err(
                "Configure an Upload Target URL in Studio Sync Settings first (or click Dry-Run Test)."
                    .to_string(),
            );
        }
        let sim_id = format!("lp_dry_{}", &first.blob.to_hex()[..8]);
        state
            .daemon
            .node()
            .set_creation_youtube_mirror_id(slug, Some(sim_id.clone()))
            .await
            .map_err(|e| e.to_string())?;
        return Ok((sim_id, "dry_run_synced".to_string(), true));
    }

    // Stage the verified BLAKE3 blob temporarily for resumable HTTP PUT, then clean up immediately.
    let bytes = state
        .daemon
        .node()
        .read_blob_bytes(self_ch, first.blob, 512 * 1024 * 1024)
        .await
        .map_err(|e| format!("read blob for sync: {e}"))?;
    let stage_dir = state.daemon.node().data_dir().join("uploads");
    tokio::fs::create_dir_all(&stage_dir)
        .await
        .map_err(|e| format!("create sync stage dir: {e}"))?;
    let tmp_path = stage_dir.join(format!("sync-push-{}-{}.bin", unix_now(), sanitize_filename(slug)));
    tokio::fs::write(&tmp_path, &bytes)
        .await
        .map_err(|e| format!("write sync stage file: {e}"))?;

    let client = ResumableUploadClient::new("external-youtube-target", cfg.upload_api_base_url, bearer);
    let req = SyndicationRequest {
        title: env.payload.title.clone(),
        description: env.payload.description_md.clone(),
        tags: env.payload.tags.clone(),
        mime_type: first.mime_type.clone(),
        privacy_status: privacy_status.to_string(),
    };
    let res = client.upload_resumable(&tmp_path, &req).await;
    let _ = tokio::fs::remove_file(&tmp_path).await;

    let receipt = res.map_err(|e| e.to_string())?;
    state
        .daemon
        .node()
        .set_creation_youtube_mirror_id(slug, Some(receipt.remote_id.clone()))
        .await
        .map_err(|e| e.to_string())?;
    Ok((receipt.remote_id, receipt.status, false))
}

#[derive(Deserialize)]
struct PushVideoBody {
    slug: String,
    #[serde(default = "default_privacy_unlisted")]
    privacy_status: String,
    #[serde(default)]
    dry_run: bool,
}

fn default_privacy_unlisted() -> String {
    "unlisted".to_string()
}

/// Per-video sync (`LocalPeer -> External YouTube / BYO Target`): mirrors one chosen creation.
async fn api_sync_push_video(
    State(state): State<Arc<UiState>>,
    Json(body): Json<PushVideoBody>,
) -> impl IntoResponse {
    match push_single_creation_to_target(
        &state,
        body.slug.trim(),
        body.privacy_status.trim(),
        body.dry_run,
    )
    .await
    {
        Ok((remote_id, status, is_dry_run)) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "slug": body.slug.trim(),
                "remote_id": remote_id,
                "status": status,
                "dry_run": is_dry_run,
            })),
        )
            .into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e).into_response(),
    }
}

#[derive(Deserialize)]
struct LinkVideoBody {
    slug: String,
    #[serde(default)]
    youtube_video_id: Option<String>,
}

/// Per-video manual link/unlink connecting an existing LocalPeer creation to a YouTube video ID.
async fn api_sync_link_video(
    State(state): State<Arc<UiState>>,
    Json(body): Json<LinkVideoBody>,
) -> impl IntoResponse {
    let normalized = body
        .youtube_video_id
        .as_deref()
        .and_then(normalize_youtube_video_id);
    match state
        .daemon
        .node()
        .set_creation_youtube_mirror_id(body.slug.trim(), normalized.clone())
        .await
    {
        Ok(env) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "slug": env.payload.slug,
                "youtube_mirror_video_id": env.payload.youtube_mirror_video_id,
            })),
        )
            .into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct RunSyncBody {
    #[serde(default)]
    direction: Option<String>,
    #[serde(default)]
    feed_url_override: Option<String>,
    #[serde(default)]
    dry_run: bool,
    #[serde(default = "default_privacy_unlisted")]
    privacy_status: String,
}

/// Execute channel-wide sync in the chosen direction:
/// - `localpeer_to_youtube`: pushes all un-mirrored LocalPeer videos to the configured target.
/// - `youtube_to_localpeer`: polls the channel's unauthenticated Atom RSS feed, auto-links title
///   matches, and audits which YouTube videos are Backed Up vs. Missing Locally.
/// - `bidirectional`: runs both directions in one click!
async fn api_sync_run(
    State(state): State<Arc<UiState>>,
    Json(body): Json<RunSyncBody>,
) -> impl IntoResponse {
    let (cfg, _) = load_sync_config(&state);
    let direction = body
        .direction
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&cfg.direction)
        .to_string();

    let self_ch = state.daemon.node().channel_id();
    let mut pushed = Vec::new();
    let mut push_errors = Vec::new();
    let mut yt_audit = Vec::new();
    let mut auto_linked = 0usize;
    let mut pull_note = String::new();

    // Direction 1: LocalPeer -> YouTube / External Target
    if direction == "localpeer_to_youtube" || direction == "bidirectional" {
        let creations = state
            .daemon
            .node()
            .store()
            .list_creations(&self_ch)
            .await
            .unwrap_or_default();
        for env in creations {
            if !matches!(env.payload.kind, MediaKind::Video | MediaKind::ShortClip) {
                continue;
            }
            if env.payload.youtube_mirror_video_id.is_some() {
                continue;
            }
            match push_single_creation_to_target(
                &state,
                &env.payload.slug,
                &body.privacy_status,
                body.dry_run,
            )
            .await
            {
                Ok((remote_id, status, _)) => {
                    pushed.push(serde_json::json!({
                        "slug": env.payload.slug,
                        "title": env.payload.title,
                        "remote_id": remote_id,
                        "status": status,
                    }));
                }
                Err(err) => {
                    push_errors.push(format!("{}: {err}", env.payload.slug));
                    // Stop spamming identical missing-config errors across every video.
                    if err.contains("Configure an Upload Target URL") {
                        break;
                    }
                }
            }
        }
    }

    // Direction 2: YouTube -> LocalPeer (Unauthenticated Atom RSS Audit + Auto-Link)
    if direction == "youtube_to_localpeer" || direction == "bidirectional" {
        let feed_url = if let Some(ref ov) = body.feed_url_override
            && !ov.trim().is_empty()
        {
            Some(ov.trim().to_string())
        } else if !cfg.youtube_channel_id.is_empty() {
            let raw = cfg.youtube_channel_id.trim();
            if is_safe_external_url(raw) {
                Some(raw.to_string())
            } else {
                Some(format!(
                    "https://www.youtube.com/feeds/videos.xml?channel_id={raw}"
                ))
            }
        } else {
            None
        };

        if let Some(url) = feed_url {
            if !is_safe_external_url(&url) {
                return (StatusCode::BAD_REQUEST, "feed URL must start with https:// or http://")
                    .into_response();
            }
            let poller = UnauthenticatedAtomPoller::new();
            match poller.poll_atom_feed(&url).await {
                Ok(items) => {
                    let local_list = state
                        .daemon
                        .node()
                        .store()
                        .list_creations(&self_ch)
                        .await
                        .unwrap_or_default();
                    for item in items {
                        if let Some(existing) = local_list.iter().find(|e| {
                            e.payload
                                .youtube_mirror_video_id
                                .as_deref()
                                .is_some_and(|id| id.eq_ignore_ascii_case(&item.video_id))
                        }) {
                            yt_audit.push(serde_json::json!({
                                "video_id": item.video_id,
                                "title": item.title,
                                "watch_url": item.watch_url,
                                "published_rfc3339": item.published_rfc3339,
                                "status": "backed_up",
                                "matched_slug": existing.payload.slug,
                            }));
                        } else if let Some(by_title) = local_list.iter().find(|e| {
                            e.payload.title.trim().eq_ignore_ascii_case(item.title.trim())
                        }) {
                            // Auto-link matching local video to its YouTube ID!
                            let _ = state
                                .daemon
                                .node()
                                .set_creation_youtube_mirror_id(
                                    &by_title.payload.slug,
                                    Some(item.video_id.clone()),
                                )
                                .await;
                            auto_linked += 1;
                            yt_audit.push(serde_json::json!({
                                "video_id": item.video_id,
                                "title": item.title,
                                "watch_url": item.watch_url,
                                "published_rfc3339": item.published_rfc3339,
                                "status": "auto_linked",
                                "matched_slug": by_title.payload.slug,
                            }));
                        } else {
                            yt_audit.push(serde_json::json!({
                                "video_id": item.video_id,
                                "title": item.title,
                                "watch_url": item.watch_url,
                                "published_rfc3339": item.published_rfc3339,
                                "status": "missing_locally",
                                "matched_slug": serde_json::Value::Null,
                            }));
                        }
                    }
                }
                Err(e) => {
                    pull_note = format!("Could not read YouTube Atom RSS feed ({e}). Note: blocked/suspended YouTube channels return 404 until restored; use Takeout .zip or Master Folder import meanwhile.");
                }
            }
        } else {
            pull_note = "Enter a YouTube UC... Channel ID (or Atom RSS URL) to audit YouTube -> LocalPeer backups.".to_string();
        }
    }

    Json(serde_json::json!({
        "direction": direction,
        "pushed_count": pushed.len(),
        "pushed": pushed,
        "push_errors": push_errors,
        "youtube_videos": yt_audit,
        "auto_linked": auto_linked,
        "pull_note": pull_note,
    }))
    .into_response()
}

/// Scan the configured local Outbox folder, automatically publishing any new video/audio files
/// into LocalPeer (and mirroring them outward if configured for push/bidirectional sync).
async fn api_sync_scan_outbox(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let (cfg, _) = load_sync_config(&state);
    if cfg.outbox_folder.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            "Configure an Outbox Auto-Sync Folder path in Sync Settings first.",
        )
            .into_response();
    }
    let dir = PathBuf::from(cfg.outbox_folder.trim());
    if !dir.is_dir() {
        return (StatusCode::BAD_REQUEST, "Outbox folder does not exist").into_response();
    }

    let self_ch = state.daemon.node().channel_id();
    let existing_titles: HashSet<String> = state
        .daemon
        .node()
        .store()
        .list_creations(&self_ch)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|e| e.payload.title.to_ascii_lowercase())
        .collect();

    let mut new_files = Vec::new();
    if let Ok(mut rd) = tokio::fs::read_dir(&dir).await {
        while let Ok(Some(entry)) = rd.next_entry().await {
            let p = entry.path();
            if p.is_file() && is_supported_batch_media(&p).is_some() {
                let title = clean_title_from_path(&p).to_ascii_lowercase();
                if !existing_titles.contains(&title) {
                    new_files.push(p);
                }
            }
        }
    }
    new_files.sort();
    let scanned_new = new_files.len();
    let (published, failed) = batch_publish_media_files(&state, new_files, vec![], "original").await;

    Json(serde_json::json!({
        "scanned_new": scanned_new,
        "published": published,
        "failed": failed,
    }))
    .into_response()
}

/// Persisted node-level network scaling settings stored in `<data_dir>/network_settings.json`.
///
/// Why persisted separately from `ChannelProfile`:
/// Relay topology (`default` vs. self-hosted `custom` `iroh-relay` URLs vs. `disabled`) is a
/// local transport setting read before `LocalPeerNode::start` boots the QUIC endpoint, whereas
/// `blossom_mirrors` lives on the creator's publicly signed `ChannelProfile`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PersistedNetworkSettings {
    /// `"default"` | `"custom"` | `"disabled"`
    #[serde(default)]
    pub relay_mode: String,
    /// Self-hosted or regional `iroh-relay` HTTPS/HTTP URLs used when `relay_mode == "custom"`.
    #[serde(default)]
    pub custom_relay_urls: Vec<String>,
    /// Privacy Mode: hide home IP by stripping direct IPv4/IPv6 UDP transports (`clear_ip_transports`).
    #[serde(default)]
    pub relay_only: bool,
}

/// Load persisted relay settings from `<data_dir>/network_settings.json` (defaults cleanly if missing).
pub fn load_persisted_network_settings(data_dir: &std::path::Path) -> PersistedNetworkSettings {
    let path = data_dir.join("network_settings.json");
    let mut cfg: PersistedNetworkSettings = std::fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();
    if cfg.relay_mode.trim().is_empty() {
        cfg.relay_mode = "default".to_string();
    }
    cfg
}

/// Convert persisted network settings into a `localpeer_node::RelaySetting` for node startup.
pub fn relay_setting_from_persisted(cfg: &PersistedNetworkSettings) -> localpeer_node::RelaySetting {
    match cfg.relay_mode.trim().to_ascii_lowercase().as_str() {
        "disabled" => localpeer_node::RelaySetting::Disabled,
        "custom" if !cfg.custom_relay_urls.is_empty() => {
            localpeer_node::RelaySetting::Custom(cfg.custom_relay_urls.clone())
        }
        _ => localpeer_node::RelaySetting::Default,
    }
}

fn save_persisted_network_settings(
    data_dir: &std::path::Path,
    cfg: &PersistedNetworkSettings,
) -> Result<(), String> {
    let path = data_dir.join("network_settings.json");
    let json = serde_json::to_string_pretty(cfg)
        .map_err(|e| format!("serialize network_settings.json: {e}"))?;
    localpeer_node::atomic_write_file(&path, json.as_bytes(), true)
        .map_err(|e| format!("write network_settings.json: {e}"))
}

#[derive(Deserialize)]
struct SaveNetworkSettingsReq {
    relay_mode: String,
    #[serde(default)]
    custom_relay_urls: Vec<String>,
    #[serde(default)]
    relay_only: bool,
    /// Optional so partial network-settings saves (e.g. toggling Privacy Mode alone) never
    /// accidentally overwrite saved Cloudflare R2 / Blossom fallback mirrors on `ChannelProfile`.
    #[serde(default)]
    blossom_mirrors: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct JoinTopicReq {
    topic: String,
}

async fn api_get_network_settings(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let node = state.daemon.node();
    let persisted = load_persisted_network_settings(node.data_dir());
    let active_relay = match node.relay_setting() {
        localpeer_node::RelaySetting::Disabled => "disabled".to_string(),
        localpeer_node::RelaySetting::Default => "default".to_string(),
        localpeer_node::RelaySetting::Custom(urls) => format!("custom ({})", urls.join(", ")),
    };
    let self_ch = node.channel_id();
    let blossom_mirrors = node
        .store()
        .get_channel_profile(&self_ch)
        .await
        .ok()
        .flatten()
        .map(|env| env.payload.blossom_mirrors)
        .unwrap_or_default();
    let subscribed_topics = node.subscribed_topics().await;

    Json(serde_json::json!({
        "relay_mode": persisted.relay_mode,
        "custom_relay_urls": persisted.custom_relay_urls,
        "relay_only": persisted.relay_only,
        "active_relay": active_relay,
        "active_relay_only": node.relay_only(),
        "blossom_mirrors": blossom_mirrors,
        "subscribed_topics": subscribed_topics,
    }))
}

async fn api_save_network_settings(
    State(state): State<Arc<UiState>>,
    Json(req): Json<SaveNetworkSettingsReq>,
) -> impl IntoResponse {
    let mode = req.relay_mode.trim().to_ascii_lowercase();
    if !matches!(mode.as_str(), "default" | "custom" | "disabled") {
        return (
            StatusCode::BAD_REQUEST,
            "relay_mode must be 'default', 'custom', or 'disabled'",
        )
            .into_response();
    }
    if req.relay_only && mode == "disabled" {
        return (
            StatusCode::BAD_REQUEST,
            "Privacy Mode (Relay-Only) requires Relay Mode to be 'Default' or 'Custom' (cannot be 'Disabled')",
        )
            .into_response();
    }

    let mut clean_relays = Vec::new();
    for raw in req.custom_relay_urls {
        let u = raw.trim().trim_end_matches('/').to_string();
        if u.is_empty() {
            continue;
        }
        let lower = u.to_ascii_lowercase();
        if !lower.starts_with("http://") && !lower.starts_with("https://") {
            return (
                StatusCode::BAD_REQUEST,
                format!("custom relay URL must start with https:// or http://: {u}"),
            )
                .into_response();
        }
        if !clean_relays.contains(&u) {
            clean_relays.push(u);
        }
    }
    if mode == "custom" && clean_relays.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            "Provide at least one https:// custom iroh-relay URL when relay_mode is 'custom'",
        )
            .into_response();
    }

    let node = state.daemon.node();
    let persisted = PersistedNetworkSettings {
        relay_mode: mode.clone(),
        custom_relay_urls: clean_relays.clone(),
        relay_only: req.relay_only,
    };
    if let Err(e) = save_persisted_network_settings(node.data_dir(), &persisted) {
        return (StatusCode::INTERNAL_SERVER_ERROR, e).into_response();
    }

    // Apply passive Blossom / Cloudflare R2 fallback mirrors live onto the signed ChannelProfile
    // ONLY when explicitly provided (preserving existing R2/Blossom mirrors on partial saves).
    let updated_mirrors = if let Some(mirrors) = req.blossom_mirrors {
        match node.set_blossom_mirrors(mirrors).await {
            Ok(env) => env.payload.blossom_mirrors,
            Err(e) => return (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
        }
    } else {
        node.store()
            .get_channel_profile(&node.channel_id())
            .await
            .ok()
            .flatten()
            .map(|p| p.payload.blossom_mirrors)
            .unwrap_or_default()
    };

    Json(serde_json::json!({
        "saved": true,
        "restart_required_for_relay": true,
        "relay_mode": mode,
        "custom_relay_urls": clean_relays,
        "relay_only": req.relay_only,
        "blossom_mirrors": updated_mirrors,
    }))
    .into_response()
}

async fn api_join_topic_mesh(
    State(state): State<Arc<UiState>>,
    Json(req): Json<JoinTopicReq>,
) -> impl IntoResponse {
    let node = state.daemon.node();
    match node.join_topic_mesh(&req.topic, vec![]).await {
        Ok(norm) => {
            let topics = node.subscribed_topics().await;
            Json(serde_json::json!({
                "joined": norm,
                "subscribed_topics": topics,
            }))
            .into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct StaticSiteExportReq {
    #[serde(default)]
    output_dir: Option<String>,
    #[serde(default)]
    public_base_url: Option<String>,
    #[serde(default)]
    bundle_media_max_mb: u64,
    #[serde(default)]
    ads_txt: Option<String>,
    #[serde(default)]
    web_banner_html: Option<String>,
}

#[derive(Deserialize)]
struct StaticSiteZipQuery {
    #[serde(default)]
    public_base_url: Option<String>,
    #[serde(default)]
    bundle_media_max_mb: u64,
}

/// Export the creator's public channel catalog into a ready-to-host static website directory
/// (`index.html`, `watch/<slug>.html` with OpenGraph cards, `rss.xml`, `sitemap.xml`, `.nojekyll`,
/// and `.well-known/localpeer.json`).
async fn api_export_static_site(
    State(state): State<Arc<UiState>>,
    Json(req): Json<StaticSiteExportReq>,
) -> impl IntoResponse {
    let node = state.daemon.node();
    let out_dir = match req
        .output_dir
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(custom) => PathBuf::from(custom),
        None => node.data_dir().join("static-site-export"),
    };
    let clean_base = normalize_optional_https_base(req.public_base_url.as_deref());
    let capped_mb = req.bundle_media_max_mb.min(100);
    match localpeerd::static_export::export_static_channel_site(
        node,
        localpeerd::static_export::StaticSiteExportOptions {
            output_dir: out_dir,
            public_base_url: clean_base,
            bundle_media_max_mb: capped_mb,
            ads_txt: req.ads_txt,
            web_banner_html: req.web_banner_html,
        },
    )
    .await
    {
        Ok(report) => (StatusCode::OK, Json(report)).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// 1-click browser download of the creator's exported static channel site as a `.zip` archive
/// ready to drag-and-drop onto Cloudflare Pages, Netlify, or GitHub Pages.
async fn api_export_static_site_zip(
    State(state): State<Arc<UiState>>,
    Query(q): Query<StaticSiteZipQuery>,
) -> impl IntoResponse {
    export_static_site_zip_inner(
        state,
        q.public_base_url,
        q.bundle_media_max_mb,
        None,
        None,
    )
    .await
}

/// POST variant supporting optional creator-supplied `ads.txt` and `web_banner_html` without
/// leaking multi-line snippets into URL query parameters.
async fn api_export_static_site_zip_post(
    State(state): State<Arc<UiState>>,
    Json(req): Json<StaticSiteExportReq>,
) -> impl IntoResponse {
    export_static_site_zip_inner(
        state,
        req.public_base_url,
        req.bundle_media_max_mb,
        req.ads_txt,
        req.web_banner_html,
    )
    .await
}

/// RAII cleanup guard ensuring temporary static-site ZIP staging folders are always deleted.
struct TempStageDirDrop(PathBuf);

impl Drop for TempStageDirDrop {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn export_static_site_zip_inner(
    state: Arc<UiState>,
    public_base_url: Option<String>,
    bundle_media_max_mb: u64,
    ads_txt: Option<String>,
    web_banner_html: Option<String>,
) -> Response {
    let node = state.daemon.node();
    // Stage into a unique temporary directory (deleted on drop) instead of overwriting the user's
    // persistent `<data_dir>/static-site-export` folder or racing with concurrent ZIP downloads (`W3-P1-3`).
    let seq = STATIC_ZIP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let stage_dir = std::env::temp_dir().join(format!(
        "localpeer-static-zip-{}-{seq}",
        std::process::id()
    ));
    let _cleanup_guard = TempStageDirDrop(stage_dir.clone());
    let clean_base = normalize_optional_https_base(public_base_url.as_deref());
    let capped_mb = bundle_media_max_mb.min(100);

    if let Err(e) = localpeerd::static_export::export_static_channel_site(
        node,
        localpeerd::static_export::StaticSiteExportOptions {
            output_dir: stage_dir.clone(),
            public_base_url: clean_base,
            bundle_media_max_mb: capped_mb,
            ads_txt,
            web_banner_html,
        },
    )
    .await
    {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }

    match localpeerd::static_export::zip_directory_to_bytes(&stage_dir) {
        Ok(bytes) => Response::builder()
            .status(StatusCode::OK)
            .header(header::CONTENT_TYPE, "application/zip")
            .header(
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"localpeer-channel-site.zip\"",
            )
            .body(Body::from(bytes))
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response()),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct SaveMirrorConfigReq {
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    mode: String,
    #[serde(default)]
    endpoint_url: String,
    #[serde(default)]
    bucket: String,
    #[serde(default)]
    region: String,
    #[serde(default)]
    public_base_url: String,
    #[serde(default)]
    access_key_id: String,
    /// When omitted or empty while updating other fields, preserves any previously saved secret.
    #[serde(default)]
    secret_access_key: String,
    #[serde(default)]
    auth_header: String,
    #[serde(default)]
    clear_secrets: bool,
}

/// Returns creator's auto-mirror configuration with secret keys strictly redacted.
async fn api_get_mirror_config(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let cfg = localpeerd::mirror_sync::load_mirror_upload_config(state.daemon.node().data_dir());
    let mode_str = match cfg.mode {
        localpeer_bridge::MirrorUploadMode::S3R2 => "s3_r2",
        localpeer_bridge::MirrorUploadMode::BlossomPut => "blossom_put",
    };
    Json(serde_json::json!({
        "enabled": cfg.enabled,
        "mode": mode_str,
        "endpoint_url": cfg.endpoint_url,
        "bucket": cfg.bucket,
        "region": if cfg.region.is_empty() { "auto" } else { cfg.region.as_str() },
        "public_base_url": cfg.public_base_url,
        "access_key_id": cfg.access_key_id,
        "has_secret_key": !cfg.secret_access_key.trim().is_empty(),
        "has_auth_header": !cfg.auth_header.trim().is_empty(),
    }))
}

/// Validates and saves `<data_dir>/mirror_upload.json` and automatically advertises
/// `public_base_url` in the creator's signed `ChannelProfile.blossom_mirrors` when enabled.
async fn api_save_mirror_config(
    State(state): State<Arc<UiState>>,
    Json(req): Json<SaveMirrorConfigReq>,
) -> impl IntoResponse {
    let node = state.daemon.node();
    let existing = localpeerd::mirror_sync::load_mirror_upload_config(node.data_dir());

    let mode = if req.mode.trim().eq_ignore_ascii_case("blossom_put") {
        localpeer_bridge::MirrorUploadMode::BlossomPut
    } else {
        localpeer_bridge::MirrorUploadMode::S3R2
    };

    let secret_access_key = if req.clear_secrets {
        String::new()
    } else if !req.secret_access_key.trim().is_empty() {
        req.secret_access_key.trim().to_string()
    } else {
        existing.secret_access_key
    };
    let auth_header = if req.clear_secrets {
        String::new()
    } else if !req.auth_header.trim().is_empty() {
        req.auth_header.trim().to_string()
    } else {
        existing.auth_header
    };
    let region = if req.region.trim().is_empty() {
        "auto".to_string()
    } else {
        req.region.trim().to_string()
    };

    let cfg = localpeer_bridge::MirrorUploadConfig {
        enabled: req.enabled,
        mode,
        endpoint_url: req.endpoint_url.trim().trim_end_matches('/').to_string(),
        bucket: req.bucket.trim().to_string(),
        region,
        public_base_url: req.public_base_url.trim().trim_end_matches('/').to_string(),
        access_key_id: req.access_key_id.trim().to_string(),
        secret_access_key,
        auth_header,
    };

    if cfg.enabled
        && let Err(e) = cfg.validate()
    {
        return (StatusCode::BAD_REQUEST, e.to_string()).into_response();
    }

    if let Err(e) = localpeerd::mirror_sync::save_mirror_upload_config(node.data_dir(), &cfg) {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }

    let mut advertised_mirrors = Vec::new();
    if cfg.enabled
        && let Ok(list) = localpeerd::mirror_sync::ensure_public_mirror_advertised(node, &cfg).await
    {
        advertised_mirrors = list;
    }

    Json(serde_json::json!({
        "saved": true,
        "enabled": cfg.enabled,
        "public_base_url": cfg.public_base_url,
        "blossom_mirrors": advertised_mirrors,
        "has_secret_key": !cfg.secret_access_key.is_empty(),
        "has_auth_header": !cfg.auth_header.is_empty(),
    }))
    .into_response()
}

/// 1-click backfill of all existing public videos, thumbnails, and captions in this vault
/// to the creator's configured Cloudflare R2 / S3 or Blossom mirror.
async fn api_mirror_sync_all(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let node = state.daemon.node();
    let cfg = localpeerd::mirror_sync::load_mirror_upload_config(node.data_dir());
    if let Err(e) = cfg.validate() {
        return (StatusCode::BAD_REQUEST, e.to_string()).into_response();
    }
    match localpeerd::mirror_sync::mirror_all_public_creations(node, &cfg).await {
        Ok(report) => (StatusCode::OK, Json(report)).into_response(),
        Err(e) => (StatusCode::BAD_GATEWAY, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct ReplaceMediaBody {
    slug: String,
    file_path: String,
    #[serde(default)]
    optimize_mode: String,
    #[serde(default)]
    duration_ms: Option<u64>,
}

/// Replace the primary video/audio file of an existing creation in-place while preserving its
/// permanent `slug`, comments, likes/dislikes, share links, and sponsor targets.
async fn api_replace_creation_media(
    State(state): State<Arc<UiState>>,
    Json(body): Json<ReplaceMediaBody>,
) -> impl IntoResponse {
    let slug = body.slug.trim();
    if slug.is_empty() {
        return (StatusCode::BAD_REQUEST, "slug is required").into_response();
    }
    let orig_media_path = PathBuf::from(body.file_path.trim());
    let (effective_media_path, encoder_used, opt_temp) =
        match maybe_optimize_media(&state, &orig_media_path, &body.optimize_mode).await {
            Ok(v) => v,
            Err(e) => return (StatusCode::BAD_REQUEST, e).into_response(),
        };

    let computed_phash = DefaultPerceptualHasher
        .compute_phash(&effective_media_path)
        .await
        .ok();

    let res = state
        .daemon
        .node()
        .replace_creation_media(slug, &effective_media_path, body.duration_ms, computed_phash)
        .await;

    cleanup_staged_upload(&state, &orig_media_path).await;
    if let Some(ref opt) = opt_temp {
        cleanup_staged_upload(&state, opt).await;
    }

    match res {
        Ok(env) => {
            // Re-mirror the new v2 blob automatically if creator has R2/Blossom auto-mirror enabled.
            let mirror_cfg =
                localpeerd::mirror_sync::load_mirror_upload_config(state.daemon.node().data_dir());
            let mut mirror_uploaded = 0usize;
            if mirror_cfg.enabled
                && env.payload.member_tier_key_id.is_none()
                && let Ok(rep) = localpeerd::mirror_sync::mirror_creation_blobs(
                    state.daemon.node(),
                    &mirror_cfg,
                    &env.payload,
                )
                .await
            {
                mirror_uploaded = rep.uploaded;
            }
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "slug": env.payload.slug,
                    "blob": env.payload.renditions[0].blob.to_hex(),
                    "byte_len": env.payload.renditions[0].byte_len,
                    "updated_at": env.payload.updated_at,
                    "encoder_used": encoder_used,
                    "mirror_uploaded": mirror_uploaded,
                })),
            )
                .into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

fn load_social_announce_config(data_dir: &StdPath) -> localpeer_bridge::SocialAnnounceConfig {
    let path = data_dir.join("social_announce.json");
    let Ok(raw) = std::fs::read_to_string(path) else {
        return localpeer_bridge::SocialAnnounceConfig::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

fn save_social_announce_config(
    data_dir: &StdPath,
    cfg: &localpeer_bridge::SocialAnnounceConfig,
) -> Result<(), String> {
    std::fs::create_dir_all(data_dir).map_err(|e| format!("create data_dir: {e}"))?;
    let path = data_dir.join("social_announce.json");
    let raw = serde_json::to_string_pretty(cfg)
        .map_err(|e| format!("serialize social_announce.json: {e}"))?;
    // Atomic write with restrictive `0600` permissions BEFORE writing Mastodon bearer token (`W3-P0-8`).
    localpeer_node::atomic_write_file(&path, raw.as_bytes(), true)
        .map_err(|e| format!("write social_announce.json: {e}"))?;
    Ok(())
}

#[derive(Deserialize)]
struct SaveSocialAnnounceReq {
    #[serde(default)]
    mastodon_instance_url: String,
    #[serde(default)]
    mastodon_access_token: String,
    #[serde(default)]
    visibility: String,
    #[serde(default)]
    public_base_url: String,
    #[serde(default)]
    auto_announce_on_publish: bool,
    #[serde(default)]
    clear_token: bool,
}

async fn api_get_social_announce_config(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let cfg = load_social_announce_config(state.daemon.node().data_dir());
    Json(serde_json::json!({
        "mastodon_instance_url": cfg.mastodon_instance_url,
        "has_mastodon_token": !cfg.mastodon_access_token.trim().is_empty(),
        "visibility": if cfg.visibility.is_empty() { "public" } else { cfg.visibility.as_str() },
        "public_base_url": cfg.public_base_url,
        "auto_announce_on_publish": cfg.auto_announce_on_publish,
    }))
}

async fn api_save_social_announce_config(
    State(state): State<Arc<UiState>>,
    Json(req): Json<SaveSocialAnnounceReq>,
) -> impl IntoResponse {
    let data_dir = state.daemon.node().data_dir();
    let existing = load_social_announce_config(data_dir);
    let token = if req.clear_token {
        String::new()
    } else if !req.mastodon_access_token.trim().is_empty() {
        req.mastodon_access_token.trim().to_string()
    } else {
        existing.mastodon_access_token
    };
    let visibility = match req.visibility.trim().to_ascii_lowercase().as_str() {
        "unlisted" => "unlisted".to_string(),
        "private" => "private".to_string(),
        _ => "public".to_string(),
    };
    let cfg = localpeer_bridge::SocialAnnounceConfig {
        mastodon_instance_url: req.mastodon_instance_url.trim().trim_end_matches('/').to_string(),
        mastodon_access_token: token,
        visibility,
        public_base_url: req.public_base_url.trim().trim_end_matches('/').to_string(),
        auto_announce_on_publish: req.auto_announce_on_publish,
    };
    if !cfg.mastodon_instance_url.is_empty()
        && let Err(e) = cfg.validate_mastodon()
    {
        return (StatusCode::BAD_REQUEST, e.to_string()).into_response();
    }
    if let Err(e) = save_social_announce_config(data_dir, &cfg) {
        return (StatusCode::INTERNAL_SERVER_ERROR, e).into_response();
    }
    Json(serde_json::json!({
        "saved": true,
        "has_mastodon_token": !cfg.mastodon_access_token.is_empty(),
        "mastodon_instance_url": cfg.mastodon_instance_url,
        "auto_announce_on_publish": cfg.auto_announce_on_publish,
    }))
    .into_response()
}

#[derive(Deserialize)]
struct PostSocialAnnounceReq {
    slug: String,
    #[serde(default)]
    post_to_mastodon: bool,
    #[serde(default)]
    custom_message: Option<String>,
}

/// Generates 1-click Bluesky/Mastodon/X share intents for `slug` and optionally posts live
/// to the creator's configured Mastodon/Fediverse account (`POST /api/v1/statuses`).
async fn api_post_social_announce(
    State(state): State<Arc<UiState>>,
    Json(req): Json<PostSocialAnnounceReq>,
) -> impl IntoResponse {
    let node = state.daemon.node();
    let self_ch = node.channel_id();
    let Ok(Some(env)) = node.store().get_creation(&self_ch, req.slug.trim()) else {
        return (StatusCode::NOT_FOUND, "creation not found").into_response();
    };
    let cfg = load_social_announce_config(node.data_dir());
    let watch_url = if !cfg.public_base_url.trim().is_empty() {
        format!(
            "{}/watch/{}",
            cfg.public_base_url.trim().trim_end_matches('/'),
            env.payload.slug
        )
    } else {
        let blob_hex = env
            .payload
            .renditions
            .first()
            .map(|r| r.blob.to_hex())
            .unwrap_or_default();
        format!("{SHARE_LINK_BASE}{}/{blob_hex}", self_ch.to_hex())
    };

    let intents = localpeer_bridge::build_share_intents(
        &env.payload.title,
        &watch_url,
        &env.payload.tags,
    );
    let message = req
        .custom_message
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| intents.text.clone());

    let mastodon_receipt = if req.post_to_mastodon {
        match localpeer_bridge::MastodonAnnouncer::new()
            .post_status(&cfg, &message)
            .await
        {
            Ok(r) => Some(r),
            Err(e) => return (StatusCode::BAD_GATEWAY, e.to_string()).into_response(),
        }
    } else {
        None
    };

    Json(serde_json::json!({
        "watch_url": watch_url,
        "intents": intents,
        "mastodon_receipt": mastodon_receipt,
    }))
    .into_response()
}

fn normalize_optional_https_base(raw: Option<&str>) -> Option<String> {
    let s = raw?.trim().trim_end_matches('/');
    if s.is_empty() {
        return None;
    }
    if s.starts_with("https://") || s.starts_with("http://") {
        Some(s.to_string())
    } else {
        Some(format!("https://{s}"))
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// === v0.5.2 Zero-Server Safety Suite (Family PIN Mode, Composable Safety Labelers, Mute & Refusal Lists) ===

fn safety_policy_redacted_json(policy: &localpeer_node::LocalSafetyPolicy) -> serde_json::Value {
    let labelers: Vec<serde_json::Value> = policy
        .subscribed_labelers
        .iter()
        .map(|env| {
            serde_json::json!({
                "author": env.author.to_hex(),
                "list_name": env.payload.list_name,
                "description": env.payload.description,
                "entry_count": env.payload.entries.len(),
                "seq": env.payload.seq,
            })
        })
        .collect();
    serde_json::json!({
        "safe_mode_default": policy.safe_mode_default,
        "wot_ranking_enabled": policy.wot_ranking_enabled,
        "watch_privately": policy.watch_privately,
        "family_mode_enabled": policy.family_mode_enabled,
        "has_family_pin": policy.has_family_pin(),
        "family_allowlist": policy.family_allowlist,
        "family_hide_comments": policy.family_hide_comments,
        "family_disable_global_search": policy.family_disable_global_search,
        "muted_channels": policy.muted_channels,
        "refused_blobs": policy.refused_blobs,
        "refused_phashes": policy.refused_phashes,
        "subscribed_labelers": labelers,
    })
}

async fn api_get_safety_policy(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let policy = state.daemon.node().load_safety_policy();
    Json(safety_policy_redacted_json(&policy))
}

#[derive(Deserialize)]
struct SaveSafetyPolicyReq {
    safe_mode_default: Option<bool>,
    wot_ranking_enabled: Option<bool>,
    watch_privately: Option<bool>,
    muted_channels: Option<Vec<String>>,
    refused_blobs: Option<Vec<String>>,
    refused_phashes: Option<Vec<String>>,
}

async fn api_save_safety_policy(
    State(state): State<Arc<UiState>>,
    Json(req): Json<SaveSafetyPolicyReq>,
) -> impl IntoResponse {
    let mut policy = state.daemon.node().load_safety_policy();
    if policy.family_mode_enabled {
        return (
            StatusCode::FORBIDDEN,
            "Unlock Family Mode with your PIN before modifying global safety settings",
        )
            .into_response();
    }
    if let Some(v) = req.safe_mode_default {
        policy.safe_mode_default = v;
    }
    if let Some(v) = req.wot_ranking_enabled {
        policy.wot_ranking_enabled = v;
    }
    if let Some(v) = req.watch_privately {
        policy.watch_privately = v;
    }
    if let Some(list) = req.muted_channels {
        policy.muted_channels = localpeer_node::normalize_hex_list(list);
    }
    if let Some(list) = req.refused_blobs {
        policy.refused_blobs = localpeer_node::normalize_hex_list(list);
    }
    if let Some(list) = req.refused_phashes {
        policy.refused_phashes = localpeer_node::normalize_hex_list(list);
    }
    if let Err(e) = state.daemon.node().save_safety_policy(&policy) {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    Json(safety_policy_redacted_json(&policy)).into_response()
}

#[derive(Deserialize)]
struct FamilyModeReq {
    enable: bool,
    pin: String,
    #[serde(default)]
    allowlist: Vec<String>,
    #[serde(default = "default_true")]
    hide_comments: bool,
    #[serde(default = "default_true")]
    disable_global_search: bool,
}

async fn api_set_family_mode(
    State(state): State<Arc<UiState>>,
    Json(req): Json<FamilyModeReq>,
) -> impl IntoResponse {
    let mut policy = state.daemon.node().load_safety_policy();
    if req.enable {
        // Security boundary (`W3-P0-3`): NEVER allow overwriting a locked Family Mode PIN or
        // allowlist without unlocking with the existing PIN first!
        if policy.family_mode_enabled {
            return (
                StatusCode::FORBIDDEN,
                "Family Mode is already locked. Unlock it with your current PIN before modifying the PIN or allowlist.",
            )
                .into_response();
        }
        if let Err(e) = policy.enable_family_mode(
            &req.pin,
            req.allowlist,
            req.hide_comments,
            req.disable_global_search,
        ) {
            return (StatusCode::BAD_REQUEST, e.to_string()).into_response();
        }
    } else if let Err(e) = policy.disable_family_mode(&req.pin) {
        return (StatusCode::FORBIDDEN, e.to_string()).into_response();
    }
    if let Err(e) = state.daemon.node().save_safety_policy(&policy) {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    Json(safety_policy_redacted_json(&policy)).into_response()
}

#[derive(Deserialize)]
struct MuteChannelReq {
    channel_id: String,
    #[serde(default = "default_true")]
    muted: bool,
}

async fn api_mute_channel(
    State(state): State<Arc<UiState>>,
    Json(req): Json<MuteChannelReq>,
) -> impl IntoResponse {
    let Ok(ch) = ChannelId::from_hex(req.channel_id.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid 64-hex channel_id").into_response();
    };
    let hex = ch.to_hex();
    let mut policy = state.daemon.node().load_safety_policy();
    if policy.family_mode_enabled {
        return (
            StatusCode::FORBIDDEN,
            "Unlock Family Mode with your PIN before modifying muted channels",
        )
            .into_response();
    }
    if req.muted {
        if !policy.muted_channels.contains(&hex) {
            policy.muted_channels.push(hex);
        }
    } else {
        policy.muted_channels.retain(|c| c != &hex);
    }
    if let Err(e) = state.daemon.node().save_safety_policy(&policy) {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    Json(safety_policy_redacted_json(&policy)).into_response()
}

#[derive(Deserialize)]
struct RefuseBlobReq {
    blob_hash: String,
    #[serde(default = "default_true")]
    refused: bool,
}

async fn api_refuse_blob(
    State(state): State<Arc<UiState>>,
    Json(req): Json<RefuseBlobReq>,
) -> impl IntoResponse {
    let Ok(bh) = BlobHash::from_hex(req.blob_hash.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid 64-hex blob_hash").into_response();
    };
    let hex = bh.to_hex();
    let mut policy = state.daemon.node().load_safety_policy();
    if policy.family_mode_enabled {
        return (
            StatusCode::FORBIDDEN,
            "Unlock Family Mode with your PIN before modifying refused blobs",
        )
            .into_response();
    }
    if req.refused {
        if !policy.refused_blobs.contains(&hex) {
            policy.refused_blobs.push(hex);
        }
    } else {
        policy.refused_blobs.retain(|b| b != &hex);
    }
    if let Err(e) = state.daemon.node().save_safety_policy(&policy) {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    Json(safety_policy_redacted_json(&policy)).into_response()
}

#[derive(Deserialize)]
struct ImportLabelerReq {
    envelope_json: String,
}

async fn api_import_safety_labeler(
    State(state): State<Arc<UiState>>,
    Json(req): Json<ImportLabelerReq>,
) -> impl IntoResponse {
    let env: SignedEnvelope<localpeer_proto::SafetyLabelList> =
        match serde_json::from_str(req.envelope_json.trim()) {
            Ok(e) => e,
            Err(e) => {
                return (
                    StatusCode::BAD_REQUEST,
                    format!("invalid SafetyLabelList JSON: {e}"),
                )
                    .into_response();
            }
        };
    let mut policy = state.daemon.node().load_safety_policy();
    if policy.family_mode_enabled {
        return (
            StatusCode::FORBIDDEN,
            "Unlock Family Mode with your PIN before modifying Safety Labelers",
        )
            .into_response();
    }
    if let Err(e) = policy.import_signed_labeler(env) {
        return (
            StatusCode::BAD_REQUEST,
            format!("SafetyLabelList signature verification failed: {e}"),
        )
            .into_response();
    }
    if let Err(e) = state.daemon.node().save_safety_policy(&policy) {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    Json(safety_policy_redacted_json(&policy)).into_response()
}

#[derive(Deserialize)]
struct RemoveLabelerReq {
    author: String,
}

async fn api_remove_safety_labeler(
    State(state): State<Arc<UiState>>,
    Json(req): Json<RemoveLabelerReq>,
) -> impl IntoResponse {
    let mut policy = state.daemon.node().load_safety_policy();
    if policy.family_mode_enabled {
        return (
            StatusCode::FORBIDDEN,
            "Unlock Family Mode with your PIN before modifying Safety Labelers",
        )
            .into_response();
    }
    policy.remove_labeler_by_author(&req.author);
    if let Err(e) = state.daemon.node().save_safety_policy(&policy) {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    Json(safety_policy_redacted_json(&policy)).into_response()
}

#[derive(Deserialize)]
struct SignLabelerReq {
    list_name: String,
    #[serde(default)]
    description: String,
    target_channel: Option<String>,
    target_blob: Option<String>,
    kind: String,
    #[serde(default)]
    reason: String,
}

async fn api_sign_safety_labeler(
    State(state): State<Arc<UiState>>,
    Json(req): Json<SignLabelerReq>,
) -> impl IntoResponse {
    let Some(label_kind) = localpeer_proto::SafetyLabelKind::parse_loose(&req.kind) else {
        return (StatusCode::BAD_REQUEST, "invalid safety label kind").into_response();
    };
    let mut entries = Vec::new();
    if let Some(ch_raw) = req.target_channel.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let Ok(ch) = ChannelId::from_hex(ch_raw) else {
            return (StatusCode::BAD_REQUEST, "invalid target_channel hex").into_response();
        };
        entries.push(localpeer_proto::SafetyLabelEntry {
            target: localpeer_proto::SafetyLabelTarget::Channel(ch),
            kind: label_kind,
            reason: req.reason.trim().to_string(),
        });
    }
    if let Some(b_raw) = req.target_blob.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let Ok(bh) = BlobHash::from_hex(b_raw) else {
            return (StatusCode::BAD_REQUEST, "invalid target_blob hex").into_response();
        };
        entries.push(localpeer_proto::SafetyLabelEntry {
            target: localpeer_proto::SafetyLabelTarget::Blob(bh),
            kind: label_kind,
            reason: req.reason.trim().to_string(),
        });
    }
    if entries.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            "provide target_channel and/or target_blob",
        )
            .into_response();
    }
    let list = localpeer_proto::SafetyLabelList {
        list_name: if req.list_name.trim().is_empty() {
            "Community Safety Pack".to_string()
        } else {
            req.list_name.trim().to_string()
        },
        description: req.description.trim().to_string(),
        entries,
        seq: unix_now(),
    };
    match state.daemon.node().sign_safety_label_list(list) {
        Ok(env) => Json(env).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

// === v0.5.2 Zero-Server Encrypted Multi-Device Sync HTTP APIs ===

#[derive(Deserialize)]
struct DeviceSyncExportReq {
    passphrase: String,
}

async fn api_device_sync_export(
    State(state): State<Arc<UiState>>,
    Json(req): Json<DeviceSyncExportReq>,
) -> impl IntoResponse {
    match state
        .daemon
        .node()
        .export_encrypted_sync_bundle(&req.passphrase)
        .await
    {
        Ok(bundle) => Json(bundle).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct DeviceSyncImportReq {
    passphrase: String,
    bundle_json: String,
}

async fn api_device_sync_import(
    State(state): State<Arc<UiState>>,
    Json(req): Json<DeviceSyncImportReq>,
) -> impl IntoResponse {
    let bundle: localpeer_node::EncryptedSyncBundle =
        match serde_json::from_str(req.bundle_json.trim()) {
            Ok(b) => b,
            Err(e) => {
                return (
                    StatusCode::BAD_REQUEST,
                    format!("invalid .lpsync bundle JSON: {e}"),
                )
                    .into_response();
            }
        };
    match state
        .daemon
        .node()
        .import_encrypted_sync_bundle(&bundle, &req.passphrase)
        .await
    {
        Ok(rep) => Json(rep).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct PairCreateReq {
    #[serde(default)]
    device_name: String,
    #[serde(default)]
    role: String,
}

async fn api_device_sync_pair_create(
    State(state): State<Arc<UiState>>,
    Json(req): Json<PairCreateReq>,
) -> impl IntoResponse {
    let role = localpeer_proto::DeviceSubKeyRole::parse_loose(&req.role)
        .unwrap_or(localpeer_proto::DeviceSubKeyRole::ViewerSync);
    match state
        .daemon
        .node()
        .create_ephemeral_pairing_offer(req.device_name, role)
        .await
    {
        Ok(offer) => Json(offer).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct PairRedeemReq {
    pairing_code: String,
    #[serde(default)]
    expected_sas: Option<String>,
}

async fn api_device_sync_pair_redeem(
    State(state): State<Arc<UiState>>,
    Json(req): Json<PairRedeemReq>,
) -> impl IntoResponse {
    match state
        .daemon
        .node()
        .redeem_ephemeral_pairing_code(&req.pairing_code, req.expected_sas.as_deref())
        .await
    {
        Ok(rep) => Json(rep).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

async fn api_device_sync_list_devices(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let now = unix_now();
    let devices: Vec<serde_json::Value> = state
        .daemon
        .node()
        .list_device_subkeys()
        .into_iter()
        .map(|g| {
            let active = localpeer_proto::is_device_grant_active(&g, now);
            serde_json::json!({
                "root_channel": g.payload.root_channel.to_hex(),
                "device_key": g.payload.device_key.to_hex(),
                "device_name": g.payload.device_name,
                "role": g.payload.role.as_str(),
                "issued_at": g.payload.issued_at,
                "expires_at": g.payload.expires_at,
                "revoked": g.payload.revoked,
                "active": active,
                "seq": g.payload.seq,
            })
        })
        .collect();
    Json(serde_json::json!({ "devices": devices }))
}

#[derive(Deserialize)]
struct AuthorizeDeviceReq {
    device_key: String,
    #[serde(default)]
    device_name: String,
    #[serde(default)]
    role: String,
    #[serde(default = "default_365")]
    valid_days: u64,
}

fn default_365() -> u64 {
    365
}

async fn api_device_sync_authorize_device(
    State(state): State<Arc<UiState>>,
    Json(req): Json<AuthorizeDeviceReq>,
) -> impl IntoResponse {
    let Ok(key) = ChannelId::from_hex(req.device_key.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid 64-hex device_key").into_response();
    };
    let role = localpeer_proto::DeviceSubKeyRole::parse_loose(&req.role)
        .unwrap_or(localpeer_proto::DeviceSubKeyRole::ViewerSync);
    match state
        .daemon
        .node()
        .authorize_device_subkey(key, req.device_name, role, req.valid_days)
    {
        Ok(env) => Json(serde_json::json!({
            "authorized": true,
            "device_key": env.payload.device_key.to_hex(),
            "device_name": env.payload.device_name,
            "seq": env.payload.seq,
        }))
        .into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct RevokeDeviceReq {
    device_key: String,
}

async fn api_device_sync_revoke_device(
    State(state): State<Arc<UiState>>,
    Json(req): Json<RevokeDeviceReq>,
) -> impl IntoResponse {
    let Ok(key) = ChannelId::from_hex(req.device_key.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid 64-hex device_key").into_response();
    };
    match state.daemon.node().revoke_device_subkey(key) {
        Ok(env) => Json(serde_json::json!({
            "revoked": true,
            "device_key": env.payload.device_key.to_hex(),
            "seq": env.payload.seq,
        }))
        .into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

// === v0.6.0 Web-of-Trust Curated Links & Swarm-Seeded Offline Knowledge Packs APIs ===

#[derive(Deserialize)]
struct WotSearchQuery {
    #[serde(default)]
    q: String,
    #[serde(default)]
    include_unverified: bool,
    #[serde(default = "default_wot_limit")]
    limit: usize,
}

fn default_wot_limit() -> usize {
    12
}

async fn api_wot_search(
    State(state): State<Arc<UiState>>,
    Query(query): Query<WotSearchQuery>,
) -> impl IntoResponse {
    let safety = state.daemon.node().load_safety_policy();
    if safety.family_mode_enabled && safety.family_disable_global_search {
        return Json(serde_json::json!({
            "links": [],
            "knowledge_hits": [],
            "query_ms": 0.0,
            "pack_count": 0,
            "link_count": 0,
            "family_mode_blocked": true,
        }))
        .into_response();
    }

    let t0 = std::time::Instant::now();
    let node = state.daemon.node();
    let self_ch = node.channel_id();
    let links = node.list_curated_links();
    let packs = node.list_search_packs();
    let limit = query.limit.clamp(1, 50);

    let (direct_subs, two_hop) = node.wot_follow_graph().await;
    let curated_hits = localpeer_ai::search_curated_links_wot(
        &links,
        &query.q,
        limit,
        query.include_unverified,
        |author| localpeer_node::resolve_wot_tier(&self_ch, &direct_subs, &two_hop, author),
    )
    .unwrap_or_default();

    let mut knowledge_hits = Vec::new();
    let q_trimmed = query.q.trim();
    if !q_trimmed.is_empty() {
        let data_dir = node.data_dir();
        for env in &packs {
            let zip_path = localpeer_node::search_pack_zip_path(data_dir, &env.payload);
            if !zip_path.exists() {
                continue;
            }
            let mount_dir = localpeer_node::search_pack_mount_dir(data_dir, &env.payload);
            // Reuse cached `Arc<MountedKnowledgePack>` instead of re-opening Tantivy on every
            // search query (`W3-P1-4`).
            let cached_pack = { state.mounted_packs.read().await.get(&mount_dir).cloned() };
            let pack = match cached_pack {
                Some(p) => Some(p),
                None => {
                    let z = zip_path.clone();
                    let m = mount_dir.clone();
                    let pslug = env.payload.pack_slug.clone();
                    let ptitle = env.payload.title.clone();
                    match tokio::task::spawn_blocking(move || {
                        localpeer_ai::MountedKnowledgePack::extract_and_mount(
                            &z, &m, &pslug, &ptitle,
                        )
                    })
                    .await
                    .ok()
                    .and_then(|r| r.ok())
                    {
                        Some(mounted) => {
                            let arc = Arc::new(mounted);
                            let mut map = state.mounted_packs.write().await;
                            if map.len() >= 32 {
                                map.clear();
                            }
                            map.insert(mount_dir, arc.clone());
                            Some(arc)
                        }
                        None => None,
                    }
                }
            };
            if let Some(pack) = pack
                && let Ok(mut hits) = pack.search(q_trimmed, limit)
            {
                knowledge_hits.append(&mut hits);
            }
        }
        knowledge_hits.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        knowledge_hits.truncate(limit);
    }

    let query_ms = t0.elapsed().as_secs_f64() * 1000.0;
    Json(serde_json::json!({
        "links": curated_hits,
        "knowledge_hits": knowledge_hits,
        "query_ms": (query_ms * 100.0).round() / 100.0,
        "pack_count": packs.len(),
        "link_count": links.iter().filter(|l| l.payload.endorsed).count(),
    }))
    .into_response()
}

async fn api_wot_list_links(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let links = state.daemon.node().list_curated_links();
    Json(serde_json::json!({ "links": links }))
}

#[derive(Deserialize)]
struct EndorseLinkReq {
    url: String,
    title: String,
    #[serde(default)]
    snippet: String,
    #[serde(default)]
    tags: Vec<String>,
}

async fn api_wot_endorse_link(
    State(state): State<Arc<UiState>>,
    Json(req): Json<EndorseLinkReq>,
) -> impl IntoResponse {
    match state
        .daemon
        .node()
        .endorse_curated_link(&req.url, req.title, req.snippet, req.tags)
    {
        Ok(env) => Json(env).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct RetractLinkReq {
    link_id: String,
}

async fn api_wot_retract_link(
    State(state): State<Arc<UiState>>,
    Json(req): Json<RetractLinkReq>,
) -> impl IntoResponse {
    let Ok(bh) = BlobHash::from_hex(req.link_id.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid 64-hex link_id").into_response();
    };
    match state.daemon.node().retract_curated_link(bh) {
        Ok(env) => Json(env).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct ImportLinksReq {
    envelopes_json: String,
}

async fn api_wot_import_links(
    State(state): State<Arc<UiState>>,
    Json(req): Json<ImportLinksReq>,
) -> impl IntoResponse {
    let trimmed = req.envelopes_json.trim();
    let parsed: Vec<SignedEnvelope<localpeer_proto::CuratedLinkEntry>> =
        if trimmed.starts_with('[') {
            match serde_json::from_str(trimmed) {
                Ok(v) => v,
                Err(e) => {
                    return (StatusCode::BAD_REQUEST, format!("invalid curated links JSON array: {e}"))
                        .into_response();
                }
            }
        } else {
            match serde_json::from_str::<SignedEnvelope<localpeer_proto::CuratedLinkEntry>>(trimmed) {
                Ok(one) => vec![one],
                Err(e) => {
                    return (StatusCode::BAD_REQUEST, format!("invalid curated link JSON: {e}"))
                        .into_response();
                }
            }
        };
    match state.daemon.node().import_curated_links(parsed) {
        Ok(merged) => Json(serde_json::json!({ "merged": merged })).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

async fn api_wot_list_packs(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let packs = state.daemon.node().list_search_packs();
    Json(serde_json::json!({ "packs": packs }))
}

#[derive(Deserialize)]
struct BuildPackReq {
    source_path: String,
    pack_slug: String,
    title: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    base_url: Option<String>,
    #[serde(default)]
    topics: Vec<String>,
    #[serde(default)]
    source_license: String,
}

async fn api_wot_build_pack(
    State(state): State<Arc<UiState>>,
    Json(req): Json<BuildPackReq>,
) -> impl IntoResponse {
    let src = PathBuf::from(req.source_path.trim());
    if !src.exists() {
        return (StatusCode::BAD_REQUEST, "source_path does not exist").into_response();
    }
    let node = state.daemon.node();
    let tmp_zip = node
        .data_dir()
        .join(localpeer_node::SEARCH_PACKS_DIR)
        .join(format!("build-{}.zip", unix_now()));
    let (doc_count, _bytes) = match localpeer_ai::build_knowledge_pack_from_path(
        &src,
        req.base_url.as_deref(),
        &tmp_zip,
    ) {
        Ok(r) => r,
        Err(e) => return (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    };
    let pub_res = node
        .publish_search_pack(
            req.pack_slug,
            req.title,
            req.description,
            req.topics,
            req.source_license,
            doc_count,
            &tmp_zip,
        )
        .await;
    let _ = tokio::fs::remove_file(&tmp_zip).await;
    match pub_res {
        Ok(env) => {
            // Pre-mount read-only immediately so search is instant on first query.
            let zip_path = localpeer_node::search_pack_zip_path(node.data_dir(), &env.payload);
            let mount_dir = localpeer_node::search_pack_mount_dir(node.data_dir(), &env.payload);
            let _ = localpeer_ai::MountedKnowledgePack::extract_and_mount(
                &zip_path,
                &mount_dir,
                &env.payload.pack_slug,
                &env.payload.title,
            );
            Json(env).into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct InstallPackReq {
    manifest_json: String,
    #[serde(default)]
    peer_ticket: Option<String>,
}

async fn api_wot_install_pack(
    State(state): State<Arc<UiState>>,
    Json(req): Json<InstallPackReq>,
) -> impl IntoResponse {
    let env: SignedEnvelope<localpeer_proto::SearchPackManifest> =
        match serde_json::from_str(req.manifest_json.trim()) {
            Ok(e) => e,
            Err(e) => {
                return (
                    StatusCode::BAD_REQUEST,
                    format!("invalid SearchPackManifest JSON: {e}"),
                )
                    .into_response();
            }
        };
    let node = state.daemon.node();
    match node
        .install_search_pack(env.clone(), req.peer_ticket.as_deref())
        .await
    {
        Ok(zip_path) => {
            let mount_dir = localpeer_node::search_pack_mount_dir(node.data_dir(), &env.payload);
            if let Err(e) = localpeer_ai::MountedKnowledgePack::extract_and_mount(
                &zip_path,
                &mount_dir,
                &env.payload.pack_slug,
                &env.payload.title,
            ) {
                return (
                    StatusCode::BAD_REQUEST,
                    format!("pack extracted/mounted with error: {e}"),
                )
                    .into_response();
            }
            Json(serde_json::json!({
                "installed": true,
                "pack_slug": env.payload.pack_slug,
                "title": env.payload.title,
                "doc_count": env.payload.doc_count,
                "archive_blob": env.payload.archive_blob.to_hex(),
            }))
            .into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
struct ViewReceiptReq {
    creator: String,
    slug: String,
    watch_secs: u32,
    #[serde(default)]
    duration_ms: Option<u64>,
}

/// Emits a privacy-preserving, unlinkable per-video `ViewReceipt` after `>= 30s` (or `>= 50%`
/// of a short clip) of active playback — automatically skipped when `watch_privately` is enabled.
async fn api_emit_view_receipt(
    State(state): State<Arc<UiState>>,
    Json(req): Json<ViewReceiptReq>,
) -> impl IntoResponse {
    let Ok(creator) = ChannelId::from_hex(req.creator.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid creator hex").into_response();
    };
    let slug = req.slug.trim().to_string();
    if slug.is_empty() {
        return (StatusCode::BAD_REQUEST, "slug required").into_response();
    }
    match state
        .daemon
        .node()
        .emit_view_receipt_and_sync(creator, slug, req.watch_secs, req.duration_ms)
        .await
    {
        Ok(Some((env, delivered))) => Json(serde_json::json!({
            "recorded": true,
            "delivered_to_creator": delivered,
            "unlinkable_key": env.author.to_hex(),
        }))
        .into_response(),
        Ok(None) => Json(serde_json::json!({
            "recorded": false,
            "reason": "watch_privately_or_below_threshold",
        }))
        .into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}
