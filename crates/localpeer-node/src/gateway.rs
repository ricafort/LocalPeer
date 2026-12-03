//! Loopback-only HTTP `206 Partial Content` streaming gateway and `/obs-alerts` SSE endpoint.
//!
//! Why a local `127.0.0.1` HTTP `206` gateway with progressive P2P range fetching:
//! Standard OS `<video>` / `<audio>` elements and Tauri webviews stream multi-gigabyte
//! faststart MP4/AV1 files natively using HTTP byte-range requests.
//! - For complete local blobs, `/blob/{hash}` streams directly from `iroh_blobs::api::Store`
//!   via `AsyncSeekExt` + 64 KiB `ReaderStream` with near-zero RAM overhead.
//! - For remote blobs registered via `register_remote_hint`, missing byte ranges are fetched
//!   lazily on demand over pooled QUIC connections using `GetRequest::blob_ranges(hash, missing)`
//!   in bounded 512 KiB windows with a progress-aware stall watchdog, immediately serving
//!   already-prefetched faststart prefixes and verifying every Bao chunk with BLAKE3 so 4K
//!   playback and timeline seeking start in ~1 second even across internet relay paths.

use std::collections::HashMap;
use std::convert::Infallible;
use std::io::SeekFrom;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use futures_util::{Stream, StreamExt};
use iroh::endpoint::Connection;
use iroh::{Endpoint, EndpointAddr, EndpointId};
use iroh_blobs::api::Store;
use iroh_blobs::api::blobs::BlobStatus;
use iroh_blobs::api::remote::GetProgressItem;
use iroh_blobs::protocol::{ChunkRanges, ChunkRangesExt, GetRequest};
use localpeer_proto::{BlobHash, ChannelId, SignedBoost};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{Mutex, RwLock, broadcast, oneshot};
use tokio::time::Instant;
use tokio_util::io::ReaderStream;

use crate::NodeError;
use crate::discovery::NetworkDiscoveryState;

/// Chunk size (64 KiB) used when streaming byte ranges to keep RAM usage tiny.
const STREAM_CHUNK_BYTES: usize = 64 * 1024;

/// Maximum byte window (512 KiB) fetched on a single progressive P2P range request.
/// Why 512 KiB instead of 2 MiB:
/// Cross-internet relayed connections start in QUIC slow-start; a 512 KiB window completes
/// quickly so `<video>` starts playback and seeks responsively without hitting stalls, while
/// sequential requests reuse the same persistent QUIC connection with near-zero overhead.
const PROGRESSIVE_WINDOW_BYTES: u64 = 512 * 1024;

/// Minimum contiguous locally cached prefix (64 KiB) served immediately on open-ended
/// `Range: bytes=start-` requests without waiting for additional remote chunks.
/// Lets `<video>` consume the 256 KiB faststart header prefetched by `/api/watch` in ~2 ms.
const MIN_CACHED_PREFIX_BYTES: u64 = 64 * 1024;

/// Timeout for establishing a QUIC connection to a candidate peer before failing over to
/// the next co-seeder or passive Blossom HTTP mirror.
const PEER_DIAL_TIMEOUT: Duration = Duration::from_secs(6);

/// Per-progress stall watchdog while streaming verified Bao chunks from a connected peer.
/// Resets whenever new verified bytes arrive so slower cross-internet links are never
/// aborted while actively transferring, whereas hung peers still fail over promptly.
const PEER_STALL_TIMEOUT: Duration = Duration::from_secs(12);

/// Hard ceiling for a single progressive range transfer from one peer so a trickle peer
/// cannot monopolize the per-blob lock indefinitely.
const PEER_MAX_TRANSFER_TIMEOUT: Duration = Duration::from_secs(45);

/// Bounded HTTP timeout when pulling a verified fallback blob from a passive Blossom/R2 mirror.
const BLOSSOM_FETCH_TIMEOUT: Duration = Duration::from_secs(30);

/// Monotonic counter ensuring concurrent Blossom fallback staging files never collide.
static MIRROR_TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Multi-source hint enabling on-demand Bao chunk-range swarming + Blossom HTTP fallback.
///
/// Why multiple sources instead of a single creator:
/// On a popular video, a creator's home upload pipe saturates quickly. Tracking co-seeding
/// fans/seedboxes (`seeders`) plus optional creator-owned passive HTTP/R2 mirrors
/// (`blossom_mirrors`) lets `HttpRangeGateway` offload the creator and keep playback working
/// even if the creator's laptop goes offline, while still verifying every byte with BLAKE3.
#[derive(Clone, Debug)]
pub struct RemoteBlobHint {
    pub creator: ChannelId,
    /// Additional co-seeding peers (fans, seedboxes) known to hold this blob.
    pub seeders: Vec<ChannelId>,
    /// Optional passive HTTP/Blossom/Cloudflare R2 mirror base URLs (BUD-01 `/{blake3_hex}`).
    pub blossom_mirrors: Vec<String>,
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
    /// Persistent `iroh-blobs` QUIC connections keyed by peer `ChannelId`.
    /// Why pool connections instead of dialing per HTTP range request:
    /// `iroh-blobs` multiplexes unlimited bidirectional streams on one QUIC connection.
    /// Reusing the connection avoids repeated DHT/relay handshakes, lets QUIC congestion
    /// control stay ramped up, and gives `iroh` NAT hole-punching time to upgrade from
    /// relay to direct UDP mid-stream.
    peer_conns: Arc<StdMutex<HashMap<ChannelId, Connection>>>,
    bytes_fetched: Arc<AtomicU64>,
    http_client: reqwest::Client,
}

/// Handle to a running loopback HTTP `206` gateway.
pub struct HttpRangeGateway {
    addr: SocketAddr,
    state: GatewayState,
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

        let http_client = reqwest::Client::builder()
            .timeout(BLOSSOM_FETCH_TIMEOUT)
            .build()
            .map_err(|e| NodeError::Transport(format!("build blossom fallback http client: {e}")))?;

        let remote_hints = Arc::new(RwLock::new(HashMap::new()));
        let state = GatewayState {
            blobs,
            boost_tx,
            endpoint,
            discovery,
            remote_hints,
            inflight_locks: Arc::new(Mutex::new(HashMap::new())),
            peer_conns: Arc::new(StdMutex::new(HashMap::new())),
            bytes_fetched,
            http_client,
        };
        let app = Router::new()
            .route("/blob/{hash}", get(serve_blob_range).options(serve_blob_options))
            .route("/obs-alerts", get(serve_obs_alerts))
            .route("/obs-overlay", get(serve_obs_overlay))
            .with_state(state.clone());

        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        tokio::spawn(async move {
            let server = axum::serve(listener, app).with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            });
            let _ = server.await;
        });

        Ok(Self {
            addr: local_addr,
            state,
            shutdown_tx: Some(shutdown_tx),
        })
    }

    /// Register or merge a remote blob source hint (creator, co-seeders, passive Blossom mirrors,
    /// and expected byte size) so `GET /blob/{hash}` can swarm missing Bao chunks lazily on demand.
    pub async fn register_remote_hint(&self, hash: BlobHash, mut hint: RemoteBlobHint) {
        let mut hints = self.state.remote_hints.write().await;
        if let Some(existing) = hints.get(&hash) {
            // Preserve previously discovered co-seeders & mirrors when refreshing a hint.
            for s in &existing.seeders {
                if !hint.seeders.contains(s) {
                    hint.seeders.push(*s);
                }
            }
            for m in &existing.blossom_mirrors {
                if !hint.blossom_mirrors.contains(m) {
                    hint.blossom_mirrors.push(m.clone());
                }
            }
            if hint.total_size == 0 {
                hint.total_size = existing.total_size;
            }
        }
        hints.insert(hash, hint);
    }

    /// Record an additional co-seeding peer (fan or 24/7 seedbox) known to hold `hash`.
    pub async fn add_blob_seeder(&self, hash: BlobHash, seeder: ChannelId) {
        let mut hints = self.state.remote_hints.write().await;
        if let Some(existing) = hints.get_mut(&hash) {
            if !existing.seeders.contains(&seeder) {
                existing.seeders.push(seeder);
            }
        } else {
            hints.insert(
                hash,
                RemoteBlobHint {
                    creator: seeder,
                    seeders: vec![seeder],
                    blossom_mirrors: Vec::new(),
                    total_size: 0,
                },
            );
        }
    }

    /// Prefetch an inclusive byte range (`start..=end`) using the full multi-peer swarming +
    /// Blossom HTTP mirror fallback pipeline. Used by `prepare_progressive_stream` to warm the
    /// initial faststart header without duplicating transport failover logic.
    pub async fn prefetch_range(
        &self,
        hash: BlobHash,
        start: u64,
        end: u64,
    ) -> Result<(), NodeError> {
        let hint = self
            .state
            .remote_hints
            .read()
            .await
            .get(&hash)
            .cloned()
            .ok_or_else(|| NodeError::NotFound(format!("no remote hint registered for {hash}")))?;
        let iroh_hash = iroh_blobs::Hash::from_bytes(*hash.as_bytes());
        ensure_range_present(&self.state, hash, iroh_hash, &hint, start, end)
            .await
            .map_err(NodeError::Transport)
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

    /// Gracefully stop the loopback HTTP gateway and close any pooled peer QUIC connections.
    pub fn shutdown(&mut self) {
        if let Ok(mut guard) = self.state.peer_conns.lock() {
            for (_, conn) in guard.drain() {
                conn.close(0u32.into(), b"gateway-shutdown");
            }
        }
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

/// Build an ordered, deduplicated list of candidate P2P peers for `hint`.
///
/// Strategy: prioritize directly-addressed / online co-seeding fans & seedboxes first to
/// offload the creator's residential upload pipe, then fall back to `hint.creator`, and
/// finally any remaining seeders requiring DHT lookup.
fn ordered_candidate_peers(
    discovery: &NetworkDiscoveryState,
    hint: &RemoteBlobHint,
) -> Vec<ChannelId> {
    let mut ordered = Vec::with_capacity(hint.seeders.len() + 1);
    let mut push_unique = |ch: ChannelId| {
        if !ordered.contains(&ch) {
            ordered.push(ch);
        }
    };

    // 1. Directly addressed co-seeders first (LAN/seedbox/fan offload)
    for seeder in &hint.seeders {
        if *seeder != hint.creator && discovery.known_peer_addr(seeder).is_some() {
            push_unique(*seeder);
        }
    }
    // 2. Creator directly
    push_unique(hint.creator);
    // 3. Remaining seeders (DHT/relay lookup)
    for seeder in &hint.seeders {
        push_unique(*seeder);
    }
    ordered
}

/// Stream a blob from creator-owned passive HTTP/Blossom/R2 mirrors (`{base}/{blake3_hex}`),
/// verifying the exact BLAKE3 root hash chunk-by-chunk on disk before importing into `FsStore`.
///
/// Security invariants:
/// - Only `http://` and `https://` mirror URLs are permitted.
/// - Never buffers the full video in RAM; streams chunks into a temp file while hashing.
/// - Enforces `expected_size` ceiling (when > 0) so a rogue mirror cannot exhaust viewer disk.
/// - Any 1-bit mismatch against `blob_hash` deletes the temp file and rejects the mirror.
async fn fetch_from_blossom_mirrors(
    state: &GatewayState,
    blob_hash: BlobHash,
    mirrors: &[String],
    expected_size: u64,
) -> Result<(), String> {
    let blob_hex = blob_hash.to_hex();
    let mut last_err = String::from("no valid blossom mirrors configured");

    for raw_base in mirrors {
        let base = raw_base.trim().trim_end_matches('/');
        let lower = base.to_ascii_lowercase();
        if !lower.starts_with("http://") && !lower.starts_with("https://") {
            last_err = format!("rejected non-http(s) mirror URL '{base}'");
            continue;
        }
        let url = format!("{base}/{blob_hex}");

        let resp = match state.http_client.get(&url).send().await {
            Ok(r) if r.status().is_success() => r,
            Ok(r) => {
                last_err = format!("mirror {url} returned HTTP {}", r.status());
                continue;
            }
            Err(e) => {
                last_err = format!("mirror {url} request failed: {e}");
                continue;
            }
        };

        let tmp_path = temp_mirror_path(&blob_hex);
        let stream_res = async {
            let mut file = tokio::fs::File::create(&tmp_path)
                .await
                .map_err(|e| format!("create mirror temp file: {e}"))?;
            let mut hasher = blake3::Hasher::new();
            let mut written: u64 = 0;
            let mut body_stream = resp.bytes_stream();

            while let Some(chunk_res) = body_stream.next().await {
                let chunk = chunk_res.map_err(|e| format!("read mirror chunk from {url}: {e}"))?;
                written = written.saturating_add(chunk.len() as u64);
                if expected_size > 0 && written > expected_size {
                    return Err(format!(
                        "mirror {url} exceeded expected blob size ({written} > {expected_size})"
                    ));
                }
                hasher.update(&chunk);
                file.write_all(&chunk)
                    .await
                    .map_err(|e| format!("write mirror chunk: {e}"))?;
            }
            file.flush()
                .await
                .map_err(|e| format!("flush mirror temp file: {e}"))?;
            drop(file);

            let computed = hasher.finalize();
            if computed.as_bytes() != blob_hash.as_bytes() {
                return Err(format!(
                    "BLAKE3 tamper detected from mirror {url}: expected {blob_hex}, got {}",
                    computed.to_hex()
                ));
            }

            let abs_path = std::fs::canonicalize(&tmp_path).unwrap_or_else(|_| tmp_path.clone());
            state
                .blobs
                .blobs()
                .add_path(&abs_path)
                .with_tag()
                .await
                .map_err(|e| format!("import verified mirror blob into FsStore: {e}"))?;

            state.bytes_fetched.fetch_add(written, Ordering::Relaxed);
            Ok::<(), String>(())
        }
        .await;

        // Always delete the staging temp file regardless of verification outcome.
        let _ = tokio::fs::remove_file(&tmp_path).await;

        match stream_res {
            Ok(()) => return Ok(()),
            Err(e) => last_err = e,
        }
    }

    Err(last_err)
}

fn temp_mirror_path(blob_hex: &str) -> PathBuf {
    let seq = MIRROR_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let short = &blob_hex[..blob_hex.len().min(16)];
    std::env::temp_dir().join(format!("localpeer-mirror-{short}-{pid}-{seq}.bin"))
}

/// Returns the inclusive end byte offset of the contiguous locally cached range covering `start`,
/// if any. Uses `ChunkRanges::boundaries()` (alternating `[lo, hi)` 1 KiB Bao `ChunkNum`s).
fn cached_contiguous_end_from_ranges(
    ranges: &ChunkRanges,
    start: u64,
    total_size: u64,
) -> Option<u64> {
    if total_size == 0 || start >= total_size {
        return None;
    }
    let boundaries = ranges.boundaries();
    let mut i = 0;
    while i < boundaries.len() {
        let seg_start = boundaries[i].to_bytes();
        let seg_end_excl = boundaries
            .get(i + 1)
            .map(|c| c.to_bytes())
            .unwrap_or(total_size)
            .min(total_size);
        if start >= seg_start && start < seg_end_excl {
            return Some(seg_end_excl - 1);
        }
        if seg_start > start {
            break;
        }
        i += 2;
    }
    None
}

/// Snapshot the current local Bao bitfield for `iroh_hash` and return the inclusive end byte
/// of any contiguous locally cached range covering `start`.
async fn local_cached_contiguous_end(
    blobs: &Store,
    iroh_hash: iroh_blobs::Hash,
    start: u64,
    total_size: u64,
) -> Option<u64> {
    let stream = blobs.blobs().observe(iroh_hash).stream().await.ok()?;
    let mut stream = std::pin::pin!(stream);
    let bitfield = stream.next().await?;
    cached_contiguous_end_from_ranges(&bitfield.ranges, start, total_size)
}

/// Returns a live pooled QUIC connection to `peer_ch` (`reused = true`) or dials a fresh one
/// under `PEER_DIAL_TIMEOUT` and caches it for subsequent range requests (`reused = false`).
async fn get_or_connect_peer(
    state: &GatewayState,
    peer_ch: ChannelId,
) -> Result<(Connection, bool), String> {
    if let Ok(mut guard) = state.peer_conns.lock()
        && let Some(existing) = guard.get(&peer_ch)
    {
        if existing.close_reason().is_none() {
            return Ok((existing.clone(), true));
        }
        guard.remove(&peer_ch);
    }

    let is_relay_only = state.endpoint.bound_sockets().is_empty();
    let mut peer_addr = match state.discovery.known_peer_addr(&peer_ch) {
        Some(addr) => addr,
        None => match EndpointId::from_bytes(peer_ch.as_bytes()) {
            Ok(ep_id) => EndpointAddr::from(ep_id),
            Err(e) => return Err(format!("invalid EndpointId ({e})")),
        },
    };
    if is_relay_only {
        peer_addr.addrs.retain(|a| !a.is_ip());
    }
    let dial_timeout = if is_relay_only {
        Duration::from_secs(12)
    } else {
        PEER_DIAL_TIMEOUT
    };

    let conn = tokio::time::timeout(
        dial_timeout,
        state.endpoint.connect(peer_addr, iroh_blobs::ALPN),
    )
    .await
    .map_err(|_| "dial timed out".to_string())?
    .map_err(|e| format!("dial failed: {e}"))?;

    if let Ok(mut guard) = state.peer_conns.lock() {
        guard.insert(peer_ch, conn.clone());
    }
    Ok((conn, false))
}

/// Evicts a failed/stale pooled connection only if it is still the active entry for `peer_ch`.
fn evict_peer_conn(state: &GatewayState, peer_ch: &ChannelId, bad_conn: &Connection) {
    if let Ok(mut guard) = state.peer_conns.lock()
        && let Some(current) = guard.get(peer_ch)
        && current.stable_id() == bad_conn.stable_id()
    {
        guard.remove(peer_ch);
    }
}

/// Executes a Bao range `GetRequest` with a progress-aware stall watchdog.
///
/// Why progress-aware instead of a fixed short total timeout:
/// Over cross-internet relays or residential upload links, 512 KiB can take several seconds
/// even while bytes are arriving steadily. Resetting `PEER_STALL_TIMEOUT` on every verified
/// `GetProgressItem::Progress` event avoids aborting healthy streams while still failing over
/// promptly when a peer stalls or disconnects.
async fn execute_range_get_with_watchdog(
    state: &GatewayState,
    conn: Connection,
    req: GetRequest,
) -> Result<(), String> {
    let deadline = Instant::now() + PEER_MAX_TRANSFER_TIMEOUT;
    let progress = state.blobs.remote().execute_get(conn, req);
    let mut stream = std::pin::pin!(progress.stream());

    loop {
        let now = Instant::now();
        if now >= deadline {
            return Err("transfer exceeded max timeout".to_string());
        }
        let step_timeout = PEER_STALL_TIMEOUT.min(deadline - now);
        match tokio::time::timeout(step_timeout, stream.next()).await {
            Ok(Some(GetProgressItem::Progress(_))) => continue,
            Ok(Some(GetProgressItem::Done(_stats))) => return Ok(()),
            Ok(Some(GetProgressItem::Error(e))) => {
                return Err(format!("bao range fetch failed: {e}"));
            }
            Ok(None) => return Err("bao range stream closed unexpectedly".to_string()),
            Err(_) => return Err("stalled waiting for bao chunks".to_string()),
        }
    }
}

/// Computes which chunks in `needed` are still absent from the local `FsStore`.
/// Returns `Ok(None)` when the full range is already cached locally.
async fn compute_missing_chunks(
    blobs: &Store,
    iroh_hash: iroh_blobs::Hash,
    needed: &ChunkRanges,
) -> Option<ChunkRanges> {
    match blobs.blobs().status(iroh_hash).await {
        Ok(BlobStatus::Complete { .. }) => None,
        Ok(BlobStatus::Partial { .. }) => {
            if let Ok(stream) = blobs.blobs().observe(iroh_hash).stream().await {
                let mut stream = std::pin::pin!(stream);
                if let Some(bitfield) = stream.next().await {
                    let missing = needed - &bitfield.ranges;
                    if missing.is_empty() {
                        return None;
                    }
                    return Some(missing);
                }
            }
            Some(needed.clone())
        }
        Ok(BlobStatus::NotFound) | Err(_) => Some(needed.clone()),
    }
}

/// Fetches only the missing Bao chunks covering `start..=end` from co-seeding P2P peers
/// (failing over across `hint.seeders` + `hint.creator`), and if all P2P sources fail,
/// falls back to BLAKE3-verified passive HTTP/Blossom mirrors (`hint.blossom_mirrors`).
///
/// Tricky concurrency detail:
/// Browsers frequently issue overlapping HTTP byte-range requests during seeks. Serializing
/// remote fetches per `BlobHash` prevents duplicate QUIC downloads and concurrent partial writes,
/// while subtracting the local `observe(hash)` bitfield inside the lock guarantees we never
/// re-download already-verified chunks.
async fn ensure_range_present(
    state: &GatewayState,
    blob_hash: BlobHash,
    iroh_hash: iroh_blobs::Hash,
    hint: &RemoteBlobHint,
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

    // Fast path: skip networking completely if local partial/complete store covers `needed`.
    let mut missing = match compute_missing_chunks(&state.blobs, iroh_hash, &needed).await {
        Some(m) => m,
        None => return Ok(()),
    };

    let candidates = ordered_candidate_peers(&state.discovery, hint);
    let mut p2p_errors = Vec::new();

    for peer_ch in candidates {
        let short_id = &peer_ch.to_hex()[..12];

        // Allow one transparent reconnect if a cached pooled QUIC connection went stale
        // (e.g., peer restarted or NAT idle-expired the UDP mapping).
        for attempt in 0..2 {
            let (conn, reused) = match get_or_connect_peer(state, peer_ch).await {
                Ok(pair) => pair,
                Err(e) => {
                    p2p_errors.push(format!("{short_id}: {e}"));
                    break;
                }
            };

            let req = GetRequest::blob_ranges(iroh_hash, missing.clone());
            match execute_range_get_with_watchdog(state, conn.clone(), req).await {
                Ok(()) => {
                    // Keep `conn` open in `peer_conns` so subsequent progressive ranges
                    // reuse the warmed QUIC congestion window & hole-punched direct path.
                    state
                        .bytes_fetched
                        .fetch_add(end - start + 1, Ordering::Relaxed);
                    return Ok(());
                }
                Err(e) => {
                    evict_peer_conn(state, &peer_ch, &conn);
                    conn.close(0u32.into(), b"range-retry");
                    // Recompute `missing` because `iroh-blobs` persists verified chunks as they
                    // arrive; even a partial transfer before disconnect shrinks what remains.
                    match compute_missing_chunks(&state.blobs, iroh_hash, &needed).await {
                        None => return Ok(()),
                        Some(remaining) => missing = remaining,
                    }
                    if reused && attempt == 0 {
                        continue;
                    }
                    p2p_errors.push(format!("{short_id}: {e}"));
                    break;
                }
            }
        }
    }

    // All P2P seeders failed or timed out — try passive Blossom/R2 HTTP mirrors if configured.
    if !hint.blossom_mirrors.is_empty() {
        match fetch_from_blossom_mirrors(state, blob_hash, &hint.blossom_mirrors, hint.total_size)
            .await
        {
            Ok(()) => return Ok(()),
            Err(mirror_err) => {
                return Err(format!(
                    "all P2P peers failed ({}) and Blossom mirror fallback failed ({mirror_err})",
                    p2p_errors.join("; ")
                ));
            }
        }
    }

    Err(format!(
        "fetch progressive range {start}..={end} failed across all {} P2P candidate(s): {}",
        p2p_errors.len(),
        p2p_errors.join("; ")
    ))
}

/// Builds an error response for `/blob/{hash}` while preserving loopback-only CORS headers
/// so `<video crossorigin="anonymous">` receives real HTTP statuses instead of opaque CORS blocks.
fn blob_error_response(headers: &HeaderMap, status: StatusCode, msg: impl Into<String>) -> Response {
    let mut builder = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8");
    if let Some(allowed_origin) = allowed_loopback_origin(headers) {
        builder = apply_loopback_cors_headers(builder, &allowed_origin);
    }
    builder
        .body(Body::from(msg.into()))
        .unwrap_or_else(|_| status.into_response())
}

/// Serves `GET /blob/{hash}` with RFC 9110 `Accept-Ranges: bytes`, `206 Partial Content`,
/// and lazy BLAKE3-verified P2P Bao chunk fetching for remote videos.
async fn serve_blob_range(
    State(state): State<GatewayState>,
    Path(hash_hex): Path<String>,
    headers: HeaderMap,
) -> Response {
    let Ok(blob_hash) = BlobHash::from_hex(&hash_hex) else {
        return blob_error_response(&headers, StatusCode::BAD_REQUEST, "invalid blake3 hex hash");
    };
    let iroh_hash = iroh_blobs::Hash::from_bytes(*blob_hash.as_bytes());

    let remote_hint = state.remote_hints.read().await.get(&blob_hash).cloned();
    let (is_complete, total_size) = match state.blobs.blobs().status(iroh_hash).await {
        Ok(BlobStatus::Complete { size }) => (true, size),
        Ok(BlobStatus::Partial { size }) => {
            match size.or_else(|| remote_hint.as_ref().map(|h| h.total_size)) {
                Some(sz) => (false, sz),
                None => return blob_error_response(&headers, StatusCode::NOT_FOUND, "blob size unknown"),
            }
        }
        Ok(BlobStatus::NotFound) => match remote_hint.as_ref() {
            Some(h) if h.total_size > 0 => (false, h.total_size),
            _ => {
                return blob_error_response(
                    &headers,
                    StatusCode::NOT_FOUND,
                    "blob not complete locally",
                );
            }
        },
        Err(e) => {
            return blob_error_response(
                &headers,
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("blob status error: {e}"),
            );
        }
    };

    if total_size == 0 {
        let mut builder = Response::builder()
            .status(StatusCode::OK)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CONTENT_LENGTH, "0")
            .header(header::CONTENT_TYPE, "application/octet-stream");
        if let Some(allowed_origin) = allowed_loopback_origin(&headers) {
            builder = apply_loopback_cors_headers(builder, &allowed_origin);
        }
        return builder
            .body(Body::empty())
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    }

    let range_header = headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok());

    let (mut status, start, mut end, is_open_ended) = match range_header {
        Some(raw) => match parse_single_byte_range(raw, total_size) {
            Some((s, e, open_ended)) => (StatusCode::PARTIAL_CONTENT, s, e, open_ended),
            None => {
                let mut builder = Response::builder()
                    .status(StatusCode::RANGE_NOT_SATISFIABLE)
                    .header(header::CONTENT_RANGE, format!("bytes */{total_size}"));
                if let Some(allowed_origin) = allowed_loopback_origin(&headers) {
                    builder = apply_loopback_cors_headers(builder, &allowed_origin);
                }
                return builder
                    .body(Body::empty())
                    .unwrap_or_else(|_| StatusCode::RANGE_NOT_SATISFIABLE.into_response());
            }
        },
        None => (StatusCode::OK, 0, total_size - 1, true),
    };

    if !is_complete {
        // Why serve an already-cached contiguous prefix immediately on open-ended ranges:
        // `prepare_progressive_stream` prefetches the first 256 KiB faststart header (`moov`).
        // Returning that cached prefix right away lets `<video>` parse duration & render the
        // first frame in ~2 ms instead of blocking while fetching a larger window over the internet.
        let cached_end = if is_open_ended {
            local_cached_contiguous_end(&state.blobs, iroh_hash, start, total_size).await
        } else {
            None
        };

        if let Some(c_end) = cached_end
            && (c_end >= total_size - 1
                || c_end.saturating_sub(start).saturating_add(1) >= MIN_CACHED_PREFIX_BYTES)
        {
            if end > c_end {
                end = c_end;
                status = StatusCode::PARTIAL_CONTENT;
            }
        } else {
            // Clamp progressive P2P fetches to a 512 KiB window so startup and timeline seeking
            // stay responsive even over slower cross-internet relay paths.
            let window_end = start
                .saturating_add(PROGRESSIVE_WINDOW_BYTES - 1)
                .min(total_size - 1);
            if end > window_end {
                end = window_end;
                status = StatusCode::PARTIAL_CONTENT;
            }
        }

        if let Some(ref hint) = remote_hint
            && let Err(e) = ensure_range_present(&state, blob_hash, iroh_hash, hint, start, end).await
        {
            return blob_error_response(&headers, StatusCode::BAD_GATEWAY, e);
        }
    }

    let content_len = end - start + 1;

    // Sniff the first 16 bytes of the blob so browsers receive an accurate media MIME type
    // (`video/mp4`, `video/webm`, `text/vtt`, etc.) instead of generic `application/octet-stream`.
    let content_type = sniff_blob_content_type(&state.blobs, iroh_hash).await;

    let mut reader = state.blobs.blobs().reader(iroh_hash);
    if start > 0
        && let Err(e) = reader.seek(SeekFrom::Start(start)).await
    {
        return blob_error_response(
            &headers,
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("blob seek failed: {e}"),
        );
    }

    // Bound the reader strictly to `content_len` and stream in 64 KiB chunks (zero full-file buffering).
    let limited = reader.take(content_len);
    let stream = ReaderStream::with_capacity(limited, STREAM_CHUNK_BYTES);
    let body = Body::from_stream(stream);

    let mut builder = Response::builder()
        .status(status)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, content_len.to_string())
        .header(header::CONTENT_TYPE, HeaderValue::from_static(content_type));

    if status == StatusCode::PARTIAL_CONTENT {
        builder = builder.header(
            header::CONTENT_RANGE,
            format!("bytes {start}-{end}/{total_size}"),
        );
    }

    // Why loopback-only CORS headers are mandatory here:
    // The Studio/Viewer shell runs on `http://127.0.0.1:4780..4795` while `HttpRangeGateway`
    // listens on a separate ephemeral loopback port. Because `<video crossorigin="anonymous">`
    // is required for WebVTT `<track>` subtitles, browsers block cross-port playback unless
    // loopback `Origin` is explicitly allowed. External web origins remain strictly denied.
    if let Some(allowed_origin) = allowed_loopback_origin(&headers) {
        builder = apply_loopback_cors_headers(builder, &allowed_origin);
    }

    builder
        .body(body)
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

/// Handles CORS `OPTIONS /blob/{hash}` preflight requests from loopback `<video crossorigin="anonymous">`.
async fn serve_blob_options(headers: HeaderMap) -> Response {
    let mut builder = Response::builder().status(StatusCode::NO_CONTENT);
    if let Some(allowed_origin) = allowed_loopback_origin(&headers) {
        builder = apply_loopback_cors_headers(builder, &allowed_origin);
    }
    builder
        .body(Body::empty())
        .unwrap_or_else(|_| StatusCode::NO_CONTENT.into_response())
}

/// Returns the request's `Origin` header value ONLY when it is a local loopback origin
/// (`http://127.0.0.1`, `http://127.0.0.1:<port>`, `http://localhost`, `http://localhost:<port>`).
fn allowed_loopback_origin(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get(header::ORIGIN)?.to_str().ok()?.trim();
    let rest = raw
        .strip_prefix("http://127.0.0.1")
        .or_else(|| raw.strip_prefix("http://localhost"))?;
    let valid_suffix = rest.is_empty()
        || rest
            .strip_prefix(':')
            .is_some_and(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()));
    if valid_suffix {
        Some(raw.to_string())
    } else {
        None
    }
}

fn apply_loopback_cors_headers(
    builder: axum::http::response::Builder,
    origin: &str,
) -> axum::http::response::Builder {
    builder
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin)
        .header(header::ACCESS_CONTROL_ALLOW_METHODS, "GET, HEAD, OPTIONS")
        .header(header::ACCESS_CONTROL_ALLOW_HEADERS, "Range")
        .header(
            header::ACCESS_CONTROL_EXPOSE_HEADERS,
            "Content-Range, Accept-Ranges, Content-Length, Content-Type",
        )
        .header(header::VARY, "Origin")
}

/// Peek at most 16 header bytes of `iroh_hash` to determine an accurate media MIME type.
async fn sniff_blob_content_type(blobs: &Store, iroh_hash: iroh_blobs::Hash) -> &'static str {
    let mut reader = blobs.blobs().reader(iroh_hash);
    let mut head = [0u8; 16];
    let mut n = 0usize;
    while n < head.len() {
        match reader.read(&mut head[n..]).await {
            Ok(0) | Err(_) => break,
            Ok(read) => n += read,
        }
    }
    let b = &head[..n];
    // ISO-BMFF / MP4 / M4A / CMAF (`....ftyp` or `....styp` / `....moof`)
    if b.len() >= 8 && (&b[4..8] == b"ftyp" || &b[4..8] == b"styp" || &b[4..8] == b"moof") {
        return "video/mp4";
    }
    // WebM / Matroska EBML header
    if b.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return "video/webm";
    }
    // Ogg container
    if b.starts_with(b"OggS") {
        return "video/ogg";
    }
    // FLAC audio
    if b.starts_with(b"fLaC") {
        return "audio/flac";
    }
    // MP3 (ID3 tag or frame sync)
    if b.starts_with(b"ID3") || (b.len() >= 2 && b[0] == 0xFF && (b[1] & 0xE0) == 0xE0) {
        return "audio/mpeg";
    }
    // WebVTT subtitles
    if b.starts_with(b"WEBVTT") {
        return "text/vtt; charset=utf-8";
    }
    "application/octet-stream"
}

/// Parses a single RFC 9110 `Range: bytes=...` specification into `(start, end, is_open_ended)`
/// where `start..=end` is inclusive and `is_open_ended` is `true` for `bytes=start-` requests.
///
/// Tricky edge cases handled:
/// - `bytes=1024-4095` -> `(1024, 4095, false)` (clamping `end` to `total_size - 1`)
/// - `bytes=1024-` -> `(1024, total_size - 1, true)`
/// - `bytes=-512` (suffix range) -> `(total_size.saturating_sub(512), total_size - 1, false)`
/// - Invalid/out-of-bounds ranges return `None` so caller responds `416 Range Not Satisfiable`.
fn parse_single_byte_range(header_val: &str, total_size: u64) -> Option<(u64, u64, bool)> {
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
        Some((start, total_size - 1, false))
    } else {
        let start: u64 = raw_start.parse().ok()?;
        if start >= total_size {
            return None;
        }
        let (end, is_open_ended) = if raw_end.is_empty() {
            (total_size - 1, true)
        } else {
            let parsed_end: u64 = raw_end.parse().ok()?;
            if parsed_end < start {
                return None;
            }
            (parsed_end.min(total_size - 1), false)
        };
        Some((start, end, is_open_ended))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_single_byte_range_distinguishes_open_and_bounded_ranges() {
        assert_eq!(parse_single_byte_range("bytes=0-", 2_461_174), Some((0, 2_461_173, true)));
        assert_eq!(parse_single_byte_range("bytes=0-100", 2_461_174), Some((0, 100, false)));
        assert_eq!(parse_single_byte_range("bytes=-512", 10_000), Some((9_488, 9_999, false)));
        assert_eq!(parse_single_byte_range("bytes=10000-", 10_000), None);
        assert_eq!(parse_single_byte_range("bytes=500-400", 10_000), None);
    }

    #[test]
    fn cached_contiguous_end_handles_prefix_disjoint_and_full_ranges() {
        let empty = ChunkRanges::empty();
        assert_eq!(cached_contiguous_end_from_ranges(&empty, 0, 2_461_174), None);

        // First 256 KiB cached (`0..262144`)
        let prefix = ChunkRanges::bytes(0..262_144);
        assert_eq!(
            cached_contiguous_end_from_ranges(&prefix, 0, 2_461_174),
            Some(262_143)
        );
        assert_eq!(
            cached_contiguous_end_from_ranges(&prefix, 65_536, 2_461_174),
            Some(262_143)
        );
        assert_eq!(
            cached_contiguous_end_from_ranges(&prefix, 262_144, 2_461_174),
            None
        );

        // Disjoint prefix + tail (e.g., moov atom fetched at end of non-faststart MP4)
        let tail = ChunkRanges::bytes(2_400_000..2_461_174);
        let combined = &prefix | &tail;
        assert_eq!(
            cached_contiguous_end_from_ranges(&combined, 0, 2_461_174),
            Some(262_143)
        );
        assert_eq!(
            cached_contiguous_end_from_ranges(&combined, 2_400_000, 2_461_174),
            Some(2_461_173)
        );

        // Unbounded `ChunkRanges::all()` clamps cleanly to `total_size - 1`
        let all = ChunkRanges::all();
        assert_eq!(cached_contiguous_end_from_ranges(&all, 0, 1_000), Some(999));
    }

    #[test]
    fn blob_error_response_includes_loopback_cors_only() {
        let mut loopback_headers = HeaderMap::new();
        loopback_headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("http://127.0.0.1:4780"),
        );
        let resp = blob_error_response(&loopback_headers, StatusCode::BAD_GATEWAY, "peer timed out");
        assert_eq!(resp.status(), StatusCode::BAD_GATEWAY);
        assert_eq!(
            resp.headers()
                .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .and_then(|v| v.to_str().ok()),
            Some("http://127.0.0.1:4780")
        );

        let mut external_headers = HeaderMap::new();
        external_headers.insert(
            header::ORIGIN,
            HeaderValue::from_static("https://evil.example"),
        );
        let ext_resp = blob_error_response(&external_headers, StatusCode::BAD_GATEWAY, "peer timed out");
        assert!(ext_resp.headers().get(header::ACCESS_CONTROL_ALLOW_ORIGIN).is_none());
    }
}
