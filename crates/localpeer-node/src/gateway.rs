//! Loopback-only HTTP `206 Partial Content` streaming gateway and `/obs-alerts` SSE endpoint.
//!
//! Why a local `127.0.0.1` HTTP `206` gateway with progressive P2P range fetching:
//! Standard OS `<video>` / `<audio>` elements and Tauri webviews stream multi-gigabyte
//! faststart MP4/AV1 files natively using HTTP byte-range requests.
//! - For complete local blobs, `/blob/{hash}` streams directly from `iroh_blobs::api::Store`
//!   via `AsyncSeekExt` + 64 KiB `ReaderStream` with near-zero RAM overhead.
//! - For remote blobs registered via `register_remote_hint`, missing byte ranges are fetched
//!   lazily on demand over QUIC using `GetRequest::blob_ranges(hash, ChunkRanges::bytes(..))`
//!   in bounded 2 MiB windows, verifying every Bao chunk with BLAKE3 so 4K playback and
//!   timeline seeking start in ~1 second without waiting for a full multi-GB download.

use std::collections::HashMap;
use std::convert::Infallible;
use std::io::SeekFrom;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use axum::Router;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use futures_util::{Stream, StreamExt};
use iroh::{Endpoint, EndpointAddr, EndpointId};
use iroh_blobs::api::Store;
use iroh_blobs::api::blobs::BlobStatus;
use iroh_blobs::protocol::{ChunkRanges, ChunkRangesExt, GetRequest};
use localpeer_proto::{BlobHash, ChannelId, SignedBoost};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::net::TcpListener;
use tokio::sync::{Mutex, RwLock, broadcast, oneshot};
use tokio_util::io::ReaderStream;

use crate::NodeError;
use crate::discovery::NetworkDiscoveryState;

/// Chunk size (64 KiB) used when streaming byte ranges to keep RAM usage tiny.
const STREAM_CHUNK_BYTES: usize = 64 * 1024;

/// Maximum byte window (2 MiB) fetched on a single progressive P2P range request.
/// Capping open-ended `Range: bytes=start-` requests lets browsers start 4K playback
/// and scrub anywhere on the timeline immediately instead of waiting for the entire file.
const PROGRESSIVE_WINDOW_BYTES: u64 = 2 * 1024 * 1024;

/// Source hint enabling on-demand Bao chunk-range streaming for a remote blob.
#[derive(Clone, Copy, Debug)]
pub struct RemoteBlobHint {
    pub creator: ChannelId,
    pub total_size: u64,
}

#[derive(Clone)]
struct GatewayState {
    blobs: Store,
    boost_tx: broadcast::Sender<SignedBoost>,
    endpoint: Endpoint,
    discovery: Arc<NetworkDiscoveryState>,
    remote_hints: Arc<RwLock<HashMap<BlobHash, RemoteBlobHint>>>,
    inflight_locks: Arc<Mutex<HashMap<BlobHash, Arc<Mutex<()>>>>>,
    bytes_fetched: Arc<AtomicU64>,
}

/// Handle to a running loopback HTTP `206` gateway.
pub struct HttpRangeGateway {
    addr: SocketAddr,
    remote_hints: Arc<RwLock<HashMap<BlobHash, RemoteBlobHint>>>,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

impl HttpRangeGateway {
    /// Start the loopback HTTP gateway on `127.0.0.1:<port>` (`0` selects an ephemeral port).
    pub(crate) async fn start(
        port: u16,
        blobs: Store,
        boost_tx: broadcast::Sender<SignedBoost>,
        endpoint: Endpoint,
        discovery: Arc<NetworkDiscoveryState>,
        bytes_fetched: Arc<AtomicU64>,
    ) -> Result<Self, NodeError> {
        let bind_addr = SocketAddr::from(([127, 0, 0, 1], port));
        let listener = TcpListener::bind(bind_addr)
            .await
            .map_err(|e| NodeError::Transport(format!("bind loopback http gateway: {e}")))?;
        let local_addr = listener
            .local_addr()
            .map_err(|e| NodeError::Transport(format!("gateway local_addr: {e}")))?;

        let remote_hints = Arc::new(RwLock::new(HashMap::new()));
        let state = GatewayState {
            blobs,
            boost_tx,
            endpoint,
            discovery,
            remote_hints: remote_hints.clone(),
            inflight_locks: Arc::new(Mutex::new(HashMap::new())),
            bytes_fetched,
        };
        let app = Router::new()
            .route("/blob/{hash}", get(serve_blob_range))
            .route("/obs-alerts", get(serve_obs_alerts))
            .route("/obs-overlay", get(serve_obs_overlay))
            .with_state(state);

        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        tokio::spawn(async move {
            let server = axum::serve(listener, app).with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            });
            let _ = server.await;
        });

        Ok(Self {
            addr: local_addr,
            remote_hints,
            shutdown_tx: Some(shutdown_tx),
        })
    }

    /// Register a remote creator & expected byte size so `GET /blob/{hash}` can fetch
    /// missing Bao chunk ranges lazily on demand over QUIC without downloading the whole file.
    pub async fn register_remote_hint(&self, hash: BlobHash, hint: RemoteBlobHint) {
        self.remote_hints.write().await.insert(hash, hint);
    }

    /// Loopback socket address (`127.0.0.1:<port>`).
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Base URL (`http://127.0.0.1:<port>`).
    pub fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// Full streaming URL for a specific BLAKE3 `BlobHash`.
    pub fn blob_url(&self, hash: &BlobHash) -> String {
        format!("http://{}/blob/{}", self.addr, hash.to_hex())
    }

    /// Gracefully stop the loopback HTTP gateway.
    pub fn shutdown(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

impl Drop for HttpRangeGateway {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Fetches only the missing Bao chunks covering `start..=end` from `hint.creator` into `FsStore`.
///
/// Tricky concurrency detail:
/// Browsers frequently issue overlapping HTTP byte-range requests during seeks. Serializing
/// remote fetches per `BlobHash` prevents duplicate QUIC downloads and concurrent partial writes,
/// while checking `observe(hash)` inside the lock immediately short-circuits already-cached ranges.
async fn ensure_range_present(
    state: &GatewayState,
    blob_hash: BlobHash,
    iroh_hash: iroh_blobs::Hash,
    hint: RemoteBlobHint,
    start: u64,
    end: u64,
) -> Result<(), String> {
    let blob_lock = {
        let mut guard = state.inflight_locks.lock().await;
        guard
            .entry(blob_hash)
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    };
    let _per_blob_guard = blob_lock.lock().await;

    let end_exclusive = end.saturating_add(1);
    let needed = ChunkRanges::bytes(start..end_exclusive);

    // Fast path: check if the local partial/complete blob already contains every needed Bao chunk.
    match state.blobs.blobs().status(iroh_hash).await {
        Ok(BlobStatus::Complete { .. }) => return Ok(()),
        Ok(BlobStatus::Partial { .. }) => {
            if let Ok(stream) = state.blobs.blobs().observe(iroh_hash).stream().await {
                let mut stream = std::pin::pin!(stream);
                if let Some(bitfield) = stream.next().await
                    && bitfield.ranges.is_superset(&needed)
                {
                    return Ok(());
                }
            }
        }
        Ok(BlobStatus::NotFound) | Err(_) => {}
    }

    let peer_addr = match state.discovery.known_peer_addr(&hint.creator) {
        Some(addr) => addr,
        None => {
            let ep_id = EndpointId::from_bytes(hint.creator.as_bytes())
                .map_err(|e| format!("invalid creator EndpointId: {e}"))?;
            EndpointAddr::from(ep_id)
        }
    };

    let conn = state
        .endpoint
        .connect(peer_addr, iroh_blobs::ALPN)
        .await
        .map_err(|e| format!("dial creator for progressive range: {e}"))?;

    let req = GetRequest::blob_ranges(iroh_hash, needed);
    let res = state
        .blobs
        .remote()
        .execute_get(conn.clone(), req)
        .complete()
        .await;
    conn.close(0u32.into(), b"range-done");

    res.map_err(|e| format!("fetch progressive range {start}..={end}: {e}"))?;
    state
        .bytes_fetched
        .fetch_add(end - start + 1, Ordering::Relaxed);
    Ok(())
}

/// Serves `GET /blob/{hash}` with RFC 9110 `Accept-Ranges: bytes`, `206 Partial Content`,
/// and lazy BLAKE3-verified P2P Bao chunk fetching for remote videos.
async fn serve_blob_range(
    State(state): State<GatewayState>,
    Path(hash_hex): Path<String>,
    headers: HeaderMap,
) -> Response {
    let Ok(blob_hash) = BlobHash::from_hex(&hash_hex) else {
        return (StatusCode::BAD_REQUEST, "invalid blake3 hex hash").into_response();
    };
    let iroh_hash = iroh_blobs::Hash::from_bytes(*blob_hash.as_bytes());

    let remote_hint = state.remote_hints.read().await.get(&blob_hash).copied();
    let (is_complete, total_size) = match state.blobs.blobs().status(iroh_hash).await {
        Ok(BlobStatus::Complete { size }) => (true, size),
        Ok(BlobStatus::Partial { size }) => {
            match size.or_else(|| remote_hint.map(|h| h.total_size)) {
                Some(sz) => (false, sz),
                None => return (StatusCode::NOT_FOUND, "blob size unknown").into_response(),
            }
        }
        Ok(BlobStatus::NotFound) => match remote_hint {
            Some(h) if h.total_size > 0 => (false, h.total_size),
            _ => return (StatusCode::NOT_FOUND, "blob not complete locally").into_response(),
        },
        Err(e) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("blob status error: {e}"),
            )
                .into_response();
        }
    };

    if total_size == 0 {
        return Response::builder()
            .status(StatusCode::OK)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CONTENT_LENGTH, "0")
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .body(Body::empty())
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    }

    let range_header = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok());

    let (mut status, start, mut end) = match range_header {
        Some(raw) => match parse_single_byte_range(raw, total_size) {
            Some((s, e)) => (StatusCode::PARTIAL_CONTENT, s, e),
            None => {
                return Response::builder()
                    .status(StatusCode::RANGE_NOT_SATISFIABLE)
                    .header(header::CONTENT_RANGE, format!("bytes */{total_size}"))
                    .body(Body::empty())
                    .unwrap_or_else(|_| StatusCode::RANGE_NOT_SATISFIABLE.into_response());
            }
        },
        None => (StatusCode::OK, 0, total_size - 1),
    };

    if !is_complete {
        // Clamp progressive P2P fetches to a 2 MiB window so seeking/startup stays instant.
        let window_end = start
            .saturating_add(PROGRESSIVE_WINDOW_BYTES - 1)
            .min(total_size - 1);
        if end > window_end {
            end = window_end;
            status = StatusCode::PARTIAL_CONTENT;
        }
        if let Some(hint) = remote_hint
            && let Err(e) = ensure_range_present(&state, blob_hash, iroh_hash, hint, start, end).await
        {
            return (StatusCode::BAD_GATEWAY, e).into_response();
        }
    }

    let content_len = end - start + 1;
    let mut reader = state.blobs.blobs().reader(iroh_hash);
    if start > 0
        && let Err(e) = reader.seek(SeekFrom::Start(start)).await
    {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("blob seek failed: {e}"),
        )
            .into_response();
    }

    // Bound the reader strictly to `content_len` and stream in 64 KiB chunks (zero full-file buffering).
    let limited = reader.take(content_len);
    let stream = ReaderStream::with_capacity(limited, STREAM_CHUNK_BYTES);
    let body = Body::from_stream(stream);

    let mut builder = Response::builder()
        .status(status)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, content_len.to_string())
        .header(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/octet-stream"),
        );

    if status == StatusCode::PARTIAL_CONTENT {
        builder = builder.header(
            header::CONTENT_RANGE,
            format!("bytes {start}-{end}/{total_size}"),
        );
    }

    builder
        .body(body)
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// Parses a single RFC 9110 `Range: bytes=...` specification into inclusive `(start, end)`.
///
/// Tricky edge cases handled:
/// - `bytes=1024-4095` -> `(1024, 4095)` (clamping `end` to `total_size - 1`)
/// - `bytes=1024-` -> `(1024, total_size - 1)`
/// - `bytes=-512` (suffix range) -> `(total_size.saturating_sub(512), total_size - 1)`
/// - Invalid/out-of-bounds ranges return `None` so caller responds `416 Range Not Satisfiable`.
fn parse_single_byte_range(header_val: &str, total_size: u64) -> Option<(u64, u64)> {
    let spec = header_val.trim().strip_prefix("bytes=")?;
    // Multi-range requests are rare for video seeking; take the first range cleanly.
    let first = spec.split(',').next()?.trim();
    let (raw_start, raw_end) = first.split_once('-')?;

    if raw_start.is_empty() {
        // Suffix byte range: `bytes=-N`
        let suffix: u64 = raw_end.parse().ok()?;
        if suffix == 0 {
            return None;
        }
        let start = total_size.saturating_sub(suffix);
        Some((start, total_size - 1))
    } else {
        let start: u64 = raw_start.parse().ok()?;
        if start >= total_size {
            return None;
        }
        let end = if raw_end.is_empty() {
            total_size - 1
        } else {
            let parsed_end: u64 = raw_end.parse().ok()?;
            if parsed_end < start {
                return None;
            }
            parsed_end.min(total_size - 1)
        };
        Some((start, end))
    }
}

/// Serves `GET /obs-alerts` as an SSE stream for verified `SignedBoost` SuperChat alerts.
async fn serve_obs_alerts(
    State(state): State<GatewayState>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let rx = state.boost_tx.subscribe();
    let stream = futures_util::stream::unfold(rx, |mut rx| async move {
        loop {
            match rx.recv().await {
                Ok(boost) => {
                    // Serialize compact alert metadata for local OBS Browser Source overlays.
                    let json = format!(
                        "{{\"slug\":\"{}\",\"amount\":\"{}\",\"rail\":\"{}\",\"message\":\"{}\"}}",
                        escape_json(&boost.creation_slug),
                        escape_json(&boost.display_amount),
                        escape_json(&boost.payment_rail),
                        escape_json(&boost.message),
                    );
                    return Some((Ok(Event::default().event("boost").data(json)), rx));
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    });

    Sse::new(stream).keep_alive(KeepAlive::default())
}

/// Serves `GET /obs-overlay` — a zero-dependency transparent HTML Browser Source overlay for
/// OBS Studio that listens to `/obs-alerts` SSE and renders verified SuperChat banners cleanly.
async fn serve_obs_overlay() -> axum::response::Html<&'static str> {
    axum::response::Html(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="UTF-8" />
<title>LocalPeer OBS SuperChat Overlay</title>
<style>
  html, body { margin: 0; padding: 0; background: transparent; overflow: hidden; font-family: -apple-system, BlinkMacSystemFont, 'Segoe UI', Inter, sans-serif; }
  #stack { position: fixed; top: 24px; left: 50%; transform: translateX(-50%); width: min(560px, 92vw); display: flex; flex-direction: column; gap: 12px; }
  .alert {
    background: linear-gradient(135deg, rgba(15, 23, 42, 0.96), rgba(6, 78, 59, 0.95));
    border: 2px solid #22d3ee; border-radius: 16px; padding: 16px 20px; color: #f8fafc;
    box-shadow: 0 18px 50px rgba(0, 0, 0, 0.55); animation: popIn 0.35s ease-out;
  }
  .top { display: flex; justify-content: space-between; align-items: center; gap: 12px; }
  .amt { font-size: 20px; font-weight: 800; color: #10b981; }
  .rail { font-size: 11px; font-weight: 700; text-transform: uppercase; letter-spacing: 0.08em; padding: 3px 9px; border-radius: 999px; background: rgba(34, 211, 238, 0.16); color: #22d3ee; }
  .msg { margin-top: 8px; font-size: 16px; line-height: 1.4; color: #e2e8f0; }
  @keyframes popIn { from { opacity: 0; transform: translateY(-16px) scale(0.95); } to { opacity: 1; transform: translateY(0) scale(1); } }
</style>
</head>
<body>
  <div id="stack"></div>
  <script>
    const stack = document.getElementById('stack');
    const es = new EventSource('/obs-alerts');
    es.addEventListener('boost', (ev) => {
      try {
        const b = JSON.parse(ev.data);
        const card = document.createElement('div');
        card.className = 'alert';
        const top = document.createElement('div');
        top.className = 'top';
        const amt = document.createElement('div');
        amt.className = 'amt';
        amt.textContent = '★ ' + (b.amount || 'SuperChat');
        const rail = document.createElement('div');
        rail.className = 'rail';
        rail.textContent = (b.rail || 'verified') + ' · Ed25519 Verified';
        top.appendChild(amt);
        top.appendChild(rail);
        const msg = document.createElement('div');
        msg.className = 'msg';
        msg.textContent = b.message || '';
        card.appendChild(top);
        card.appendChild(msg);
        stack.prepend(card);
        setTimeout(() => card.remove(), 9000);
      } catch {}
    });
  </script>
</body>
</html>"#,
    )
}

fn escape_json(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}
