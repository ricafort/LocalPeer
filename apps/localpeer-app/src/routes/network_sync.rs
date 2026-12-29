//! Updates, LAN mobile companion, seedbox, NIP-71, articles, disputes, domain verify, syndication & static export.

#![allow(unused_imports)]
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
use crate::*;
use crate::dto::*;
use crate::middleware::*;
use crate::persistence::*;
use crate::routes::safety_wot::*;
use crate::routes::social_live::*;
use crate::routes::studio_core::*;

#[derive(Deserialize)]
pub(crate) struct VerifyUpdateBody {
    /// JSON-serialized `SignedEnvelope<ReleaseManifest>`.
    pub(crate) manifest_json: String,
    /// Pinned 64-hex trusted Ed25519 release signing public key.
    pub(crate) trusted_release_key_hex: String,
    /// Optional target triple override (defaults to current host triple).
    #[serde(default)]
    pub(crate) target_triple: Option<String>,
    /// Optional local downloaded file path (GitHub Releases HTTPS rail).
    #[serde(default)]
    pub(crate) artifact_path: Option<String>,
    /// Optional 64-hex peer ChannelId to fetch the artifact blob from via `iroh-blobs` (P2P rail).
    #[serde(default)]
    pub(crate) peer_hex: Option<String>,
}

/// Cryptographically verify & stage a dual-rail release artifact (`Ed25519` + exact `BLAKE3`
/// length/hash check via `verify_release_artifact`) from either local disk or P2P `iroh-blobs`.
pub(crate) async fn api_verify_update(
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
pub(crate) fn detect_lan_ipv4() -> String {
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
pub(crate) struct LanPinLimiter {
    pub(crate) failed_attempts: u32,
    pub(crate) locked_until: Option<std::time::Instant>,
}

#[derive(Clone)]
pub(crate) struct LanState {
    pub(crate) ui: Arc<UiState>,
    pub(crate) pin: String,
    pub(crate) session_token: String,
    pub(crate) pin_limiter: Arc<std::sync::Mutex<LanPinLimiter>>,
}

#[derive(Deserialize)]
pub(crate) struct LanAuthQuery {
    #[serde(default)]
    pub(crate) pin: String,
}

pub(crate) enum LanAuthOutcome {
    Authorized,
    Unauthorized,
    RateLimited,
}

/// Read-only Mobile/Tablet LAN Companion UI gated by a rotating 6-digit pairing PIN.
pub(crate) async fn lan_mobile_home(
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

pub(crate) async fn lan_mobile_videos(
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

pub(crate) async fn lan_mobile_blob(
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

pub(crate) async fn api_lan_pair_status(State(state): State<Arc<UiState>>) -> impl IntoResponse {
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
pub(crate) struct LanPairToggleBody {
    pub(crate) enabled: bool,
}

pub(crate) async fn api_lan_pair_toggle(
    State(state): State<Arc<UiState>>,
    Json(body): Json<LanPairToggleBody>,
) -> impl IntoResponse {
    let mut guard = state.lan_companion.lock().await;
    if !body.enabled {
        if let Some(running) = guard.take() {
            running.handle.abort();
            let _ = running.handle.await;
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

pub(crate) async fn api_seedbox_status(State(state): State<Arc<UiState>>) -> impl IntoResponse {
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
pub(crate) struct SeedboxPairBody {
    pub(crate) target: String,
}

pub(crate) async fn api_seedbox_pair(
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

/// Returns the active home-ISP upload bandwidth cap and current session upload byte count.
pub(crate) async fn api_bandwidth_get(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let kbps = state.daemon.node().max_upload_kbps();
    Json(serde_json::json!({
        "max_upload_kbps": kbps,
        "max_upload_mbps": kbps / 1_000,
        "bytes_uploaded": state.daemon.node().bytes_uploaded(),
    }))
}

#[derive(Deserialize)]
pub(crate) struct BandwidthSetBody {
    #[serde(default)]
    pub(crate) max_upload_kbps: Option<u64>,
    #[serde(default)]
    pub(crate) max_upload_mbps: Option<u64>,
}

/// Updates and persists the home-ISP upload bandwidth cap (`0` = unlimited).
pub(crate) async fn api_bandwidth_set(
    State(state): State<Arc<UiState>>,
    Json(body): Json<BandwidthSetBody>,
) -> impl IntoResponse {
    let kbps = match (body.max_upload_kbps, body.max_upload_mbps) {
        (Some(k), _) => k,
        (None, Some(m)) => m.saturating_mul(1_000),
        (None, None) => {
            return (
                StatusCode::BAD_REQUEST,
                "provide max_upload_kbps or max_upload_mbps (0 = unlimited)",
            )
                .into_response();
        }
    };
    match state.daemon.node().set_max_upload_kbps(kbps) {
        Ok(()) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "max_upload_kbps": kbps,
                "max_upload_mbps": kbps / 1_000,
                "bytes_uploaded": state.daemon.node().bytes_uploaded(),
            })),
        )
            .into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// Helper resolving an explicit `target` or falling back to the saved `remote_seedbox_target`.
fn resolve_seedbox_rpc_target(
    state: &UiState,
    explicit: Option<&str>,
) -> Result<(ChannelId, localpeer_node::RemoteSeedboxClient), (StatusCode, String)> {
    let resolved = explicit
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            state
                .daemon
                .node()
                .store()
                .get_setting("remote_seedbox_target")
                .ok()
                .flatten()
                .filter(|s| !s.trim().is_empty())
        })
        .ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                "no remote seedbox target provided or paired".to_string(),
            )
        })?;
    state
        .daemon
        .node()
        .remote_rpc_client(&resolved)
        .map_err(|e| (StatusCode::BAD_REQUEST, e.to_string()))
}

#[derive(Default, Deserialize)]
pub(crate) struct SeedboxRpcTargetBody {
    #[serde(default)]
    pub(crate) target: Option<String>,
}

pub(crate) async fn api_seedbox_rpc_status(
    State(state): State<Arc<UiState>>,
    Json(body): Json<SeedboxRpcTargetBody>,
) -> Response {
    let (_ch, client) = match resolve_seedbox_rpc_target(&state, body.target.as_deref()) {
        Ok(pair) => pair,
        Err(err) => return err.into_response(),
    };
    match client.status().await {
        Ok(st) => Json(st).into_response(),
        Err(e) => (StatusCode::BAD_GATEWAY, e.to_string()).into_response(),
    }
}

#[derive(Default, Deserialize)]
pub(crate) struct SeedboxRpcCreationsBody {
    #[serde(default)]
    pub(crate) target: Option<String>,
    #[serde(default)]
    pub(crate) channel_hex: Option<String>,
    #[serde(default = "default_rpc_limit")]
    pub(crate) limit: u32,
}

fn default_rpc_limit() -> u32 {
    50
}

pub(crate) async fn api_seedbox_rpc_creations(
    State(state): State<Arc<UiState>>,
    Json(body): Json<SeedboxRpcCreationsBody>,
) -> Response {
    let (_ch, client) = match resolve_seedbox_rpc_target(&state, body.target.as_deref()) {
        Ok(pair) => pair,
        Err(err) => return err.into_response(),
    };
    match client.list_creations(body.channel_hex, body.limit).await {
        Ok(items) => Json(serde_json::json!({ "items": items })).into_response(),
        Err(e) => (StatusCode::BAD_GATEWAY, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct SeedboxRpcSettingsBody {
    #[serde(default)]
    pub(crate) target: Option<String>,
    pub(crate) budget_gb: u64,
    #[serde(default = "default_true")]
    pub(crate) auto_pin_enabled: bool,
    #[serde(default)]
    pub(crate) max_upload_kbps: Option<u64>,
}

fn default_true() -> bool {
    true
}

pub(crate) async fn api_seedbox_rpc_settings(
    State(state): State<Arc<UiState>>,
    Json(body): Json<SeedboxRpcSettingsBody>,
) -> Response {
    let (_ch, client) = match resolve_seedbox_rpc_target(&state, body.target.as_deref()) {
        Ok(pair) => pair,
        Err(err) => return err.into_response(),
    };
    let budget_bytes = body.budget_gb.clamp(1, 500) * 1024 * 1024 * 1024;
    match client
        .update_vault_settings(budget_bytes, body.auto_pin_enabled, body.max_upload_kbps)
        .await
    {
        Ok(res) => Json(res).into_response(),
        Err(e) => (StatusCode::BAD_GATEWAY, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct SeedboxRpcMirrorBody {
    #[serde(default)]
    pub(crate) target: Option<String>,
    pub(crate) channel: String,
    #[serde(default = "default_true")]
    pub(crate) auto_pin: bool,
}

pub(crate) async fn api_seedbox_rpc_mirror(
    State(state): State<Arc<UiState>>,
    Json(body): Json<SeedboxRpcMirrorBody>,
) -> Response {
    let (_ch, client) = match resolve_seedbox_rpc_target(&state, body.target.as_deref()) {
        Ok(pair) => pair,
        Err(err) => return err.into_response(),
    };
    match client.mirror_channel(body.channel, body.auto_pin).await {
        Ok(res) => Json(res).into_response(),
        Err(e) => (StatusCode::BAD_GATEWAY, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct SeedboxRpcUnmirrorBody {
    #[serde(default)]
    pub(crate) target: Option<String>,
    pub(crate) channel_hex: String,
}

pub(crate) async fn api_seedbox_rpc_unmirror(
    State(state): State<Arc<UiState>>,
    Json(body): Json<SeedboxRpcUnmirrorBody>,
) -> Response {
    let (_ch, client) = match resolve_seedbox_rpc_target(&state, body.target.as_deref()) {
        Ok(pair) => pair,
        Err(err) => return err.into_response(),
    };
    match client.unmirror_channel(body.channel_hex).await {
        Ok(removed) => Json(serde_json::json!({ "unmirrored": removed })).into_response(),
        Err(e) => (StatusCode::BAD_GATEWAY, e.to_string()).into_response(),
    }
}

pub(crate) async fn api_seedbox_rpc_disputes(
    State(state): State<Arc<UiState>>,
    Json(body): Json<SeedboxRpcTargetBody>,
) -> Response {
    let (_ch, client) = match resolve_seedbox_rpc_target(&state, body.target.as_deref()) {
        Ok(pair) => pair,
        Err(err) => return err.into_response(),
    };
    match client.list_disputes().await {
        Ok(items) => Json(serde_json::json!({ "items": items })).into_response(),
        Err(e) => (StatusCode::BAD_GATEWAY, e.to_string()).into_response(),
    }
}

/// Export an owned creation as an interoperable Nostr NIP-71 (`kind: 21`) event template +
/// Blossom SHA-256 digest for optional cross-protocol censorship resistance.
pub(crate) async fn api_export_nip71(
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
pub(crate) struct PublishPostBody {
    pub(crate) title: String,
    pub(crate) body_md: String,
    #[serde(default)]
    pub(crate) tags: Vec<String>,
    #[serde(default)]
    pub(crate) thumbnail_path: Option<String>,
}

/// Publish a text/Markdown Community Post or Devlog (`MediaKind::Article`) directly without
/// needing a video file, indexing its full Markdown text into local `tantivy` search.
pub(crate) async fn api_publish_post(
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
pub(crate) async fn api_article_body(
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
pub(crate) async fn api_download_asset(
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
pub(crate) struct AddRenditionBody {
    pub(crate) slug: String,
    pub(crate) label: String,
    pub(crate) file_path: String,
    #[serde(default)]
    pub(crate) width: Option<u32>,
    #[serde(default)]
    pub(crate) height: Option<u32>,
}

/// Attach an additional quality rendition (e.g. `"720p"`, `"1080p"`) to an owned video so viewers
/// get a seamless quality selector dropdown inside the Watch Page player.
pub(crate) async fn api_add_rendition(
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
pub(crate) async fn api_list_disputes(State(state): State<Arc<UiState>>) -> impl IntoResponse {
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
pub(crate) struct SubmitDisputeBody {
    pub(crate) target_creator: String,
    pub(crate) target_blob: String,
    pub(crate) target_slug: String,
    pub(crate) claimant_name: String,
    pub(crate) claimant_contact: String,
    pub(crate) claim_summary: String,
    #[serde(default)]
    pub(crate) evidence_url: Option<String>,
}

/// Submit a signed human-to-human `DisputeNotice` (never bans any account or auto-deletes blobs).
pub(crate) async fn api_submit_dispute(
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

    match state
        .daemon
        .node()
        .submit_dispute_notice(
            target_creator,
            target_blob,
            body.target_slug.trim().to_string(),
            claimant_name,
            claimant_contact,
            claim_summary,
            evidence_url,
        )
        .await
    {
        Ok((id, _, delivered)) => (
            StatusCode::OK,
            Json(serde_json::json!({ "dispute_id": id.to_hex(), "delivered": delivered })),
        )
            .into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct ResolveDisputeBody {
    pub(crate) dispute_id: String,
    pub(crate) resolved: bool,
}

pub(crate) async fn api_resolve_dispute(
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

/// Live DNS-over-HTTPS TXT lookup for `_localpeer.<host>` (`v=lp1; id=<64-hex>`).
///
/// Why Cloudflare DoH JSON: requires zero extra OS/C DNS crates while letting Option B
/// (Custom Domain DNS TXT) verify live in 1 click from Windows, macOS, and Linux.
pub(crate) async fn check_live_dns_txt(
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
pub(crate) struct DomainKitQuery {
    #[serde(default)]
    pub(crate) domain: String,
}

/// Generate a 1-click Layer-2 Domain Verification Kit (`.well-known/localpeer.json`, DNS TXT record,
/// and Markdown README identity badge) so any creator can lock down their official channel name.
pub(crate) async fn api_domain_verify_kit(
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
pub(crate) struct DomainVerifyCheckBody {
    pub(crate) domain: String,
    #[serde(default)]
    pub(crate) channel_id: Option<String>,
    /// Optional loopback-only base URL (`http://127.0.0.1:<port>`) for 100% offline testing.
    #[serde(default)]
    pub(crate) custom_base_url: Option<String>,
    /// Optional raw DNS TXT string (`v=lp1; id=...`) for offline DNS verification tests.
    #[serde(default)]
    pub(crate) dns_txt_override: Option<String>,
}

/// Cryptographically verify a channel's Layer-2 identity binding via:
/// 1. GitHub README (`github.com/<owner>` or `github.com/<owner>/<repo>`),
/// 2. Website / GitHub Project Pages (`/.well-known/localpeer.json`), OR
/// 3. Live DNS TXT (`_localpeer.<host>` -> `v=lp1; id=<channel_id>`).
pub(crate) async fn api_domain_verify_check(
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
pub(crate) struct SyncConfigDto {
    /// `"localpeer_to_youtube"` | `"youtube_to_localpeer"` | `"bidirectional"`
    pub(crate) direction: String,
    pub(crate) youtube_channel_id: String,
    pub(crate) upload_api_base_url: String,
    pub(crate) has_bearer_token: bool,
    pub(crate) outbox_folder: String,
}

pub(crate) async fn api_sync_get_config(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let (dto, _) = load_sync_config(&state);
    Json(dto)
}

#[derive(Deserialize)]
pub(crate) struct SaveSyncConfigBody {
    #[serde(default)]
    pub(crate) direction: String,
    #[serde(default)]
    pub(crate) youtube_channel_id: String,
    #[serde(default)]
    pub(crate) upload_api_base_url: String,
    #[serde(default)]
    pub(crate) bearer_token: Option<String>,
    #[serde(default)]
    pub(crate) clear_bearer_token: bool,
    #[serde(default)]
    pub(crate) outbox_folder: String,
}

pub(crate) async fn api_sync_save_config(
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
pub(crate) async fn push_single_creation_to_target(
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
pub(crate) struct PushVideoBody {
    pub(crate) slug: String,
    #[serde(default = "default_privacy_unlisted")]
    pub(crate) privacy_status: String,
    #[serde(default)]
    pub(crate) dry_run: bool,
}

/// Per-video sync (`LocalPeer -> External YouTube / BYO Target`): mirrors one chosen creation.
pub(crate) async fn api_sync_push_video(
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
pub(crate) struct LinkVideoBody {
    pub(crate) slug: String,
    #[serde(default)]
    pub(crate) youtube_video_id: Option<String>,
}

/// Per-video manual link/unlink connecting an existing LocalPeer creation to a YouTube video ID.
pub(crate) async fn api_sync_link_video(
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
pub(crate) struct RunSyncBody {
    #[serde(default)]
    pub(crate) direction: Option<String>,
    #[serde(default)]
    pub(crate) feed_url_override: Option<String>,
    #[serde(default)]
    pub(crate) dry_run: bool,
    #[serde(default = "default_privacy_unlisted")]
    pub(crate) privacy_status: String,
}

/// Execute channel-wide sync in the chosen direction:
/// - `localpeer_to_youtube`: pushes all un-mirrored LocalPeer videos to the configured target.
/// - `youtube_to_localpeer`: polls the channel's unauthenticated Atom RSS feed, auto-links title
///   matches, and audits which YouTube videos are Backed Up vs. Missing Locally.
/// - `bidirectional`: runs both directions in one click!
pub(crate) async fn api_sync_run(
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
pub(crate) async fn api_sync_scan_outbox(State(state): State<Arc<UiState>>) -> impl IntoResponse {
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

#[derive(Deserialize)]
pub(crate) struct SaveNetworkSettingsReq {
    pub(crate) relay_mode: String,
    #[serde(default)]
    pub(crate) custom_relay_urls: Vec<String>,
    #[serde(default)]
    pub(crate) relay_only: bool,
    /// Optional so partial network-settings saves (e.g. toggling Privacy Mode alone) never
    /// accidentally overwrite saved Cloudflare R2 / Blossom fallback mirrors on `ChannelProfile`.
    #[serde(default)]
    pub(crate) blossom_mirrors: Option<Vec<String>>,
}

#[derive(Deserialize)]
pub(crate) struct JoinTopicReq {
    pub(crate) topic: String,
}

pub(crate) async fn api_get_network_settings(State(state): State<Arc<UiState>>) -> impl IntoResponse {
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

pub(crate) async fn api_save_network_settings(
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

pub(crate) async fn api_join_topic_mesh(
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
pub(crate) struct StaticSiteExportReq {
    #[serde(default)]
    pub(crate) output_dir: Option<String>,
    #[serde(default)]
    pub(crate) public_base_url: Option<String>,
    #[serde(default)]
    pub(crate) bundle_media_max_mb: u64,
    #[serde(default)]
    pub(crate) ads_txt: Option<String>,
    #[serde(default)]
    pub(crate) web_banner_html: Option<String>,
}

#[derive(Deserialize)]
pub(crate) struct StaticSiteZipQuery {
    #[serde(default)]
    pub(crate) public_base_url: Option<String>,
    #[serde(default)]
    pub(crate) bundle_media_max_mb: u64,
}

/// Export the creator's public channel catalog into a ready-to-host static website directory
/// (`index.html`, `watch/<slug>.html` with OpenGraph cards, `rss.xml`, `sitemap.xml`, `.nojekyll`,
/// and `.well-known/localpeer.json`).
pub(crate) async fn api_export_static_site(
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
pub(crate) async fn api_export_static_site_zip(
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
pub(crate) async fn api_export_static_site_zip_post(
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
pub(crate) struct TempStageDirDrop(PathBuf);

impl Drop for TempStageDirDrop {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub(crate) async fn export_static_site_zip_inner(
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
pub(crate) struct SaveMirrorConfigReq {
    #[serde(default)]
    pub(crate) enabled: bool,
    #[serde(default)]
    pub(crate) mode: String,
    #[serde(default)]
    pub(crate) endpoint_url: String,
    #[serde(default)]
    pub(crate) bucket: String,
    #[serde(default)]
    pub(crate) region: String,
    #[serde(default)]
    pub(crate) public_base_url: String,
    #[serde(default)]
    pub(crate) access_key_id: String,
    /// When omitted or empty while updating other fields, preserves any previously saved secret.
    #[serde(default)]
    pub(crate) secret_access_key: String,
    #[serde(default)]
    pub(crate) auth_header: String,
    #[serde(default)]
    pub(crate) clear_secrets: bool,
}

/// Returns creator's auto-mirror configuration with secret keys strictly redacted.
pub(crate) async fn api_get_mirror_config(State(state): State<Arc<UiState>>) -> impl IntoResponse {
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
pub(crate) async fn api_save_mirror_config(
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
pub(crate) async fn api_mirror_sync_all(State(state): State<Arc<UiState>>) -> impl IntoResponse {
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
pub(crate) struct ReplaceMediaBody {
    pub(crate) slug: String,
    pub(crate) file_path: String,
    #[serde(default)]
    pub(crate) optimize_mode: String,
    #[serde(default)]
    pub(crate) duration_ms: Option<u64>,
}

/// Replace the primary video/audio file of an existing creation in-place while preserving its
/// permanent `slug`, comments, likes/dislikes, share links, and sponsor targets.
pub(crate) async fn api_replace_creation_media(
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

    let mut computed_phash = DefaultPerceptualHasher
        .compute_phash(&effective_media_path)
        .await
        .ok();
    // When structural pHash is unavailable, fall back to decoded DCT + audio energy provenance.
    if computed_phash.is_none() {
        let dur_secs = body.duration_ms.unwrap_or(0) as f64 / 1000.0;
        let sample_ts = if dur_secs >= 4.0 {
            vec![dur_secs * 0.25, dur_secs * 0.75]
        } else {
            vec![0.0]
        };
        if let Ok(fp) = FfmpegMediaPipeline::default()
            .compute_decoded_fingerprint(&effective_media_path, &sample_ts)
            .await
            && (!fp.visual_dct_hashes.is_empty() || fp.audio_energy_hash.is_some())
        {
            computed_phash = Some(fp.combined_hash());
        }
    }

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

#[derive(Deserialize)]
pub(crate) struct SaveSocialAnnounceReq {
    #[serde(default)]
    pub(crate) mastodon_instance_url: String,
    #[serde(default)]
    pub(crate) mastodon_access_token: String,
    #[serde(default)]
    pub(crate) visibility: String,
    #[serde(default)]
    pub(crate) public_base_url: String,
    #[serde(default)]
    pub(crate) auto_announce_on_publish: bool,
    #[serde(default)]
    pub(crate) clear_token: bool,
}

pub(crate) async fn api_get_social_announce_config(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let cfg = load_social_announce_config(state.daemon.node().data_dir());
    Json(serde_json::json!({
        "mastodon_instance_url": cfg.mastodon_instance_url,
        "has_mastodon_token": !cfg.mastodon_access_token.trim().is_empty(),
        "visibility": if cfg.visibility.is_empty() { "public" } else { cfg.visibility.as_str() },
        "public_base_url": cfg.public_base_url,
        "auto_announce_on_publish": cfg.auto_announce_on_publish,
    }))
}

pub(crate) async fn api_save_social_announce_config(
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
    let raw_public_base = req.public_base_url.trim().trim_end_matches('/');
    let public_base_url = if raw_public_base.is_empty() {
        String::new()
    } else {
        match sanitize_public_base_url(raw_public_base) {
            Some(clean) => clean,
            None => {
                return (
                    StatusCode::BAD_REQUEST,
                    "public_base_url must be a valid https:// URL (or loopback http://127.0.0.1 / http://localhost for local testing) with no credentials, query, or fragment",
                )
                    .into_response();
            }
        }
    };
    let cfg = localpeer_bridge::SocialAnnounceConfig {
        mastodon_instance_url: req.mastodon_instance_url.trim().trim_end_matches('/').to_string(),
        mastodon_access_token: token,
        visibility,
        public_base_url,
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
        "public_base_url": cfg.public_base_url,
        "visibility": cfg.visibility,
        "auto_announce_on_publish": cfg.auto_announce_on_publish,
    }))
    .into_response()
}

#[derive(Deserialize)]
pub(crate) struct PostSocialAnnounceReq {
    pub(crate) slug: String,
    #[serde(default)]
    pub(crate) post_to_mastodon: bool,
    #[serde(default)]
    pub(crate) custom_message: Option<String>,
}

/// Generates 1-click Bluesky/Mastodon/X share intents for `slug` and optionally posts live
/// to the creator's configured Mastodon/Fediverse account (`POST /api/v1/statuses`).
pub(crate) async fn api_post_social_announce(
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

/// Inspect whether the vault's Ed25519 key lives inside the OS keyring or `0600` `identity.key`.
pub(crate) async fn api_identity_storage(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let info = localpeerd::inspect_identity_storage(state.daemon.node().data_dir());
    Json(info).into_response()
}

/// Migrate `<vault>/identity.key` into OS secure storage (Windows Credential Manager / macOS Keychain / Linux keyutils).
pub(crate) async fn api_identity_protect_keyring(
    State(state): State<Arc<UiState>>,
) -> impl IntoResponse {
    let dir = state.daemon.node().data_dir().to_path_buf();
    match tokio::task::spawn_blocking(move || localpeerd::migrate_identity_to_keyring(&dir)).await {
        Ok(Ok(info)) => Json(info).into_response(),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// Export an OS-keyring-protected identity back to `<vault>/identity.key` (`0600`) for Docker/NAS portability.
pub(crate) async fn api_identity_export_file(
    State(state): State<Arc<UiState>>,
) -> impl IntoResponse {
    let dir = state.daemon.node().data_dir().to_path_buf();
    match tokio::task::spawn_blocking(move || localpeerd::export_keyring_to_file(&dir)).await {
        Ok(Ok(info)) => Json(info).into_response(),
        Ok(Err(e)) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}
