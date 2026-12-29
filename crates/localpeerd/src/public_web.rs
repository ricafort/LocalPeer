//! Optional read-only public web watch server (`localpeerd start --public-web <bind>`).
//!
//! Why this exists (closing the viewer-friction & SEO gap with PeerTube without central servers):
//! A creator running `localpeerd` on a Mini PC, NAS, or VPS (often behind Cloudflare Tunnel or
//! Caddy/Nginx) can opt into `--public-web 0.0.0.0:8080` to serve:
//! - `GET /` — Clean public channel gallery of non-members-only videos.
//! - `GET /watch/{slug}` — Instant iPhone/Chrome HTML5 `<video>` playback with OpenGraph
//!   (`og:title`, `og:description`, `og:image`, `twitter:card`) social preview cards and a
//!   1-click `localpeer://watch/...` P2P upgrade link.
//! - `GET /media/{blob_hex}` — HTTP `206 Partial Content` streaming strictly allowlisted to
//!   blobs referenced by public (non-members-only) creations or public channel avatars/banners.
//! - `GET /rss.xml` — Standard RSS 2.0 feed for RSS readers, podcasts, and Fediverse bridges.
//!
//! Security boundary:
//! Strictly read-only. Never exposes Studio admin endpoints, `LP1-...` recovery keys,
//! `LP_PASS1` membership passes, or encrypted members-only blobs.

use std::collections::HashSet;
use std::net::SocketAddr;

use axum::Router;
use axum::body::Body;
use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use localpeer_node::{LocalPeerNode, NodeError, ReplicaStore, SqliteReplicaStore};
use localpeer_proto::{
    BlobHash, ChannelId, ChannelProfile, CreationManifest, MediaKind, SignedEnvelope,
    format_handle,
};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

/// Shared state for the read-only public web watch server.
///
/// Why clone only `ChannelId` + `SqliteReplicaStore` + `gateway_base_url` instead of holding
/// an owned `LocalPeerNode`: lets callers cleanly call `LocalDaemon::shutdown(self)` while
/// the public web task reads published metadata and streams blobs through the loopback gateway.
#[derive(Clone)]
struct PublicWebState {
    channel_id: ChannelId,
    data_dir: std::path::PathBuf,
    store: SqliteReplicaStore,
    live_reader: localpeer_node::LiveStreamReader,
    gateway_base_url: String,
    http_client: reqwest::Client,
    public_base_url: Option<String>,
    /// Shared home-ISP upload bandwidth limiter (zero-cost pass-through when `max_upload_kbps == 0`).
    upload_limiter: localpeer_node::UploadBandwidthLimiter,
    /// Random in-memory salt combined with UTC day + visitor headers so `--public-web` counts
    /// unique browser plays without ever storing raw IP addresses or tracking cookies.
    daily_salt: [u8; 32],
}

/// Start the optional read-only public web watch server bound to `bind`.
///
/// Pass `public_base_url` (e.g. `Some("https://videos.mychannel.com".into())`) so OpenGraph
/// `og:image` tags and `/rss.xml` links emit absolute HTTPS URLs for X/Discord/RSS clients.
pub async fn serve_public_web(
    node: &LocalPeerNode,
    bind: SocketAddr,
    public_base_url: Option<String>,
) -> Result<(SocketAddr, JoinHandle<()>), NodeError> {
    let clean_base = crate::activitypub::sanitize_public_base_url(public_base_url.as_deref());

    let state = PublicWebState {
        channel_id: node.channel_id(),
        data_dir: node.data_dir().to_path_buf(),
        store: node.store().clone(),
        live_reader: node.live_reader(),
        gateway_base_url: node.http_gateway_base_url(),
        http_client: reqwest::Client::new(),
        public_base_url: clean_base,
        upload_limiter: node.upload_limiter(),
        daily_salt: localpeer_node::iroh_secret_key_random(),
    };

    let app = Router::new()
        .route("/", get(page_channel_home))
        .route("/health", get(route_health))
        .route("/watch/{slug}", get(page_watch_video))
        .route("/live/{slug}", get(page_watch_live))
        .route("/live-events/{slug}", get(route_public_live_events))
        .route("/live-player.js", get(route_public_live_player_js))
        .route("/media/{blob_hex}", get(route_public_media))
        .route("/rss.xml", get(route_rss_feed))
        .route("/.well-known/webfinger", get(route_webfinger))
        .route("/ap/actor.json", get(route_ap_actor))
        .route("/ap/outbox.json", get(route_ap_outbox))
        .route("/ap/items/{slug}", get(route_ap_item))
        .route("/manifest.webmanifest", get(route_pwa_manifest))
        .route("/icon.svg", get(route_pwa_icon))
        .route("/sw.js", get(route_pwa_sw))
        .route("/sw-register.js", get(route_pwa_sw_register))
        .with_state(state);

    let listener = TcpListener::bind(bind)
        .await
        .map_err(|e| NodeError::Transport(format!("bind public-web {bind}: {e}")))?;
    let local_addr = listener
        .local_addr()
        .map_err(|e| NodeError::Transport(format!("public-web local_addr: {e}")))?;

    let handle = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });

    Ok((local_addr, handle))
}

/// Collect all public (non-members-only) creations hosted by this seedbox (own channel first,
/// followed by subscribed/mirrored channels), newest first.
async fn collect_public_creations(
    state: &PublicWebState,
) -> Vec<(ChannelId, Option<SignedEnvelope<ChannelProfile>>, SignedEnvelope<CreationManifest>)> {
    let mut channels = vec![state.channel_id];
    if let Ok(subs) = state.store.list_subscriptions().await {
        for ch in subs {
            if !channels.contains(&ch) {
                channels.push(ch);
            }
        }
    }

    let safety = localpeer_node::LocalSafetyPolicy::load_from_dir(&state.data_dir);
    let mut out = Vec::new();
    for ch in channels {
        if safety.is_channel_refused(&ch) {
            continue;
        }
        let profile = state.store.get_channel_profile(&ch).await.ok().flatten();
        if let Ok(list) = state.store.list_creations(&ch).await {
            for env in list {
                // Never publish members-only encrypted or locally refused content on the public web mirror.
                if env.payload.member_tier_key_id.is_some() {
                    continue;
                }
                let refused = safety.is_any_phash_refused(
                    env.payload.provenance_phash.as_ref(),
                    &env.payload.frame_phashes,
                ) || env
                    .payload
                    .renditions
                    .iter()
                    .any(|r| safety.is_blob_refused(&r.blob));
                if refused {
                    continue;
                }
                out.push((ch, profile.clone(), env));
            }
        }
    }
    out.sort_by_key(|a| std::cmp::Reverse(a.2.created_at));
    out
}

/// Collect the exact set of `BlobHash` hex strings authorized for public HTTP streaming.
///
/// Why an explicit allowlist: prevents anyone guessing arbitrary internal/encrypted blob hashes
/// from reading members-only or unreferenced vault blobs through `/media/{hash}`.
async fn allowed_public_blob_hashes(state: &PublicWebState) -> HashSet<String> {
    let mut allowed = HashSet::new();
    let mut channels = vec![state.channel_id];
    if let Ok(subs) = state.store.list_subscriptions().await {
        for ch in subs {
            if !channels.contains(&ch) {
                channels.push(ch);
            }
        }
    }

    let safety = localpeer_node::LocalSafetyPolicy::load_from_dir(&state.data_dir);
    for ch in channels {
        if safety.is_channel_refused(&ch) {
            continue;
        }
        if let Ok(Some(prof)) = state.store.get_channel_profile(&ch).await {
            if let Some(av) = prof.payload.avatar_blob
                && !safety.is_blob_refused(&av)
            {
                allowed.insert(av.to_hex());
            }
            if let Some(bn) = prof.payload.banner_blob
                && !safety.is_blob_refused(&bn)
            {
                allowed.insert(bn.to_hex());
            }
        }
        if let Ok(list) = state.store.list_creations(&ch).await {
            for env in list {
                if env.payload.member_tier_key_id.is_some() {
                    continue;
                }
                if safety.is_any_phash_refused(
                    env.payload.provenance_phash.as_ref(),
                    &env.payload.frame_phashes,
                ) {
                    continue;
                }
                for r in &env.payload.renditions {
                    if !safety.is_blob_refused(&r.blob) {
                        allowed.insert(r.blob.to_hex());
                    }
                }
                if let Some(th) = env.payload.thumbnail_blob
                    && !safety.is_blob_refused(&th)
                {
                    allowed.insert(th.to_hex());
                }
                for cap in &env.payload.captions {
                    if !safety.is_blob_refused(&cap.vtt_blob) {
                        allowed.insert(cap.vtt_blob.to_hex());
                    }
                }
            }
        }
    }
    // Allowlist active live segments strictly for own or subscribed/mirrored non-refused channels.
    let live_streams = collect_public_live_streams(state).await;
    for s in live_streams {
        if let Some((segs, _)) = state
            .live_reader
            .live_stream_segments(&s.creator, &s.stream_slug)
        {
            for (_, blob) in segs {
                if !safety.is_blob_refused(&blob) {
                    allowed.insert(blob.to_hex());
                }
            }
        }
    }
    allowed
}

/// Collect live streams strictly authored by this seedbox or its subscribed/mirrored channels,
/// filtering out any locally refused channel.
async fn collect_public_live_streams(
    state: &PublicWebState,
) -> Vec<localpeer_node::LiveStreamSnapshot> {
    let mut allowed_channels = HashSet::new();
    allowed_channels.insert(state.channel_id);
    if let Ok(subs) = state.store.list_subscriptions().await {
        for ch in subs {
            allowed_channels.insert(ch);
        }
    }
    let safety = localpeer_node::LocalSafetyPolicy::load_from_dir(&state.data_dir);
    state
        .live_reader
        .list_live_streams()
        .into_iter()
        .filter(|s| allowed_channels.contains(&s.creator) && !safety.is_channel_refused(&s.creator))
        .collect()
}

fn encode_url_component(raw: &str) -> String {
    raw.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

fn security_html_response(html: String) -> Response {
    let mut resp = Html(html).into_response();
    let h = resp.headers_mut();
    h.insert(
        header::HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::HeaderName::from_static("referrer-policy"),
        HeaderValue::from_static("no-referrer"),
    );
    // Why `script-src 'self'` (instead of `'none'` or `'unsafe-inline'`):
    // Allows our same-origin `/sw-register.js` PWA registration script while still blocking
    // inline `<script>` injection and any third-party script execution.
    h.insert(
        header::HeaderName::from_static("content-security-policy"),
        HeaderValue::from_static(
            "default-src 'self'; img-src 'self' data:; media-src 'self'; style-src 'unsafe-inline'; script-src 'self'; frame-ancestors 'none'",
        ),
    );
    resp
}

fn escape_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

fn abs_url(base: Option<&str>, path: &str) -> String {
    match base {
        Some(b) => format!("{b}{path}"),
        None => path.to_string(),
    }
}

fn format_duration(ms: u64) -> String {
    let total = ms / 1000;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

const PUBLIC_CSS: &str = r#"
:root{--bg:#070b14;--surface:#0f172a;--surface2:#162033;--border:#24324a;--text:#e2e8f0;--muted:#94a3b8;--cyan:#22d3ee;--emerald:#10b981;}
*{box-sizing:border-box;margin:0;padding:0;}
body{font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Inter,Roboto,sans-serif;background:var(--bg);color:var(--text);line-height:1.55;padding:24px 16px 56px;}
.wrap{max-width:1040px;margin:0 auto;}
header{display:flex;justify-content:space-between;align-items:center;gap:12px;flex-wrap:wrap;padding-bottom:18px;border-bottom:1px solid var(--border);margin-bottom:24px;}
a{color:var(--cyan);text-decoration:none;}
a:hover{text-decoration:underline;}
.brand{font-size:20px;font-weight:800;color:var(--text);}
.btn{display:inline-block;padding:9px 15px;border-radius:10px;font-weight:700;font-size:13px;background:linear-gradient(135deg,var(--cyan),var(--emerald));color:#041019;}
.btn.sec{background:var(--surface2);color:var(--text);border:1px solid var(--border);}
.grid{display:grid;grid-template-columns:repeat(auto-fill,minmax(270px,1fr));gap:16px;}
.card{background:var(--surface);border:1px solid var(--border);border-radius:14px;overflow:hidden;display:flex;flex-direction:column;}
.thumb{width:100%;aspect-ratio:16/9;background:#050912;object-fit:cover;display:block;}
.thumb-ph{width:100%;aspect-ratio:16/9;background:linear-gradient(135deg,#0b192f,#0f2c38);display:flex;align-items:center;justify-content:center;color:var(--cyan);font-weight:700;font-size:13px;}
.card-body{padding:13px;}
.card-title{font-weight:700;font-size:15px;color:var(--text);margin-bottom:5px;}
.muted{color:var(--muted);font-size:13px;}
video{width:100%;aspect-ratio:16/9;max-height:620px;background:#000;border-radius:12px;border:1px solid var(--border);display:block;}
video::cue{font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,sans-serif;font-size:14px;line-height:1.35;color:#f8fafc;background-color:rgba(9,13,22,0.78);}
.box{background:var(--surface);border:1px solid var(--border);border-radius:14px;padding:16px;margin-top:14px;}
.row{display:flex;gap:10px;flex-wrap:wrap;align-items:center;margin-top:12px;}
.pill{display:inline-flex;align-items:center;gap:6px;padding:4px 10px;border-radius:999px;font-size:12px;font-weight:700;background:rgba(16,185,129,0.14);color:var(--emerald);border:1px solid rgba(16,185,129,0.35);}
.stats{display:grid;grid-template-columns:repeat(auto-fit,minmax(160px,1fr));gap:10px;margin-bottom:20px;}
.stat{background:var(--surface);border:1px solid var(--border);border-radius:12px;padding:12px 14px;}
.stat-k{font-size:11px;text-transform:uppercase;letter-spacing:0.06em;color:var(--muted);}
.stat-v{font-size:18px;font-weight:800;color:var(--text);margin-top:2px;}
.codebox{display:block;margin-top:8px;padding:10px 12px;border-radius:10px;background:#050912;border:1px solid var(--border);font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;font-size:12px;color:var(--cyan);word-break:break-all;}
.steps{margin-top:14px;padding-left:20px;display:grid;gap:8px;color:var(--text);font-size:14px;}
.steps li{line-height:1.5;}
"#;

fn format_bytes_short(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

/// Strictly read-only JSON health & seedbox status endpoint for Docker, Umbrel, CasaOS/ZimaOS,
/// and reverse proxies (`GET /health`). Never exposes private keys or admin controls.
async fn route_health(State(state): State<PublicWebState>) -> Response {
    let self_ch = state.channel_id;
    let profile = state.store.get_channel_profile(&self_ch).await.ok().flatten();
    let slug = profile
        .as_ref()
        .map(|p| p.payload.slug.clone())
        .unwrap_or_else(|| "creator".to_string());
    let handle = format_handle(&slug, &self_ch).unwrap_or_else(|_| "@creator".to_string());
    let items = collect_public_creations(&state).await;
    let active_live_streams = collect_public_live_streams(&state)
        .await
        .into_iter()
        .filter(|s| !s.ended)
        .count();
    let mirrored_channels = state
        .store
        .list_subscriptions()
        .await
        .map(|s| s.len())
        .unwrap_or(0);
    let summary = state.store.channel_analytics_summary(&self_ch).ok();
    let payload = serde_json::json!({
        "status": "ok",
        "service": "localpeerd",
        "version": env!("CARGO_PKG_VERSION"),
        "channel_id": self_ch.to_hex(),
        "handle": handle,
        "public_videos": items.len(),
        "active_live_streams": active_live_streams,
        "mirrored_channels": mirrored_channels,
        "total_views": summary.as_ref().map(|s| s.total_views).unwrap_or(0),
        "outbound_bytes_seeded": summary.as_ref().map(|s| s.total_outbound_bytes_seeded).unwrap_or(0),
    });
    let mut resp = axum::Json(payload).into_response();
    resp.headers_mut().insert(
        header::HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    resp
}

async fn page_channel_home(State(state): State<PublicWebState>) -> Response {
    let self_ch = state.channel_id;
    let profile = state.store.get_channel_profile(&self_ch).await.ok().flatten();
    let display_name = profile
        .as_ref()
        .map(|p| p.payload.display_name.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "LocalPeer Seedbox".to_string());
    let slug = profile
        .as_ref()
        .map(|p| p.payload.slug.clone())
        .unwrap_or_else(|| "creator".to_string());
    let handle = format_handle(&slug, &self_ch).unwrap_or_else(|_| "@creator".to_string());
    let bio = profile
        .as_ref()
        .map(|p| p.payload.bio.clone())
        .unwrap_or_default();

    let items = collect_public_creations(&state).await;
    let live_now: Vec<_> = collect_public_live_streams(&state)
        .await
        .into_iter()
        .filter(|s| !s.ended)
        .collect();
    let mut live_strip = String::new();
    if !live_now.is_empty() {
        let mut live_cards = String::new();
        for s in &live_now {
            let slug_url = encode_url_component(&s.stream_slug);
            let slug_esc = escape_html(&s.stream_slug);
            let segs = s.segment_count;
            live_cards.push_str(&format!(
                "<a class=\"btn\" href=\"/live/{slug_url}\">● LIVE NOW · {slug_esc} ({segs} segs)</a>"
            ));
        }
        live_strip = format!(
            "<div class=\"box\" style=\"margin-top:0;margin-bottom:18px;border-color:rgba(244,63,94,0.45)\"><div style=\"font-size:12px;text-transform:uppercase;letter-spacing:0.06em;color:#fb7185;font-weight:800;margin-bottom:8px\">Broadcasting Live Now</div><div class=\"row\" style=\"margin-top:0\">{live_cards}</div></div>"
        );
    }
    let mirrored_count = state
        .store
        .list_subscriptions()
        .await
        .map(|s| s.len())
        .unwrap_or(0);
    let summary = state.store.channel_analytics_summary(&self_ch).ok();
    let total_views = summary.as_ref().map(|s| s.total_views).unwrap_or(0);
    let seeded_str = format_bytes_short(
        summary
            .as_ref()
            .map(|s| s.total_outbound_bytes_seeded)
            .unwrap_or(0),
    );

    let mut cards = String::new();
    for (_ch, _prof, env) in &items {
        let slug_esc = escape_html(&env.payload.slug);
        let title_esc = escape_html(&env.payload.title);
        let dur = env
            .payload
            .duration_ms
            .filter(|&ms| ms > 0)
            .map(format_duration)
            .unwrap_or_else(|| "Video".to_string());
        let thumb_html = match env.payload.thumbnail_blob {
            Some(th) => format!(
                "<img class=\"thumb\" src=\"/media/{}\" alt=\"{title_esc}\" loading=\"lazy\" />",
                th.to_hex()
            ),
            None => "<div class=\"thumb-ph\">LocalPeer Video</div>".to_string(),
        };
        cards.push_str(&format!(
            "<a class=\"card\" href=\"/watch/{slug_esc}\">{thumb_html}<div class=\"card-body\"><div class=\"card-title\">{title_esc}</div><div class=\"muted\">{dur}</div></div></a>"
        ));
    }

    let name_esc = escape_html(&display_name);
    let handle_esc = escape_html(&handle);
    let bio_esc = escape_html(&bio);
    let ch_hex = self_ch.to_hex();
    let rss_url = escape_html(&abs_url(state.public_base_url.as_deref(), "/rss.xml"));

    // Why render a browser onboarding card when empty: satisfies Umbrel/CasaOS App Store
    // usability standards so new home-server owners immediately see live node status, their
    // ChannelId, and clear next steps without needing SSH or log inspection.
    let body_section = if cards.is_empty() {
        format!(
            r##"<div class="box">
  <h2 style="font-size:18px;margin-bottom:6px">Your 24/7 LocalPeer Seedbox is Online</h2>
  <p class="muted">No public videos are mirrored on this seedbox yet. Connect your creator channel below — no SSH required.</p>
  <div style="margin-top:14px">
    <div class="stat-k">This Seedbox Node / Channel ID</div>
    <code class="codebox">{ch_hex}</code>
  </div>
  <ol class="steps">
    <li><strong>Option A — Mirror a Creator Channel via App Settings:</strong> In your Umbrel, CasaOS, ZimaOS, or Docker settings for LocalPeer, paste any 64-character LocalPeer <code>ChannelId</code> into <code>LOCALPEER_MIRROR_CHANNELS</code> (comma-separated for multiple channels) and restart the app.</li>
    <li><strong>Option B — Publish &amp; Pair from LocalPeer Desktop Studio:</strong> Download <a href="https://github.com/ricafort/LocalPeer/releases" target="_blank" rel="noopener">LocalPeer Desktop</a> (Windows, macOS M1–M4, Linux) → open <strong>Studio → 6. Customization → Multi-Device &amp; Seedbox Sync</strong> to mirror your channel over encrypted <code>iroh 1.5</code> QUIC.</li>
    <li><strong>Watch &amp; Share Anywhere:</strong> Once videos sync, refresh this page to get instant HTML5 playback, OpenGraph social cards, <a href="/rss.xml">/rss.xml</a>, ActivityPub discovery, and an installable Mobile PWA.</li>
  </ol>
</div>"##
        )
    } else {
        format!("<div class=\"grid\">{cards}</div>")
    };

    let html = format!(
        r##"<!doctype html><html lang="en"><head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
<title>{name_esc} ({handle_esc}) — LocalPeer</title>
<meta name="description" content="{bio_esc}" />
<meta property="og:title" content="{name_esc} ({handle_esc})" />
<meta property="og:description" content="{bio_esc}" />
<meta property="og:type" content="website" />
<meta name="theme-color" content="#070b14" />
<meta name="apple-mobile-web-app-capable" content="yes" />
<link rel="manifest" href="/manifest.webmanifest" />
<link rel="icon" type="image/svg+xml" href="/icon.svg" />
<link rel="alternate" type="application/rss+xml" title="{name_esc} RSS" href="{rss_url}" />
<script src="/sw-register.js" defer></script>
<style>{PUBLIC_CSS}</style></head><body><div class="wrap">
<header>
  <div>
    <div style="display:flex;align-items:center;gap:10px;flex-wrap:wrap">
      <div class="brand">{name_esc}</div>
      <span class="pill">● Seedbox Online · iroh 1.5</span>
    </div>
    <div class="muted">{handle_esc} · Self-Hosted LocalPeer P2P Seedbox &amp; Web Mirror</div>
  </div>
  <div class="row" style="margin-top:0">
    <a class="btn" href="localpeer://channel/{ch_hex}">Open in LocalPeer P2P</a>
    <a class="btn sec" href="/rss.xml">RSS Feed</a>
    <a class="btn sec" href="/health">Health JSON</a>
  </div>
</header>
<div class="stats">
  <div class="stat"><div class="stat-k">Public Videos</div><div class="stat-v">{pub_count}</div></div>
  <div class="stat"><div class="stat-k">Mirrored Channels</div><div class="stat-v">{mirrored_count}</div></div>
  <div class="stat"><div class="stat-k">Honest Views</div><div class="stat-v">{total_views}</div></div>
  <div class="stat"><div class="stat-k">Outbound Seeded</div><div class="stat-v">{seeded_str}</div></div>
</div>
{live_strip}
{body_section}
</div></body></html>"##,
        pub_count = items.len(),
    );
    security_html_response(html)
}

async fn page_watch_video(
    State(state): State<PublicWebState>,
    Path(slug): Path<String>,
) -> Response {
    // Accept optional `.html` suffix so `{public_base_url}/watch/<slug>.html` share links work
    // identically across both Static Channel Site Exports and live `--public-web` portals.
    let clean_slug = slug.strip_suffix(".html").unwrap_or(&slug);
    let items = collect_public_creations(&state).await;
    let Some((ch, prof, env)) = items
        .into_iter()
        .find(|(_, _, e)| e.payload.slug == clean_slug)
    else {
        return (StatusCode::NOT_FOUND, "Video not found").into_response();
    };

    let Some(first) = env.payload.renditions.first() else {
        return (StatusCode::NOT_FOUND, "No playable rendition").into_response();
    };

    let blob_hex = first.blob.to_hex();
    let ch_hex = ch.to_hex();
    let title_esc = escape_html(&env.payload.title);
    let desc_esc = escape_html(&env.payload.description_md);
    let creator_name = prof
        .as_ref()
        .map(|p| p.payload.display_name.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "LocalPeer Creator".to_string());
    let creator_slug = prof
        .as_ref()
        .map(|p| p.payload.slug.clone())
        .unwrap_or_else(|| "creator".to_string());
    let handle_esc = escape_html(&format_handle(&creator_slug, &ch).unwrap_or_default());
    let creator_esc = escape_html(&creator_name);

    let og_image_tag = match env.payload.thumbnail_blob {
        Some(th) => {
            let img_url = abs_url(
                state.public_base_url.as_deref(),
                &format!("/media/{}", th.to_hex()),
            );
            format!(
                "<meta property=\"og:image\" content=\"{}\" />\n<meta name=\"twitter:card\" content=\"summary_large_image\" />\n<meta name=\"twitter:image\" content=\"{}\" />",
                escape_html(&img_url),
                escape_html(&img_url)
            )
        }
        None => "<meta name=\"twitter:card\" content=\"summary\" />".to_string(),
    };

    let caption_track = env
        .payload
        .captions
        .first()
        .map(|c| {
            format!(
                "<track kind=\"subtitles\" label=\"{}\" srclang=\"{}\" src=\"/media/{}\" default />",
                escape_html(&c.label),
                escape_html(&c.lang),
                c.vtt_blob.to_hex()
            )
        })
        .unwrap_or_default();

    let media_html = match env.payload.kind {
        MediaKind::Audio => format!(
            "<audio controls style=\"width:100%\" src=\"/media/{blob_hex}\"></audio>"
        ),
        _ => format!(
            "<video controls playsinline preload=\"metadata\" src=\"/media/{blob_hex}\">{caption_track}</video>"
        ),
    };

    let watch_url = escape_html(&abs_url(
        state.public_base_url.as_deref(),
        &format!("/watch/{}", env.payload.slug),
    ));

    let html = format!(
        r##"<!doctype html><html lang="en"><head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
<title>{title_esc} — {creator_esc} on LocalPeer</title>
<meta name="description" content="{desc_esc}" />
<meta property="og:title" content="{title_esc}" />
<meta property="og:description" content="{desc_esc}" />
<meta property="og:type" content="video.other" />
<meta property="og:url" content="{watch_url}" />
<meta name="theme-color" content="#070b14" />
<meta name="apple-mobile-web-app-capable" content="yes" />
<link rel="manifest" href="/manifest.webmanifest" />
<link rel="icon" type="image/svg+xml" href="/icon.svg" />
<script src="/sw-register.js" defer></script>
{og_image_tag}
<style>{PUBLIC_CSS}</style></head><body><div class="wrap">
<header>
  <a class="brand" href="/">← {creator_esc}</a>
  <div class="row" style="margin-top:0">
    <a class="btn" href="localpeer://watch/{ch_hex}/{blob_hex}">Open in LocalPeer P2P</a>
    <a class="btn sec" href="/rss.xml">RSS</a>
  </div>
</header>
{media_html}
<div class="box">
  <h1 style="font-size:21px;margin-bottom:6px">{title_esc}</h1>
  <div class="muted">{creator_esc} ({handle_esc}) · BLAKE3: <code>{blob_hex}</code></div>
  <p style="margin-top:12px;white-space:pre-wrap">{desc_esc}</p>
</div>
</div></body></html>"##
    );
    security_html_response(html)
}

/// Zero-install HTML5 live watch page (`GET /live/{slug}`) with strict `script-src 'self'` CSP.
async fn page_watch_live(
    State(state): State<PublicWebState>,
    Path(slug): Path<String>,
) -> Response {
    let clean_slug = slug.strip_suffix(".html").unwrap_or(&slug);
    let streams = collect_public_live_streams(&state).await;
    let Some(stream) = streams.into_iter().find(|s| s.stream_slug == clean_slug) else {
        return (StatusCode::NOT_FOUND, "Live stream not found").into_response();
    };

    let ch_hex = stream.creator.to_hex();
    let prof = state.store.get_channel_profile(&stream.creator).await.ok().flatten();
    let creator_name = prof
        .as_ref()
        .map(|p| p.payload.display_name.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "LocalPeer Creator".to_string());
    let creator_slug = prof
        .as_ref()
        .map(|p| p.payload.slug.clone())
        .unwrap_or_else(|| "creator".to_string());
    let handle_esc = escape_html(&format_handle(&creator_slug, &stream.creator).unwrap_or_default());
    let creator_esc = escape_html(&creator_name);
    let slug_esc = escape_html(&stream.stream_slug);
    let status_txt = if stream.ended {
        "Stream Ended"
    } else {
        "● Connecting to Live P2P Stream…"
    };

    let html = format!(
        r##"<!doctype html><html lang="en"><head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width, initial-scale=1" />
<title>LIVE: {slug_esc} — {creator_esc} on LocalPeer</title>
<meta property="og:title" content="LIVE: {slug_esc} — {creator_esc}" />
<meta property="og:type" content="video.other" />
<meta name="theme-color" content="#070b14" />
<link rel="icon" type="image/svg+xml" href="/icon.svg" />
<script src="/live-player.js" defer></script>
<style>{PUBLIC_CSS}</style></head><body><div class="wrap">
<header>
  <a class="brand" href="/">← {creator_esc}</a>
  <div class="row" style="margin-top:0">
    <a class="btn" href="localpeer://channel/{ch_hex}">Open in LocalPeer P2P</a>
    <a class="btn sec" href="/rss.xml">RSS</a>
  </div>
</header>
<video id="public-live-player" data-slug="{slug_esc}" controls autoplay playsinline></video>
<div class="box">
  <div style="display:flex;justify-content:space-between;align-items:center;gap:10px;flex-wrap:wrap">
    <h1 style="font-size:21px">{slug_esc}</h1>
    <span class="pill" id="public-live-status">{status_txt}</span>
  </div>
  <div class="muted" style="margin-top:6px">{creator_esc} ({handle_esc}) · Zero-install live stream over LocalPeer</div>
</div>
</div></body></html>"##
    );
    security_html_response(html)
}

/// Real-time SSE live segment push feed for zero-install `/live/{slug}` browser viewers.
async fn route_public_live_events(
    State(state): State<PublicWebState>,
    Path(slug): Path<String>,
) -> Response {
    use axum::response::sse::{Event, KeepAlive, Sse};
    use std::convert::Infallible;

    let clean_slug = slug.strip_suffix(".html").unwrap_or(&slug).to_string();
    let streams = collect_public_live_streams(&state).await;
    let Some(stream) = streams.into_iter().find(|s| s.stream_slug == clean_slug) else {
        return (StatusCode::NOT_FOUND, "Live stream not found").into_response();
    };
    let creator = stream.creator;

    // Subscribe BEFORE reading existing segments so no segment published mid-handshake is missed.
    let rx = state.live_reader.subscribe_events();
    let (segments, ended) = state
        .live_reader
        .live_stream_segments(&creator, &clean_slug)
        .unwrap_or_else(|| (vec![], false));

    let seg_dtos: Vec<_> = segments
        .into_iter()
        .map(|(seq, blob)| {
            let hex = blob.to_hex();
            serde_json::json!({
                "seq": seq,
                "blob": hex,
                "url": format!("/media/{hex}"),
            })
        })
        .collect();
    let snapshot = serde_json::json!({
        "slug": clean_slug,
        "ended": ended,
        "segments": seg_dtos,
    });

    let event_stream = futures_util::stream::unfold(
        (Some(snapshot), rx, creator, clean_slug),
        |(pending_snap, mut rx, creator, target_slug)| async move {
            if let Some(snap) = pending_snap {
                let ev = Event::default().event("snapshot").data(snap.to_string());
                return Some((
                    Ok::<Event, Infallible>(ev),
                    (None, rx, creator, target_slug),
                ));
            }
            loop {
                match rx.recv().await {
                    Ok(localpeer_node::DiscoveryNotification::LiveSegmentReceived(env))
                        if env.author == creator && env.payload.stream_slug == target_slug =>
                    {
                        let seq = env.payload.segment_seq;
                        let hex = env.payload.segment_blob.to_hex();
                        let is_final = env.payload.is_final;
                        let payload = serde_json::json!({
                            "seq": seq,
                            "blob": hex,
                            "duration_ms": env.payload.duration_ms,
                            "is_final": is_final,
                            "url": format!("/media/{hex}"),
                        });
                        let ev = Event::default()
                            .event(if is_final { "ended" } else { "segment" })
                            .data(payload.to_string());
                        return Some((
                            Ok::<Event, Infallible>(ev),
                            (None, rx, creator, target_slug),
                        ));
                    }
                    Ok(_) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
                }
            }
        },
    );

    Sse::new(event_stream)
        .keep_alive(KeepAlive::new().interval(std::time::Duration::from_secs(15)))
        .into_response()
}

/// Same-origin JS client (`script-src 'self'`) powering continuous MSE + SSE live playback
/// on `localpeerd --public-web` `/live/{slug}` pages with automatic chunked fallback.
async fn route_public_live_player_js() -> Response {
    const JS: &str = r#"(() => {
  const video = document.getElementById("public-live-player");
  const statusEl = document.getElementById("public-live-status");
  if (!video) return;
  const slug = video.dataset.slug || "";
  if (!slug) return;

  let ms = null, sb = null, objUrl = null, mime = null;
  let mseFailed = typeof MediaSource === "undefined";
  let queue = [], appending = false;
  const seen = new Set();

  function detectMime(bytes) {
    const isWebm = bytes.length >= 4 && bytes[0] === 0x1a && bytes[1] === 0x45 && bytes[2] === 0xdf && bytes[3] === 0xa3;
    const list = isWebm
      ? ["video/webm;codecs=vp9,opus", "video/webm;codecs=vp8,opus", "video/webm"]
      : ['video/mp4;codecs="avc1.42E01E,mp4a.40.2"', "video/mp4"];
    return (MediaSource.isTypeSupported && list.find((m) => MediaSource.isTypeSupported(m))) || null;
  }

  function drain() {
    if (!sb || appending || sb.updating || !queue.length) return;
    const buf = queue.shift();
    appending = true;
    try {
      if (sb.buffered && sb.buffered.length > 0 && video.currentTime > 35) {
        const start = sb.buffered.start(0);
        const cut = video.currentTime - 30;
        if (cut > start + 2) {
          sb.remove(start, cut);
          queue.unshift(buf);
          return;
        }
      }
      sb.appendBuffer(buf);
    } catch (_) {
      appending = false;
      mseFailed = true;
    }
  }

  function initMse(chosenMime) {
    if (ms && sb) return Promise.resolve(true);
    if (!chosenMime) return Promise.resolve(false);
    return new Promise((resolve) => {
      mime = chosenMime;
      ms = new MediaSource();
      objUrl = URL.createObjectURL(ms);
      ms.addEventListener("sourceopen", () => {
        try {
          sb = ms.addSourceBuffer(mime);
          sb.mode = "sequence";
          sb.addEventListener("updateend", () => {
            appending = false;
            if (sb.buffered && sb.buffered.length > 0) {
              const end = sb.buffered.end(sb.buffered.length - 1);
              if (end - video.currentTime > 4.0) video.currentTime = Math.max(0, end - 1.2);
            }
            drain();
          });
          resolve(true);
        } catch (_) {
          mseFailed = true;
          resolve(false);
        }
      }, { once: true });
      video.src = objUrl;
      video.play().catch(() => {});
    });
  }

  async function pushSegment(seg, ended) {
    if (!seg || seen.has(seg.seq)) return;
    seen.add(seg.seq);
    if (mseFailed) {
      video.src = seg.url;
      video.play().catch(() => {});
      if (statusEl) statusEl.textContent = ended ? "Stream Ended" : "● Live (Chunked)";
      return;
    }
    try {
      const r = await fetch(seg.url);
      if (!r.ok) return;
      const bytes = new Uint8Array(await r.arrayBuffer());
      const ok = await initMse(mime || detectMime(bytes));
      if (!ok) {
        mseFailed = true;
        video.src = seg.url;
        video.play().catch(() => {});
        return;
      }
      queue.push(bytes);
      drain();
      if (statusEl) statusEl.textContent = ended ? "Stream Ended" : "● LIVE · MSE Continuous";
    } catch (_) {
      mseFailed = true;
    }
  }

  const es = new EventSource("/live-events/" + encodeURIComponent(slug));
  es.addEventListener("snapshot", (ev) => {
    try {
      const snap = JSON.parse(ev.data);
      const segs = (snap.segments || []).slice().sort((a, b) => a.seq - b.seq);
      for (const s of segs) pushSegment(s, !!snap.ended);
    } catch (_) {}
  });
  es.addEventListener("segment", (ev) => {
    try { pushSegment(JSON.parse(ev.data), false); } catch (_) {}
  });
  es.addEventListener("ended", () => {
    if (statusEl) statusEl.textContent = "Stream Ended";
    if (ms && ms.readyState === "open" && !appending) {
      try { ms.endOfStream(); } catch (_) {}
    }
  });
})();
"#;
    let mut resp = JS.into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/javascript; charset=utf-8"),
    );
    resp.headers_mut().insert(
        header::HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    resp
}

async fn route_public_media(
    State(state): State<PublicWebState>,
    Path(blob_hex): Path<String>,
    method: Method,
    ConnectInfo(peer_addr): ConnectInfo<SocketAddr>,
    req_headers: HeaderMap,
) -> Response {
    let Ok(blob) = BlobHash::from_hex(blob_hex.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid blob hash").into_response();
    };
    let canonical_hex = blob.to_hex();
    let allowed = allowed_public_blob_hashes(&state).await;
    if !allowed.contains(&canonical_hex) {
        return (StatusCode::NOT_FOUND, "blob not publicly listed").into_response();
    }

    // Stream directly through the local loopback HTTP 206 gateway so multi-GB range seeking,
    // MIME sniffing, and progressive P2P chunk fetching all reuse one battle-tested code path.
    let upstream_url = format!("{}/blob/{canonical_hex}", state.gateway_base_url);
    let mut req = if method == Method::HEAD {
        state.http_client.head(&upstream_url)
    } else {
        state.http_client.get(&upstream_url)
    };
    if let Some(range) = req_headers.get(header::RANGE) {
        req = req.header(header::RANGE, range);
    }

    let Ok(upstream) = req.send().await else {
        return (StatusCode::BAD_GATEWAY, "local media gateway unavailable").into_response();
    };
    let status = upstream.status();

    // Privacy-preserving Web Portal play counter (`v0.6.1` + hardened in `v0.6.7`):
    // Record +1 anonymized browser play ONLY on successful `GET` (`200 OK` or `206 Partial Content`)
    // for an initial byte-0 range or full fetch — never on `HEAD` probes or failed/404/416 upstream
    // responses. Only trust proxy headers (`X-Forwarded-For` / `CF-Connecting-IP`) when the direct
    // TCP peer is loopback (e.g. local Caddy/Nginx/Cloudflare Tunnel) so arbitrary internet clients
    // cannot spoof infinite unique IPs to inflate play counts.
    let is_initial_play = method == Method::GET
        && (status == StatusCode::OK || status == StatusCode::PARTIAL_CONTENT)
        && req_headers
            .get(header::RANGE)
            .and_then(|v| v.to_str().ok())
            .is_none_or(|r| r.starts_with("bytes=0-"));
    if is_initial_play
        && let Ok(Some((creator, slug, _))) = state.store.find_creation_by_blob(&blob)
    {
        let utc_day = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() / 86_400)
            .unwrap_or(0);
        let client_id = if peer_addr.ip().is_loopback() {
            req_headers
                .get("cf-connecting-ip")
                .or_else(|| req_headers.get("x-forwarded-for"))
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.split(',').next())
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| peer_addr.ip().to_string())
        } else {
            peer_addr.ip().to_string()
        };
        let ua = req_headers
            .get(header::USER_AGENT)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("browser");
        let mut h_in = Vec::with_capacity(64 + client_id.len() + ua.len());
        h_in.extend_from_slice(&state.daily_salt);
        h_in.extend_from_slice(&utc_day.to_le_bytes());
        h_in.extend_from_slice(client_id.as_bytes());
        h_in.push(b'|');
        h_in.extend_from_slice(ua.as_bytes());
        let daily_hash = BlobHash::of_bytes(&h_in).to_hex();
        let _ = state
            .store
            .record_web_portal_play(&creator, &slug, &daily_hash, utc_day);
    }

    let mut builder = Response::builder().status(status);
    for hdr_name in [
        header::CONTENT_TYPE,
        header::CONTENT_LENGTH,
        header::CONTENT_RANGE,
        header::ACCEPT_RANGES,
        header::CACHE_CONTROL,
    ] {
        if let Some(val) = upstream.headers().get(&hdr_name) {
            builder = builder.header(&hdr_name, val);
        }
    }
    builder = builder.header(
        header::HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );

    let body = if method == Method::HEAD {
        Body::empty()
    } else {
        // Apply the shared home-ISP upload cap to outbound `--public-web` media chunks.
        // Zero-cost pass-through whenever `max_upload_kbps == 0`.
        use futures_util::StreamExt;
        let limiter = state.upload_limiter.clone();
        let paced = upstream.bytes_stream().then(move |item| {
            let lim = limiter.clone();
            async move {
                if let Ok(ref chunk) = item {
                    lim.acquire(chunk.len() as u64).await;
                }
                item
            }
        });
        Body::from_stream(paced)
    };
    builder
        .body(body)
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn route_rss_feed(State(state): State<PublicWebState>) -> Response {
    let self_ch = state.channel_id;
    let profile = state.store.get_channel_profile(&self_ch).await.ok().flatten();
    let title = profile
        .as_ref()
        .map(|p| p.payload.display_name.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "LocalPeer Channel".to_string());
    let desc = profile
        .as_ref()
        .map(|p| p.payload.bio.clone())
        .unwrap_or_default();
    let home_url = abs_url(state.public_base_url.as_deref(), "/");

    let items = collect_public_creations(&state).await;
    let mut xml_items = String::new();
    for (ch, _prof, env) in &items {
        let slug_esc = escape_html(&env.payload.slug);
        let item_title = escape_html(&env.payload.title);
        let item_desc = escape_html(&env.payload.description_md);
        let link = abs_url(
            state.public_base_url.as_deref(),
            &format!("/watch/{slug_esc}"),
        );
        let guid = format!("localpeer:{}:{}", ch.to_hex(), slug_esc);
        xml_items.push_str(&format!(
            "  <item>\n    <title>{item_title}</title>\n    <link>{}</link>\n    <guid isPermaLink=\"false\">{guid}</guid>\n    <description>{item_desc}</description>\n  </item>\n",
            escape_html(&link)
        ));
    }

    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rss version=\"2.0\">\n<channel>\n  <title>{}</title>\n  <link>{}</link>\n  <description>{}</description>\n{xml_items}</channel>\n</rss>\n",
        escape_html(&title),
        escape_html(&home_url),
        escape_html(&desc)
    );

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/rss+xml; charset=utf-8")
        .header(
            header::HeaderName::from_static("x-content-type-options"),
            HeaderValue::from_static("nosniff"),
        )
        .body(Body::from(xml))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// Clean-room LocalPeer obsidian/cyan SVG icon for installable Mobile PWA home-screen shortcuts.
pub(crate) const PWA_ICON_SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 128 128">
  <defs>
    <linearGradient id="lp" x1="0%" y1="0%" x2="100%" y2="100%">
      <stop offset="0%" stop-color="#22d3ee"/>
      <stop offset="100%" stop-color="#10b981"/>
    </linearGradient>
  </defs>
  <rect width="128" height="128" rx="28" fill="#070b14"/>
  <rect x="6" y="6" width="116" height="116" rx="22" fill="none" stroke="url(#lp)" stroke-width="5"/>
  <circle cx="42" cy="44" r="10" fill="#22d3ee"/>
  <circle cx="88" cy="44" r="10" fill="#10b981"/>
  <circle cx="64" cy="88" r="10" fill="#22d3ee"/>
  <path d="M49 48 L81 44 M46 53 L60 80 M84 53 L68 80" stroke="url(#lp)" stroke-width="6" stroke-linecap="round"/>
</svg>
"##;

/// Range-safe minimal PWA service worker: enables mobile "Add to Home Screen" without ever
/// intercepting HTTP `206 Partial Content` video/audio byte-range requests.
pub(crate) const PWA_SERVICE_WORKER_JS: &str = r#"const CACHE = "localpeer-pwa-v1";
self.addEventListener("install", (e) => {
  self.skipWaiting();
});
self.addEventListener("activate", (e) => {
  e.waitUntil(self.clients.claim());
});
self.addEventListener("fetch", (e) => {
  const req = e.request;
  if (req.method !== "GET" || req.headers.has("range") || req.url.includes("/media/")) {
    return;
  }
  e.respondWith(
    fetch(req)
      .then((res) => {
        if (res.ok && res.status === 200 && res.type === "basic") {
          const clone = res.clone();
          caches.open(CACHE).then((c) => c.put(req, clone)).catch(() => {});
        }
        return res;
      })
      .catch(() => caches.match(req))
  );
});
"#;

async fn route_pwa_manifest(State(state): State<PublicWebState>) -> Response {
    let self_ch = state.channel_id;
    let profile = state.store.get_channel_profile(&self_ch).await.ok().flatten();
    let name = profile
        .as_ref()
        .map(|p| p.payload.display_name.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "LocalPeer Channel".to_string());
    let short_name: String = name.chars().take(16).collect();
    let manifest = serde_json::json!({
        "name": format!("{name} — LocalPeer"),
        "short_name": short_name,
        "start_url": "/",
        "display": "standalone",
        "background_color": "#070b14",
        "theme_color": "#070b14",
        "icons": [
            {
                "src": "/icon.svg",
                "sizes": "any",
                "type": "image/svg+xml",
                "purpose": "any maskable"
            }
        ]
    });
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/manifest+json; charset=utf-8")
        .header(
            header::HeaderName::from_static("x-content-type-options"),
            HeaderValue::from_static("nosniff"),
        )
        .body(Body::from(manifest.to_string()))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn route_pwa_icon() -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "image/svg+xml; charset=utf-8")
        .header(header::CACHE_CONTROL, "public, max-age=86400")
        .body(Body::from(PWA_ICON_SVG))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn route_pwa_sw() -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/javascript; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-cache")
        .header(
            header::HeaderName::from_static("x-content-type-options"),
            HeaderValue::from_static("nosniff"),
        )
        .body(Body::from(PWA_SERVICE_WORKER_JS))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// Same-origin external script registering `/sw.js` cleanly under `script-src 'self'` CSP.
async fn route_pwa_sw_register() -> Response {
    const SW_REGISTER_JS: &str =
        "if(\"serviceWorker\"in navigator){navigator.serviceWorker.register(\"/sw.js\").catch(function(){});}\n";
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/javascript; charset=utf-8")
        .header(header::CACHE_CONTROL, "public, max-age=3600")
        .header(
            header::HeaderName::from_static("x-content-type-options"),
            HeaderValue::from_static("nosniff"),
        )
        .body(Body::from(SW_REGISTER_JS))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// RFC 7033 WebFinger endpoint (`GET /.well-known/webfinger`) so Mastodon, PeerTube, and
/// Fediverse clients can discover this LocalPeer channel via `@slug@domain`.
async fn route_webfinger(State(state): State<PublicWebState>) -> Response {
    let profile = state
        .store
        .get_channel_profile(&state.channel_id)
        .await
        .ok()
        .flatten();
    let slug = profile
        .as_ref()
        .map(|p| p.payload.slug.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("creator");
    let jrd = crate::activitypub::build_webfinger_jrd(slug, state.public_base_url.as_deref());
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/jrd+json; charset=utf-8")
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(
            header::HeaderName::from_static("x-content-type-options"),
            HeaderValue::from_static("nosniff"),
        )
        .body(Body::from(jrd.to_string()))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// W3C ActivityPub `Person` actor document (`GET /ap/actor.json`).
async fn route_ap_actor(State(state): State<PublicWebState>) -> Response {
    let profile = state
        .store
        .get_channel_profile(&state.channel_id)
        .await
        .ok()
        .flatten();
    let icon_url = profile
        .as_ref()
        .and_then(|p| p.payload.avatar_blob)
        .map(|av| abs_url(state.public_base_url.as_deref(), &format!("/media/{}", av.to_hex())));
    let actor = crate::activitypub::build_actor_json(
        &state.channel_id,
        profile.as_ref(),
        state.public_base_url.as_deref(),
        icon_url.as_deref(),
    );
    Response::builder()
        .status(StatusCode::OK)
        .header(
            header::CONTENT_TYPE,
            "application/activity+json; charset=utf-8",
        )
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(
            header::HeaderName::from_static("x-content-type-options"),
            HeaderValue::from_static("nosniff"),
        )
        .body(Body::from(actor.to_string()))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// W3C ActivityPub `OrderedCollection` outbox (`GET /ap/outbox.json`) of public creations.
async fn route_ap_outbox(State(state): State<PublicWebState>) -> Response {
    let items = collect_public_creations(&state).await;
    let ap_items: Vec<crate::activitypub::ApOutboxItem> = items
        .iter()
        .filter_map(|(ch, _prof, env)| {
            let watch_url = abs_url(
                state.public_base_url.as_deref(),
                &format!("/watch/{}", env.payload.slug),
            );
            let thumb_url = env.payload.thumbnail_blob.map(|tb| {
                abs_url(
                    state.public_base_url.as_deref(),
                    &format!("/media/{}", tb.to_hex()),
                )
            });
            let media_url = env.payload.renditions.first().map(|r| {
                abs_url(
                    state.public_base_url.as_deref(),
                    &format!("/media/{}", r.blob.to_hex()),
                )
            });
            crate::activitypub::outbox_item_from_creation(
                ch,
                &env.payload,
                watch_url,
                thumb_url,
                media_url,
            )
        })
        .collect();

    let outbox = crate::activitypub::build_outbox_json(state.public_base_url.as_deref(), &ap_items);
    Response::builder()
        .status(StatusCode::OK)
        .header(
            header::CONTENT_TYPE,
            "application/activity+json; charset=utf-8",
        )
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(
            header::HeaderName::from_static("x-content-type-options"),
            HeaderValue::from_static("nosniff"),
        )
        .body(Body::from(outbox.to_string()))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// W3C ActivityPub `Note` object endpoint (`GET /ap/items/{slug}`) so Mastodon, PeerTube,
/// and Fediverse clients dereferencing `object.id` from `/ap/outbox.json` receive the matching
/// ActivityStreams `Note` document (public creations only; members-only slugs return 404).
async fn route_ap_item(
    State(state): State<PublicWebState>,
    Path(slug): Path<String>,
) -> Response {
    let items = collect_public_creations(&state).await;
    let Some((ch, _prof, env)) = items.into_iter().find(|(_, _, e)| e.payload.slug == slug) else {
        return (StatusCode::NOT_FOUND, "ActivityPub item not found").into_response();
    };
    let watch_url = abs_url(
        state.public_base_url.as_deref(),
        &format!("/watch/{}", env.payload.slug),
    );
    let thumb_url = env.payload.thumbnail_blob.map(|tb| {
        abs_url(
            state.public_base_url.as_deref(),
            &format!("/media/{}", tb.to_hex()),
        )
    });
    let media_url = env.payload.renditions.first().map(|r| {
        abs_url(
            state.public_base_url.as_deref(),
            &format!("/media/{}", r.blob.to_hex()),
        )
    });
    let Some(ap_item) = crate::activitypub::outbox_item_from_creation(
        &ch,
        &env.payload,
        watch_url,
        thumb_url,
        media_url,
    ) else {
        return (StatusCode::NOT_FOUND, "ActivityPub item not found").into_response();
    };
    let note =
        crate::activitypub::build_note_object_json(state.public_base_url.as_deref(), &ap_item, true);
    Response::builder()
        .status(StatusCode::OK)
        .header(
            header::CONTENT_TYPE,
            "application/activity+json; charset=utf-8",
        )
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(
            header::HeaderName::from_static("x-content-type-options"),
            HeaderValue::from_static("nosniff"),
        )
        .body(Body::from(note.to_string()))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}
