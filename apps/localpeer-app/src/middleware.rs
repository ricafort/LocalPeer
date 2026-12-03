//! HTTP loopback security middleware, DNS-rebinding & CSRF origin guards, CSP headers,
//! URL/URI validation, and LAN mobile companion PIN lockout protection.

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
use crate::routes::network_sync::*;

/// Strict same-origin CSRF guard, DNS-rebinding `Host` guard, PNA preflight handler, and
/// security headers applied to every response.
///
/// Exception: Strictly read-only `GET`/`OPTIONS` on `/api/health` and `/api/resolve-youtube`
/// allow probes from the GitHub Pages `#watch` launcher and the MV3 Companion extension
/// (`Origin` allowlisted), while ALL mutating routes and sensitive reads remain 100% locked
/// down to the exact bound loopback origin.
pub(crate) async fn security_middleware(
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

pub(crate) fn apply_studio_security_headers(headers: &mut axum::http::HeaderMap) {
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    // Hardened CSP (`W6-P3-3`): `script-src 'self'` drops `'unsafe-inline'` permanently now that
    // all Studio JavaScript is served as static `/assets/app.js` with zero inline event handlers.
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(
            "default-src 'self'; img-src 'self' blob: data:; media-src 'self' http://127.0.0.1:* blob:; style-src 'self' 'unsafe-inline'; script-src 'self'; connect-src 'self' http://127.0.0.1:*; frame-ancestors 'none'; object-src 'none'; base-uri 'self'",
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
pub(crate) fn is_allowed_companion_origin(origin: &str, bound_port: Option<u16>) -> bool {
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

pub(crate) fn is_hex64(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(crate) const LAN_MAX_PIN_FAILURES: u32 = 5;

pub(crate) const LAN_LOCKOUT_SECS: u64 = 60;

/// Constant-time byte slice equality preventing timing leaks on LAN PINs and session tokens.
pub(crate) fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub(crate) fn check_lan_authorization(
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
pub(crate) async fn lan_security_middleware(req: Request, next: Next) -> Response {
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
