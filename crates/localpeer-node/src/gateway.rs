//! Loopback-only HTTP `206 Partial Content` streaming gateway and `/obs-alerts` SSE endpoint.
//!
//! Why a local `127.0.0.1` HTTP `206` gateway:
//! Standard OS `<video>` / `<audio>` elements and Tauri webviews stream multi-gigabyte
//! faststart MP4/AV1 files natively using HTTP byte-range requests. Backing `/blob/{hash}`
//! directly with `iroh_blobs::api::Store::blobs().reader(hash)` + `AsyncSeekExt` + 64 KiB
//! chunked `ReaderStream` achieves instant seeking with near-zero RAM overhead.

use std::convert::Infallible;
use std::io::SeekFrom;
use std::net::SocketAddr;

use axum::Router;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use futures_util::Stream;
use iroh_blobs::api::Store;
use iroh_blobs::api::blobs::BlobStatus;
use localpeer_proto::{BlobHash, SignedBoost};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, oneshot};
use tokio_util::io::ReaderStream;

use crate::NodeError;

/// Chunk size (64 KiB) used when streaming byte ranges to keep RAM usage tiny.
const STREAM_CHUNK_BYTES: usize = 64 * 1024;

#[derive(Clone)]
struct GatewayState {
    blobs: Store,
    boost_tx: broadcast::Sender<SignedBoost>,
}

/// Handle to a running loopback HTTP `206` gateway.
pub struct HttpRangeGateway {
    addr: SocketAddr,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

impl HttpRangeGateway {
    /// Start the loopback HTTP gateway on `127.0.0.1:<port>` (`0` selects an ephemeral port).
    pub async fn start(
        port: u16,
        blobs: Store,
        boost_tx: broadcast::Sender<SignedBoost>,
    ) -> Result<Self, NodeError> {
        let bind_addr = SocketAddr::from(([127, 0, 0, 1], port));
        let listener = TcpListener::bind(bind_addr)
            .await
            .map_err(|e| NodeError::Transport(format!("bind loopback http gateway: {e}")))?;
        let local_addr = listener
            .local_addr()
            .map_err(|e| NodeError::Transport(format!("gateway local_addr: {e}")))?;

        let state = GatewayState { blobs, boost_tx };
        let app = Router::new()
            .route("/blob/{hash}", get(serve_blob_range))
            .route("/obs-alerts", get(serve_obs_alerts))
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
            shutdown_tx: Some(shutdown_tx),
        })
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

/// Serves `GET /blob/{hash}` with RFC 9110 `Accept-Ranges: bytes` and `206 Partial Content`.
async fn serve_blob_range(
    State(state): State<GatewayState>,
    Path(hash_hex): Path<String>,
    headers: HeaderMap,
) -> Response {
    let Ok(blob_hash) = BlobHash::from_hex(&hash_hex) else {
        return (StatusCode::BAD_REQUEST, "invalid blake3 hex hash").into_response();
    };
    let iroh_hash = iroh_blobs::Hash::from_bytes(*blob_hash.as_bytes());

    let total_size = match state.blobs.blobs().status(iroh_hash).await {
        Ok(BlobStatus::Complete { size }) => size,
        Ok(_) => return (StatusCode::NOT_FOUND, "blob not complete locally").into_response(),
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

    let (status, start, end) = match range_header {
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

fn escape_json(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}
