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

#![allow(unused_imports)]

pub mod dto;
pub mod middleware;
pub mod persistence;
pub mod routes;

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::path::{Path as StdPath, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::{self as axum_middleware, Next};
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

pub use crate::dto::{
    NormalizedVerificationTarget, normalize_domain_name, normalize_verification_target,
    normalize_youtube_video_id,
};
pub use crate::middleware::{
    is_allowed_bound_host, is_allowed_bound_loopback_origin, is_allowed_loopback_origin,
    is_safe_external_url, parse_localpeer_uri,
};
pub use crate::persistence::{
    PersistedNetworkSettings, load_persisted_network_settings, relay_setting_from_persisted,
};
pub use crate::routes::social_live::{
    is_autostart_enabled, is_newer_semver, set_autostart_enabled,
};

use crate::dto::*;
use crate::middleware::*;
use crate::persistence::*;
use crate::routes::network_sync::*;
use crate::routes::safety_wot::*;
use crate::routes::social_live::*;
use crate::routes::studio_core::*;

/// Embedded clean-room Studio, Discover & Cinema Player HTML shell (`W6-P3-3`).
pub const STUDIO_INDEX_HTML: &str = include_str!("../ui/index.html");

/// Embedded static CSS served at `/assets/app.css` so the UI avoids monolithic inline styles.
pub const STUDIO_APP_CSS: &str = include_str!("../ui/assets/app.css");

/// Embedded static JS served at `/assets/app.js` so Studio CSP can drop `script-src 'unsafe-inline'` permanently.
pub const STUDIO_APP_JS: &str = include_str!("../ui/assets/app.js");

/// Embedded native ES modules served strictly from `/assets/modules/{name}` (zero FS reads / zero path traversal).
pub const STUDIO_JS_MODULES: &[(&str, &str)] = &[
    ("utils.js", include_str!("../ui/assets/modules/utils.js")),
    (
        "seedbox_bandwidth.js",
        include_str!("../ui/assets/modules/seedbox_bandwidth.js"),
    ),
    (
        "recovery.js",
        include_str!("../ui/assets/modules/recovery.js"),
    ),
    (
        "safety_suite.js",
        include_str!("../ui/assets/modules/safety_suite.js"),
    ),
    (
        "device_sync.js",
        include_str!("../ui/assets/modules/device_sync.js"),
    ),
    (
        "wot_packs.js",
        include_str!("../ui/assets/modules/wot_packs.js"),
    ),
    (
        "publish_syndication.js",
        include_str!("../ui/assets/modules/publish_syndication.js"),
    ),
    ("state.js", include_str!("../ui/assets/modules/state.js")),
    (
        "upload_wizard.js",
        include_str!("../ui/assets/modules/upload_wizard.js"),
    ),
    (
        "earn_hub.js",
        include_str!("../ui/assets/modules/earn_hub.js"),
    ),
    (
        "live_studio.js",
        include_str!("../ui/assets/modules/live_studio.js"),
    ),
    (
        "playlists_memberships.js",
        include_str!("../ui/assets/modules/playlists_memberships.js"),
    ),
    (
        "watch_player.js",
        include_str!("../ui/assets/modules/watch_player.js"),
    ),
    (
        "channel_library.js",
        include_str!("../ui/assets/modules/channel_library.js"),
    ),
    (
        "discover.js",
        include_str!("../ui/assets/modules/discover.js"),
    ),
    (
        "studio_dashboard.js",
        include_str!("../ui/assets/modules/studio_dashboard.js"),
    ),
];

async fn serve_js_module(Path(name): Path<String>) -> Response {
    for (mod_name, body) in STUDIO_JS_MODULES {
        if *mod_name == name {
            return (
                [(
                    header::CONTENT_TYPE,
                    "application/javascript; charset=utf-8",
                )],
                *body,
            )
                .into_response();
        }
    }
    StatusCode::NOT_FOUND.into_response()
}

/// Public privacy-preserving GitHub Pages deep-link launcher base URL.
pub(crate) const SHARE_LINK_BASE: &str = "https://ricafort.github.io/LocalPeer/#watch/";

/// Maximum image upload/fetch size (10 MiB) for thumbnails, avatars, and channel banners.
pub(crate) const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;

/// Maximum `.vtt` caption upload/fetch size (2 MiB).
pub(crate) const MAX_CAPTION_BYTES: usize = 2 * 1024 * 1024;

/// Maximum text lengths enforced at the API boundary to prevent abuse or memory spikes.
/// Why 256 KiB for `MAX_DESC_BYTES`: 50× YouTube's 5,000-character description limit so
/// investigative, technical, and educational creators can embed complete Markdown citations,
/// bibliography tables, code snippets, and timestamped show notes right beneath their videos.
pub(crate) const MAX_TITLE_CHARS: usize = 200;

pub(crate) const MAX_DESC_BYTES: usize = 256 * 1024;

pub(crate) const MAX_COMMENT_BYTES: usize = 4 * 1024;

pub(crate) const MAX_BIO_BYTES: usize = 2 * 1024;

pub(crate) const MAX_TAGS: usize = 16;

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

pub(crate) struct RunningRtmpIngest {
    pub(crate) ingest: FfmpegLiveIngest,
    pub(crate) watcher: tokio::task::JoinHandle<()>,
}

pub(crate) struct RunningLanCompanion {
    pub(crate) url: String,
    pub(crate) pin: String,
    pub(crate) handle: tokio::task::JoinHandle<()>,
}

/// Monotonic counters preventing same-second filename collisions for staged uploads and zip exports.
pub(crate) static UPLOAD_STAGE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub(crate) static STATIC_ZIP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub(crate) struct UiState {
    pub(crate) daemon: LocalDaemon,
    pub(crate) search: Arc<TantivySearchIndex>,
    pub(crate) top_encoder: Option<String>,
    pub(crate) imported_subs: RwLock<Vec<ImportedSubscription>>,
    pub(crate) verified_domains: RwLock<HashMap<ChannelId, String>>,
    pub(crate) rtmp_ingest: tokio::sync::Mutex<Option<RunningRtmpIngest>>,
    pub(crate) lan_companion: tokio::sync::Mutex<Option<RunningLanCompanion>>,
    pub(crate) shutdown_tx: Option<tokio::sync::watch::Sender<bool>>,
    /// Shared HTTP client with connection pooling and timeouts (reused across LAN proxy,
    /// domain verification, and update checks instead of allocating per request).
    pub(crate) http_client: reqwest::Client,
    /// In-memory cache of extracted `MountedKnowledgePack` instances keyed by mount directory
    /// so repeated searches never re-open/re-extract Tantivy indices on every query.
    pub(crate) mounted_packs: RwLock<HashMap<PathBuf, Arc<localpeer_ai::MountedKnowledgePack>>>,
    /// Exact bound loopback port (when served via `serve_local_shell*`), used to block DNS
    /// rebinding and cross-port loopback CSRF.
    pub(crate) bound_port: Option<u16>,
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

pub(crate) async fn build_studio_router_internal(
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
        .route(
            "/assets/app.css",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    STUDIO_APP_CSS,
                )
            }),
        )
        .route(
            "/assets/app.js",
            get(|| async {
                (
                    [(
                        header::CONTENT_TYPE,
                        "application/javascript; charset=utf-8",
                    )],
                    STUDIO_APP_JS,
                )
            }),
        )
        .route("/assets/modules/{name}", get(serve_js_module))
        .route("/api/health", get(api_health))
        .route("/api/resolve-watch", get(api_resolve_watch))
        .route("/api/resolve-youtube", get(api_resolve_youtube))
        .route("/api/live/streams", get(api_live_streams))
        .route("/api/live/start", post(api_live_start))
        .route("/api/live/end", post(api_live_end))
        .route("/api/live/segments/{creator}/{slug}", get(api_live_segments))
        .route("/api/live/events/{creator}/{slug}", get(api_live_events_sse))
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
        .route("/api/network/bandwidth", get(api_bandwidth_get).post(api_bandwidth_set))
        .route("/api/seedbox/rpc/status", post(api_seedbox_rpc_status))
        .route("/api/seedbox/rpc/creations", post(api_seedbox_rpc_creations))
        .route("/api/seedbox/rpc/settings", post(api_seedbox_rpc_settings))
        .route("/api/seedbox/rpc/mirror", post(api_seedbox_rpc_mirror))
        .route("/api/seedbox/rpc/unmirror", post(api_seedbox_rpc_unmirror))
        .route("/api/seedbox/rpc/disputes", post(api_seedbox_rpc_disputes))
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
        .route("/api/identity/storage", get(api_identity_storage))
        .route(
            "/api/identity/protect-keyring",
            post(api_identity_protect_keyring),
        )
        .route("/api/identity/export-file", post(api_identity_export_file))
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
        .route("/api/safety/block-and-report", post(api_block_and_report_illegal))
        .route("/api/safety/scan-visual-frame", post(api_scan_visual_frame))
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
        .layer(axum_middleware::from_fn_with_state(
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
        let _ = disc_bg.await;
        stop_running_rtmp(&state).await;
        if let Some(running) = state.lan_companion.lock().await.take() {
            running.handle.abort();
            let _ = running.handle.await;
        }
        // Always shut down the daemon/node in place instead of gating on `Arc::try_unwrap(state)`:
        // a brief lingering HTTP keep-alive connection task can hold a second `Arc<UiState>` clone
        // after `server.await`, which previously skipped `Router::shutdown` + `FsStore::shutdown`
        // and left redb's OS file lock held on Windows/macOS during immediate restarts.
        let _ = state.daemon.shutdown_in_place().await;
    });
    Ok((addr, handle))
}
