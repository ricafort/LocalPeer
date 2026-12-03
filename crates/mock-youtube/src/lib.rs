//! 100% offline test double for YouTube resumable uploads and Atom XML RSS feeds.
//!
//! Why this crate exists:
//! Protects the workspace's strict Google/YouTube quarantine invariant by binding
//! exclusively to `127.0.0.1` and implementing the exact 2-step `uploadType=resumable`
//! HTTP contract (`POST /upload/youtube/v3/videos` -> `Location` -> `PUT /upload-session/{id}`)
//! and `/feeds/videos.xml?channel_id=UC...` Atom XML responses locally.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::net::TcpListener;
use tokio::sync::oneshot;

/// Configuration for the offline localhost `mock-youtube` server.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MockYouTubeConfig {
    /// Bind address — MUST remain loopback (`127.0.0.1:0` for ephemeral test ports).
    pub bind_addr: SocketAddr,
}

impl Default for MockYouTubeConfig {
    fn default() -> Self {
        Self {
            bind_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
        }
    }
}

/// Recorded upload captured by `mock-youtube` for offline test assertions.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MockUploadRecord {
    /// Synthetic YouTube video ID returned to the client.
    pub video_id: String,
    /// Title extracted from the initial `POST ?uploadType=resumable` JSON body.
    pub title: String,
    /// Total media bytes received via `PUT /upload-session/{id}`.
    pub bytes_received: u64,
}

/// Synthetic Atom feed entry served by `GET /feeds/videos.xml?channel_id=...`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MockFeedEntry {
    /// Synthetic 11-char video ID.
    pub video_id: String,
    /// Video title.
    pub title: String,
    /// RFC 3339 published timestamp.
    pub published_rfc3339: String,
}

/// Errors produced by the offline mock server.
#[derive(Debug, Error)]
pub enum MockYouTubeError {
    /// Refused to bind to a non-loopback interface.
    #[error("mock-youtube may only bind to loopback addresses, got {0}")]
    NonLoopbackBind(SocketAddr),

    /// Underlying socket bind or server error.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// Validates that `cfg.bind_addr` is strictly loopback before starting the test double.
pub fn validate_loopback(cfg: &MockYouTubeConfig) -> Result<(), MockYouTubeError> {
    if !cfg.bind_addr.ip().is_loopback() {
        return Err(MockYouTubeError::NonLoopbackBind(cfg.bind_addr));
    }
    Ok(())
}

#[derive(Default)]
struct MockState {
    next_session: u64,
    base_url: String,
    sessions: HashMap<String, PendingSession>,
    uploads: Vec<MockUploadRecord>,
    feeds: HashMap<String, Vec<MockFeedEntry>>,
}

struct PendingSession {
    title: String,
    expected_len: Option<u64>,
    received_bytes: u64,
}

/// Running loopback `mock-youtube` test server.
pub struct MockYouTubeServer {
    addr: SocketAddr,
    state: Arc<Mutex<MockState>>,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

impl MockYouTubeServer {
    /// Spawn the offline mock server bound strictly to loopback (`cfg.bind_addr`).
    pub async fn spawn(cfg: MockYouTubeConfig) -> Result<Self, MockYouTubeError> {
        validate_loopback(&cfg)?;
        let listener = TcpListener::bind(cfg.bind_addr).await?;
        let addr = listener.local_addr()?;
        let base_url = format!("http://{addr}");

        let state = Arc::new(Mutex::new(MockState {
            base_url: base_url.clone(),
            ..Default::default()
        }));

        // Why 64 MiB body limit on `/upload-session/{session_id}`:
        // Axum defaults to a 2 MiB `Bytes` extractor cap, which rejects realistic offline media
        // upload tests (`413 Payload Too Large`). 64 MiB accommodates large resumable chunks while
        // keeping loopback test memory strictly bounded.
        const MAX_MOCK_UPLOAD_CHUNK_BYTES: usize = 64 * 1024 * 1024;
        let app = Router::new()
            .route("/upload/youtube/v3/videos", post(init_resumable_upload))
            .route(
                "/upload-session/{session_id}",
                put(upload_session_chunk).layer(DefaultBodyLimit::max(MAX_MOCK_UPLOAD_CHUNK_BYTES)),
            )
            .route("/feeds/videos.xml", get(serve_atom_feed))
            .with_state(state.clone());

        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        tokio::spawn(async move {
            let server = axum::serve(listener, app).with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            });
            let _ = server.await;
        });

        Ok(Self {
            addr,
            state,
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

    /// Register synthetic Atom feed items for `channel_id` (e.g., `"UC29czJJhZSwKqMWJceoVOiA"`).
    pub fn add_feed_entries(&self, channel_id: &str, entries: Vec<MockFeedEntry>) {
        if let Ok(mut guard) = self.state.lock() {
            guard
                .feeds
                .entry(channel_id.to_string())
                .or_default()
                .extend(entries);
        }
    }

    /// Return all completed uploads recorded by the mock server.
    pub fn uploads(&self) -> Vec<MockUploadRecord> {
        self.state
            .lock()
            .map(|g| g.uploads.clone())
            .unwrap_or_default()
    }

    /// Stop the loopback server cleanly.
    pub fn shutdown(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

impl Drop for MockYouTubeServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[derive(Deserialize)]
struct InitUploadQuery {
    #[serde(rename = "uploadType")]
    upload_type: Option<String>,
    #[allow(dead_code)]
    part: Option<String>,
}

#[derive(Deserialize)]
struct InitUploadBody {
    snippet: Option<InitUploadSnippet>,
}

#[derive(Deserialize)]
struct InitUploadSnippet {
    title: Option<String>,
}

/// Step 1 of YouTube Data API v3 resumable upload handshake.
async fn init_resumable_upload(
    State(state): State<Arc<Mutex<MockState>>>,
    Query(query): Query<InitUploadQuery>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if query.upload_type.as_deref() != Some("resumable") {
        return (StatusCode::BAD_REQUEST, "expected uploadType=resumable").into_response();
    }
    if headers.get("x-upload-content-type").is_none() {
        return (
            StatusCode::BAD_REQUEST,
            "missing X-Upload-Content-Type header",
        )
            .into_response();
    }
    let expected_len = headers
        .get("x-upload-content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok());

    let title = serde_json::from_slice::<InitUploadBody>(&body)
        .ok()
        .and_then(|b| b.snippet)
        .and_then(|s| s.title)
        .unwrap_or_else(|| "Untitled".to_string());

    let Ok(mut guard) = state.lock() else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    guard.next_session += 1;
    let session_id = format!("sess-{}", guard.next_session);
    let location = format!("{}/upload-session/{session_id}", guard.base_url);
    guard.sessions.insert(
        session_id,
        PendingSession {
            title,
            expected_len,
            received_bytes: 0,
        },
    );

    Response::builder()
        .status(StatusCode::OK)
        .header(header::LOCATION, location)
        .body(axum::body::Body::empty())
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// Step 2 of YouTube Data API v3 resumable upload handshake (`PUT /upload-session/{id}`).
async fn upload_session_chunk(
    State(state): State<Arc<Mutex<MockState>>>,
    Path(session_id): Path<String>,
    body: Bytes,
) -> Response {
    let Ok(mut guard) = state.lock() else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let Some(session) = guard.sessions.get_mut(&session_id) else {
        return (StatusCode::NOT_FOUND, "unknown upload session").into_response();
    };
    session.received_bytes += body.len() as u64;
    let complete = session
        .expected_len
        .is_none_or(|exp| session.received_bytes >= exp);

    if !complete {
        // RFC / Google Resumable Upload intermediate chunk status (`308 Resume Incomplete`)
        // including `Range: bytes=0-<last_byte>` so clients can verify exact byte progress.
        let mut builder = Response::builder().status(StatusCode::PERMANENT_REDIRECT);
        if session.received_bytes > 0 {
            let range_val = format!("bytes=0-{}", session.received_bytes - 1);
            builder = builder.header(header::RANGE, range_val);
        }
        return builder
            .body(axum::body::Body::empty())
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    }

    let finished = guard.sessions.remove(&session_id).expect("session existed");
    let video_id = format!("mockVid{:04}", guard.uploads.len() + 1);
    guard.uploads.push(MockUploadRecord {
        video_id: video_id.clone(),
        title: finished.title,
        bytes_received: finished.received_bytes,
    });

    let payload = serde_json::json!({
        "id": video_id,
        "status": {
            "uploadStatus": "uploaded"
        }
    });
    (StatusCode::OK, axum::Json(payload)).into_response()
}

#[derive(Deserialize)]
struct FeedQuery {
    channel_id: String,
}

/// Serves offline Atom XML matching YouTube's public `/feeds/videos.xml?channel_id=UC...` schema.
async fn serve_atom_feed(
    State(state): State<Arc<Mutex<MockState>>>,
    Query(query): Query<FeedQuery>,
) -> Response {
    let entries = state
        .lock()
        .ok()
        .and_then(|g| g.feeds.get(&query.channel_id).cloned())
        .unwrap_or_default();

    let mut xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <feed xmlns:yt=\"http://www.youtube.com/xml/schemas/2015\" xmlns=\"http://www.w3.org/2005/Atom\">\n\
         <yt:channelId>{}</yt:channelId>\n",
        escape_xml(&query.channel_id)
    );
    for e in entries {
        xml.push_str(&format!(
            "  <entry>\n\
             \x20   <yt:videoId>{vid}</yt:videoId>\n\
             \x20   <yt:channelId>{cid}</yt:channelId>\n\
             \x20   <title>{title}</title>\n\
             \x20   <link rel=\"alternate\" href=\"https://www.youtube.com/watch?v={vid}\"/>\n\
             \x20   <published>{pub_ts}</published>\n\
             \x20 </entry>\n",
            vid = escape_xml(&e.video_id),
            cid = escape_xml(&query.channel_id),
            title = escape_xml(&e.title),
            pub_ts = escape_xml(&e.published_rfc3339),
        ));
    }
    xml.push_str("</feed>\n");

    Response::builder()
        .status(StatusCode::OK)
        .header(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/atom+xml; charset=utf-8"),
        )
        .body(axum::body::Body::from(xml))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

fn escape_xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_non_loopback_bind_addresses() {
        let non_loopback = MockYouTubeConfig {
            bind_addr: SocketAddr::from(([0, 0, 0, 0], 0)),
        };
        assert!(matches!(
            validate_loopback(&non_loopback),
            Err(MockYouTubeError::NonLoopbackBind(_))
        ));

        let lan_addr = MockYouTubeConfig {
            bind_addr: SocketAddr::from(([192, 168, 1, 10], 8080)),
        };
        assert!(matches!(
            validate_loopback(&lan_addr),
            Err(MockYouTubeError::NonLoopbackBind(_))
        ));

        assert!(validate_loopback(&MockYouTubeConfig::default()).is_ok());
    }

    #[tokio::test]
    async fn supports_resumable_upload_larger_than_2mib() {
        let server = MockYouTubeServer::spawn(MockYouTubeConfig::default())
            .await
            .expect("spawn mock youtube");
        let client = reqwest::Client::new();

        // 3 MiB payload exceeds Axum's default 2 MiB body cap.
        let payload = vec![0xABu8; 3 * 1024 * 1024];
        let init_res = client
            .post(format!(
                "{}/upload/youtube/v3/videos?uploadType=resumable&part=snippet",
                server.base_url()
            ))
            .header("X-Upload-Content-Type", "video/mp4")
            .header("X-Upload-Content-Length", payload.len().to_string())
            .json(&serde_json::json!({ "snippet": { "title": "Large 3MiB Offline Video" } }))
            .send()
            .await
            .expect("init upload");
        assert_eq!(init_res.status(), StatusCode::OK);
        let location = init_res
            .headers()
            .get(header::LOCATION)
            .expect("location header")
            .to_str()
            .expect("utf8 location")
            .to_string();

        let put_res = client
            .put(&location)
            .body(payload.clone())
            .send()
            .await
            .expect("put 3MiB body");
        assert_eq!(put_res.status(), StatusCode::OK);

        let uploads = server.uploads();
        assert_eq!(uploads.len(), 1);
        assert_eq!(uploads[0].title, "Large 3MiB Offline Video");
        assert_eq!(uploads[0].bytes_received, payload.len() as u64);
    }

    #[tokio::test]
    async fn returns_308_with_range_header_for_chunked_resumable_upload() {
        let server = MockYouTubeServer::spawn(MockYouTubeConfig::default())
            .await
            .expect("spawn mock youtube");
        // Disable automatic redirects so we directly inspect the 308 Resume Incomplete response.
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("client");

        let init_res = client
            .post(format!(
                "{}/upload/youtube/v3/videos?uploadType=resumable",
                server.base_url()
            ))
            .header("X-Upload-Content-Type", "video/mp4")
            .header("X-Upload-Content-Length", "2048")
            .json(&serde_json::json!({ "snippet": { "title": "Chunked Upload" } }))
            .send()
            .await
            .expect("init");
        let location = init_res
            .headers()
            .get(header::LOCATION)
            .expect("location")
            .to_str()
            .expect("utf8")
            .to_string();

        let chunk1 = client
            .put(&location)
            .body(vec![1u8; 1024])
            .send()
            .await
            .expect("chunk 1");
        assert_eq!(chunk1.status(), StatusCode::PERMANENT_REDIRECT);
        assert_eq!(
            chunk1
                .headers()
                .get(header::RANGE)
                .and_then(|v| v.to_str().ok()),
            Some("bytes=0-1023")
        );

        let chunk2 = client
            .put(&location)
            .body(vec![2u8; 1024])
            .send()
            .await
            .expect("chunk 2");
        assert_eq!(chunk2.status(), StatusCode::OK);

        let uploads = server.uploads();
        assert_eq!(uploads.len(), 1);
        assert_eq!(uploads[0].bytes_received, 2048);
    }

    #[tokio::test]
    async fn serves_xml_escaped_atom_feed() {
        let server = MockYouTubeServer::spawn(MockYouTubeConfig::default())
            .await
            .expect("spawn mock youtube");
        server.add_feed_entries(
            "UCtest123",
            vec![MockFeedEntry {
                video_id: "abc12345678".to_string(),
                title: "Rust & <P2P> \"Escaping\" 'Test'".to_string(),
                published_rfc3339: "2026-12-03T00:00:00Z".to_string(),
            }],
        );

        let client = reqwest::Client::new();
        let res = client
            .get(format!(
                "{}/feeds/videos.xml?channel_id=UCtest123",
                server.base_url()
            ))
            .send()
            .await
            .expect("fetch atom feed");
        assert_eq!(res.status(), StatusCode::OK);
        let body = res.text().await.expect("xml body");
        assert!(body.contains("Rust &amp; &lt;P2P&gt; &quot;Escaping&quot; &apos;Test&apos;"));
    }
}
