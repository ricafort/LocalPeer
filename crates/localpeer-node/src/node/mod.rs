//! Live `LocalPeerNode` runtime uniting `iroh 1.5`, `iroh-blobs 0.105`, `iroh-gossip 0.103`,
//! `SqliteReplicaStore`, subscriber auto-pinning LRU, and the loopback HTTP `206` gateway.

#![allow(unused_imports)]
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use bytes::Bytes;
use futures_util::StreamExt;
use futures_util::future::join_all;
use iroh::address_lookup::MemoryLookup;
use iroh::endpoint::presets;
use iroh::protocol::Router;
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMap, RelayMode, RelayUrl, SecretKey};
use iroh_blobs::api::Store;
use iroh_blobs::protocol::GetRequest;
use iroh_blobs::store::fs::FsStore;
use iroh_blobs::{BlobsProtocol, HashAndFormat};
use iroh_gossip::{Event as GossipEvent, Gossip, GossipSender};
use iroh_mainline_address_lookup::DhtAddressLookup;
use iroh_mdns_address_lookup::{DiscoveryEvent as MdnsDiscoveryEvent, MdnsAddressLookup};
use localpeer_proto::{
    BlobHash, CaptionTrack, ChannelId, ChannelProfile, ChapterSegment, CommentEntry,
    CreationManifest, CreationRef, DisputeNotice, LicenseKind, LiveSegmentAnnouncement, MediaKind,
    MediaRendition, MembershipPass, PaymentMethod, PerceptualHash, ReactionEntry, SignedBoost,
    SignedEnvelope, SigningIdentity, SponsorSlotManifest, SubscribeEntry, ThreadModerationList,
    VanityDomainProof,
    canonical_cbor_bytes, compute_pow, format_dns_txt_record, format_handle, normalize_slug,
};
use serde::{Deserialize, Serialize};
use tokio::sync::{RwLock, broadcast};
use tracing::{debug, info, warn};

use crate::dht_directory::{DhtDirectory, extract_search_keywords, sharded_topic_slot};
use crate::discovery::{
    DiscoveredPeer, DiscoveredPeerSummary, DiscoveryGossipMessage, DiscoveryNotification,
    LiveStreamSnapshot, MAX_DISCOVERY_GOSSIP_BYTES, NetworkDiscoveryState,
    global_directory_topic_id, normalize_topic_tag, tag_topic_id,
};
use crate::gateway::{HttpRangeGateway, RemoteBlobHint};
use crate::live::ChunkedBlobLive;
use crate::rpc::{LocalPeerRpcHandler, RemoteSeedboxClient};
use crate::store::{SqliteReplicaStore, StoredDisputeNotice};
use crate::sync::{LocalPeerSyncHandler, SyncRecord, fetch_records_since, push_records};
use crate::{
    LOCALPEER_RPC_ALPN, LOCALPEER_SYNC_ALPN, LiveTransport, NodeConfig, NodeError, RelaySetting,
    ReplicaStore, UploadBandwidthLimiter,
};


pub(crate) mod discovery_sync;
mod live;
mod publishing;
mod safety_wot;

pub use publishing::MemberStreamInfo;

/// Active local broadcast session metadata exposed to Studio & OBS RTMP ingest.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ActiveLiveSession {
    pub slug: String,
    pub title: String,
    pub description_md: String,
    pub tags: Vec<String>,
    pub rtmp_server_url: String,
    pub stream_key: String,
    pub simulcast_rtmp_url: Option<String>,
    pub started_at: u64,
    pub segment_count: u64,
}

/// Result returned when subscribing to a creator and catching up over QUIC.
#[derive(Clone, Debug)]
pub struct SubscribeSyncSummary {
    /// Number of signed metadata/social records ingested from the peer.
    pub records_ingested: usize,
    /// Number of media blobs downloaded and auto-pinned locally.
    pub blobs_pinned: usize,
    /// Number of stale auto-pinned blobs evicted to stay within `auto_pin_budget_bytes`.
    pub blobs_evicted: usize,
}

/// Running LocalPeer P2P node holding the `iroh 1.5` Router, blob vault, SQLite store,
/// global `iroh-gossip` discovery mesh, and loopback HTTP `206` gateway.
pub struct LocalPeerNode {
    identity: SigningIdentity,
    config: NodeConfig,
    endpoint: Endpoint,
    router: Router,
    blobs: FsStore,
    live: ChunkedBlobLive,
    active_live: Arc<RwLock<Option<ActiveLiveSession>>>,
    gossip: Gossip,
    store: SqliteReplicaStore,
    gateway: HttpRangeGateway,
    boost_tx: broadcast::Sender<SignedBoost>,
    discovery: Arc<NetworkDiscoveryState>,
    memory_lookup: MemoryLookup,
    dht_dir: Option<Arc<DhtDirectory>>,
    bytes_fetched: Arc<AtomicU64>,
    blobs_fetched: Arc<AtomicU64>,
    bytes_uploaded: Arc<AtomicU64>,
    upload_limiter: UploadBandwidthLimiter,
    started_at: u64,
    auto_pin_budget_bytes: Arc<AtomicU64>,
    auto_pin_enabled: Arc<AtomicBool>,
    /// All background task handles (including dynamically joined `#topic` gossip rooms and
    /// ephemeral pairing cleanup timers) so `shutdown()` aborts 100% of spawned tasks.
    bg_tasks: Arc<std::sync::Mutex<Vec<tokio::task::JoinHandle<()>>>>,
    /// In-memory cache of the parsed + Ed25519-verified `LocalSafetyPolicy` keyed by file mtime
    /// so hot watch/streaming paths don't re-read and re-verify `safety_policy.json` on every call.
    safety_cache: std::sync::RwLock<Option<(Option<SystemTime>, crate::LocalSafetyPolicy)>>,
    /// Lock-light exact + BadBits opaque refusal filter shared with `HttpRangeGateway`,
    /// `BlobsProtocol` QUIC provider interceptor, and `FsStore` GC protection callbacks.
    pub(crate) refused_filter: crate::safety::RefusedBlobFastFilter,
    /// FIFO ring of `live-mesh-*` blob tag names (capped at 64) so viewer live re-seeding
    /// never accumulates unbounded pinned 2-second segments on disk.
    live_mesh_tags: std::sync::Mutex<std::collections::VecDeque<String>>,
}


impl LocalPeerNode {
    /// Boot a `LocalPeerNode` backed by `config.data_dir` and bound to `identity`.
    ///
    /// Key design detail:
    /// Reuses `identity.to_seed_bytes()` directly as the `iroh::SecretKey` so the node's
    /// QUIC `EndpointId` and its protocol-level `ChannelId` are the exact same Ed25519 key.
    pub async fn start(identity: SigningIdentity, config: NodeConfig) -> Result<Self, NodeError> {
        std::fs::create_dir_all(&config.data_dir)
            .map_err(|e| NodeError::Storage(format!("create data_dir: {e}")))?;

        let db_path = config.data_dir.join("replica.sqlite");
        let blobs_dir = config.data_dir.join("blobs");
        let store = SqliteReplicaStore::open(&db_path)?;

        let initial_safety = crate::LocalSafetyPolicy::load_from_dir(&config.data_dir);
        let refused_filter = crate::safety::RefusedBlobFastFilter::from_policy(&initial_safety);
        let active_stream_hashes: Arc<std::sync::Mutex<std::collections::HashSet<iroh_blobs::Hash>>> =
            Arc::new(std::sync::Mutex::new(std::collections::HashSet::new()));

        // Enable `FsStore` garbage collection (2s sweep interval) so untagged ephemeral remote
        // thumbnails, evicted `autopin-*`/`live-mesh-*` cache items, and refused blobs purged via
        // `purge_refused_blob` are physically erased from disk while active progressive streams
        // (excluding any refused hash) stay protected.
        let gc_active_streams = active_stream_hashes.clone();
        let gc_refused = refused_filter.clone();
        let mut fs_opts = iroh_blobs::store::fs::options::Options::new(&blobs_dir);
        fs_opts.gc = Some(iroh_blobs::store::GcConfig {
            interval: Duration::from_secs(2),
            add_protected: Some(Arc::new(move |live| {
                if let Ok(guard) = gc_active_streams.lock() {
                    for h in guard.iter() {
                        let bh = BlobHash::from_bytes(*h.as_bytes());
                        if !gc_refused.is_refused(&bh) {
                            live.insert(*h);
                        }
                    }
                }
                Box::pin(async { iroh_blobs::store::ProtectOutcome::Continue })
            })),
        });
        std::fs::create_dir_all(&blobs_dir)
            .map_err(|e| NodeError::Storage(format!("create blobs_dir: {e}")))?;
        let blobs = FsStore::load_with_opts(blobs_dir.join("blobs.db"), fs_opts)
            .await
            .map_err(|e| NodeError::Storage(format!("load iroh-blobs FsStore: {e}")))?;

        let secret_key = SecretKey::from_bytes(&identity.to_seed_bytes());
        if config.relay_only && matches!(config.relay, RelaySetting::Disabled) {
            return Err(NodeError::Transport(
                "relay_only privacy mode requires an enabled relay (Default or Custom)".into(),
            ));
        }
        let relay_mode = match &config.relay {
            RelaySetting::Disabled => RelayMode::Disabled,
            RelaySetting::Default => RelayMode::Default,
            RelaySetting::Custom(urls) => {
                let mut parsed = Vec::with_capacity(urls.len());
                for raw in urls {
                    let url: RelayUrl = raw
                        .parse()
                        .map_err(|e| NodeError::Transport(format!("invalid relay url '{raw}': {e}")))?;
                    parsed.push(url);
                }
                RelayMode::Custom(RelayMap::from_iter(parsed))
            }
        };

        // Start from `presets::Minimal` so we never implicitly pull in n0's rate-limited dev DNS/relays.
        let memory_lookup = MemoryLookup::new();
        let mut builder = Endpoint::builder(presets::Minimal)
            .secret_key(secret_key)
            .relay_mode(relay_mode)
            .address_lookup(memory_lookup.clone());

        // Privacy Mode (`relay_only`): remove all direct IPv4/IPv6 UDP transports so this node
        // never binds/advertises home IP addresses and routes all encrypted QUIC strictly via relay.
        if config.relay_only {
            builder = builder.clear_ip_transports();
        }

        if config.enable_mainline_dht {
            builder = builder.address_lookup(DhtAddressLookup::builder());
        }

        let endpoint = builder
            .bind()
            .await
            .map_err(|e| NodeError::Transport(format!("bind iroh endpoint: {e}")))?;

        // Never advertise local LAN IPs via mDNS when Privacy Mode (`relay_only`) is active.
        let mdns_lookup = if config.enable_mdns && !config.relay_only {
            match MdnsAddressLookup::builder().build(endpoint.id()) {
                Ok(mdns) => {
                    if let Ok(services) = endpoint.address_lookup() {
                        services.add(mdns.clone());
                    }
                    Some(mdns)
                }
                Err(e) => {
                    warn!("LAN mDNS discovery unavailable, continuing without mDNS: {e}");
                    None
                }
            }
        } else {
            None
        };

        let local_channel = identity.channel_id();
        let started_at = unix_now();
        let gossip = Gossip::builder().spawn(endpoint.clone());
        let (boost_tx, _) = broadcast::channel::<SignedBoost>(128);
        let sync_handler = LocalPeerSyncHandler::new(
            local_channel,
            store.clone(),
            config.unknown_key_pow_bits,
            boost_tx.clone(),
        );
        // Restore persisted user vault settings (auto-pin budget, toggle & home-ISP upload cap)
        // before mounting `Router` so `LocalPeerRpcHandler` and `BlobsProtocol` share the exact
        // same live atomics from byte 0.
        let persisted_budget = store
            .get_setting("auto_pin_budget_bytes")
            .ok()
            .flatten()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(config.auto_pin_budget_bytes);
        let persisted_enabled = store
            .get_setting("auto_pin_enabled")
            .ok()
            .flatten()
            .and_then(|v| v.parse::<bool>().ok())
            .unwrap_or(config.auto_pin_enabled);
        let effective_max_upload_kbps = if config.max_upload_kbps > 0 {
            config.max_upload_kbps
        } else {
            store
                .get_setting("max_upload_kbps")
                .ok()
                .flatten()
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0)
        };
        let auto_pin_budget_bytes = Arc::new(AtomicU64::new(persisted_budget));
        let auto_pin_enabled = Arc::new(AtomicBool::new(persisted_enabled));
        let upload_limiter = UploadBandwidthLimiter::new(effective_max_upload_kbps);
        let bytes_uploaded = Arc::new(AtomicU64::new(0));
        let bytes_fetched = Arc::new(AtomicU64::new(0));
        let blobs_fetched = Arc::new(AtomicU64::new(0));

        // Restore persisted `public_discovery` preference across restarts (while honoring
        // explicit `--private-channel` CLI override when `config.public_discovery` is false).
        let effective_public_discovery = if !config.public_discovery {
            false
        } else {
            store
                .get_setting("public_discovery")
                .ok()
                .flatten()
                .and_then(|v| v.parse::<bool>().ok())
                .unwrap_or(config.public_discovery)
        };
        let discovery = NetworkDiscoveryState::new(local_channel, effective_public_discovery);
        if let Ok(initial_subs) = store.list_subscriptions().await {
            discovery.set_protected_channels(initial_subs);
        }

        let rpc_handler = LocalPeerRpcHandler::new(
            local_channel,
            config.data_dir.clone(),
            started_at,
            store.clone(),
            blobs.clone(),
            endpoint.clone(),
            discovery.clone(),
            memory_lookup.clone(),
            config.relay_only,
            config.unknown_key_pow_bits,
            auto_pin_budget_bytes.clone(),
            auto_pin_enabled.clone(),
            upload_limiter.clone(),
            bytes_uploaded.clone(),
            bytes_fetched.clone(),
        );

        // Use `InterceptLog` on `get` (and disable unused `get_many`) so this node can reject any
        // inbound P2P QUIC `GetRequest` for a refused `BlobHash` before a single byte leaves disk,
        // and `ThrottleMode::Intercept` to enforce home-ISP upload caps + exact byte counting.
        let (blob_events, mut blob_events_rx) = iroh_blobs::provider::events::EventSender::channel(
            512,
            iroh_blobs::provider::events::EventMask {
                connected: iroh_blobs::provider::events::ConnectMode::Notify,
                get: iroh_blobs::provider::events::RequestMode::InterceptLog,
                get_many: iroh_blobs::provider::events::RequestMode::Disabled,
                throttle: iroh_blobs::provider::events::ThrottleMode::Intercept,
                ..iroh_blobs::provider::events::EventMask::DEFAULT
            },
        );
        let blobs_protocol = BlobsProtocol::new(&blobs, Some(blob_events));

        let router = Router::builder(endpoint.clone())
            .accept(iroh_blobs::ALPN, blobs_protocol)
            .accept(iroh_gossip::ALPN, gossip.clone())
            .accept(LOCALPEER_SYNC_ALPN, sync_handler)
            .accept(LOCALPEER_RPC_ALPN, rpc_handler)
            .spawn();

        let blob_store_api: Store = blobs.clone().into();
        let allow_loopback_mirrors = matches!(config.relay, RelaySetting::Disabled);
        let gateway = HttpRangeGateway::start(
            config.http_gateway_port,
            blob_store_api,
            boost_tx.clone(),
            endpoint.clone(),
            discovery.clone(),
            bytes_fetched.clone(),
            allow_loopback_mirrors,
            refused_filter.clone(),
            active_stream_hashes,
        )
        .await?;

        let mut bg_tasks = Vec::new();

        // Direct P2P Stream & Outbound Seeded Telemetry (`v0.6.1`, `SPEC.md` §2.5) + Refusal Guard
        // + Home-ISP Upload Bandwidth Cap (`v0.8.0`):
        // Intercepts inbound `iroh-blobs` `GetRequest`s to block any refused hash at the QUIC
        // protocol boundary (`AbortReason::Permission`), paces outbound chunks through the shared
        // token-bucket limiter without head-of-line blocking, and records exact outbound payload
        // bytes served per `(creation_slug, remote_peer, utc_day)`.
        {
            let telemetry_store = store.clone();
            let provider_refused = refused_filter.clone();
            let limiter_bg = upload_limiter.clone();
            let bytes_uploaded_bg = bytes_uploaded.clone();
            let telemetry_task = tokio::spawn(async move {
                use iroh_blobs::provider::events::{AbortReason, ProviderMessage, RequestUpdate};
                let mut conn_peers: std::collections::HashMap<u64, String> =
                    std::collections::HashMap::new();
                while let Some(ev) = blob_events_rx.recv().await {
                    match ev {
                        ProviderMessage::ClientConnectedNotify(msg) => {
                            let peer_hex = msg
                                .inner
                                .endpoint_id
                                .map(|id| id.to_string())
                                .unwrap_or_else(|| format!("conn-{}", msg.inner.connection_id));
                            conn_peers.insert(msg.inner.connection_id, peer_hex);
                        }
                        ProviderMessage::ConnectionClosed(msg) => {
                            conn_peers.remove(&msg.inner.connection_id);
                        }
                        ProviderMessage::Throttle(msg) => {
                            bytes_uploaded_bg.fetch_add(msg.inner.size, Ordering::Relaxed);
                            let wait = limiter_bg.reserve(msg.inner.size);
                            if wait.is_zero() {
                                let _ = msg.tx.send(Ok(())).await;
                            } else {
                                // Spawn sleep off the main event loop so a throttled peer never
                                // head-of-line blocks other peers' `GetRequestReceived` or chunks.
                                tokio::spawn(async move {
                                    tokio::time::sleep(wait).await;
                                    let _ = msg.tx.send(Ok(())).await;
                                });
                            }
                        }
                        ProviderMessage::GetRequestReceived(mut msg) => {
                            let conn_id = msg.inner.connection_id;
                            let blob_hash =
                                BlobHash::from_bytes(*msg.inner.request.hash.as_bytes());
                            if provider_refused.is_refused(&blob_hash) {
                                let _ = msg.tx.send(Err(AbortReason::Permission)).await;
                                continue;
                            }
                            let _ = msg.tx.send(Ok(())).await;
                            let peer_hex = conn_peers
                                .get(&conn_id)
                                .cloned()
                                .unwrap_or_else(|| format!("conn-{conn_id}"));
                            let store_clone = telemetry_store.clone();
                            tokio::spawn(async move {
                                let mut payload_bytes = 0u64;
                                while let Ok(Some(upd)) = msg.rx.recv().await {
                                    match upd {
                                        RequestUpdate::Completed(done) => {
                                            payload_bytes =
                                                payload_bytes.saturating_add(done.stats.payload_bytes_sent);
                                        }
                                        RequestUpdate::Aborted(aborted) => {
                                            payload_bytes = payload_bytes
                                                .saturating_add(aborted.stats.payload_bytes_sent);
                                        }
                                        _ => {}
                                    }
                                }
                                if payload_bytes > 0
                                    && let Ok(Some((creator, slug, byte_len))) =
                                        store_clone.find_creation_by_blob(&blob_hash)
                                {
                                    let utc_day = unix_now() / 86_400;
                                    let threshold =
                                        localpeer_proto::direct_stream_view_threshold_bytes(
                                            byte_len,
                                        );
                                    let _ = store_clone.record_direct_p2p_transfer(
                                        &creator,
                                        &slug,
                                        &peer_hex,
                                        utc_day,
                                        payload_bytes,
                                        threshold,
                                    );
                                }
                            });
                        }
                        _ => {}
                    }
                }
            });
            bg_tasks.push(telemetry_task);
        }

        // Join the global LocalPeer discovery `iroh-gossip` mesh so online peers exchange
        // lightweight signed profiles and creation manifests in real time.
        if let Ok(topic) = gossip.subscribe(global_directory_topic_id(), vec![]).await {
            let (gossip_tx, gossip_rx) = topic.split();
            discovery.set_gossip_sender(gossip_tx.clone()).await;

            let disc = discovery.clone();
            let ep = endpoint.clone();
            let st = store.clone();
            let tx_clone = gossip_tx;
            bg_tasks.push(tokio::spawn(run_discovery_gossip_loop(
                gossip_rx,
                tx_clone,
                disc,
                ep,
                st,
                local_channel,
                "gossip".to_string(),
            )));
        }

        // Automatically discover other LocalPeer nodes on the same LAN/machine via mDNS,
        // join them into the global gossip mesh, and pull their lightweight signed catalog.
        if let Some(mdns) = mdns_lookup {
            let disc = discovery.clone();
            let ep = endpoint.clone();
            let st = store.clone();
            bg_tasks.push(tokio::spawn(async move {
                let mut stream = mdns.subscribe().await;
                while let Some(ev) = stream.next().await {
                    match ev {
                        MdnsDiscoveryEvent::Discovered { endpoint_info, .. } => {
                            let peer_id = endpoint_info.endpoint_id;
                            let peer_ch = ChannelId::from_bytes(*peer_id.as_bytes());
                            if peer_ch == local_channel {
                                continue;
                            }
                            let addr: EndpointAddr = endpoint_info.into();
                            disc.upsert_peer(peer_ch, "lan-mdns", true, Some(addr.clone()));
                            if let Some(tx) = disc.gossip_sender().await {
                                let _ = tx.join_peers(vec![peer_id]).await;
                                if disc.is_public_broadcast_enabled() {
                                    let _ = broadcast_catalog_from_store(&st, &local_channel, &tx)
                                        .await;
                                }
                            }
                            let ep_pull = ep.clone();
                            let disc_pull = disc.clone();
                            tokio::spawn(async move {
                                let _ = pull_peer_metadata_into_discovery(
                                    &ep_pull,
                                    &disc_pull,
                                    peer_ch,
                                    addr,
                                    "lan-mdns",
                                )
                                .await;
                            });
                        }
                        MdnsDiscoveryEvent::Expired { endpoint_id } => {
                            let peer_ch = ChannelId::from_bytes(*endpoint_id.as_bytes());
                            disc.mark_peer_offline(&peer_ch);
                        }
                        _ => {}
                    }
                }
            }));
        }

        // Dial any configured internet/LAN bootstrap peers in the background.
        if !config.bootstrap_peers.is_empty() {
            let targets = config.bootstrap_peers.clone();
            let ep = endpoint.clone();
            let disc = discovery.clone();
            let st = store.clone();
            let mem = memory_lookup.clone();
            let bootstrap_relay_only = config.relay_only;
            bg_tasks.push(tokio::spawn(async move {
                for raw in targets {
                    if let Ok((peer_ch, mut peer_addr)) = parse_peer_target(&raw) {
                        if peer_ch == local_channel {
                            continue;
                        }
                        if bootstrap_relay_only {
                            peer_addr.addrs.retain(|a| !a.is_ip());
                        }
                        if !peer_addr.addrs.is_empty() {
                            mem.add_endpoint_info(peer_addr.clone());
                        }
                        disc.upsert_peer(peer_ch, "bootstrap", true, Some(peer_addr.clone()));
                        if let Some(tx) = disc.gossip_sender().await {
                            let _ = tx.join_peers(vec![peer_addr.id]).await;
                            if disc.is_public_broadcast_enabled() {
                                let _ = broadcast_catalog_from_store(&st, &local_channel, &tx)
                                    .await;
                            }
                        }
                        let _ = tokio::time::timeout(
                            Duration::from_secs(12),
                            pull_peer_metadata_into_discovery(
                                &ep,
                                &disc,
                                peer_ch,
                                peer_addr,
                                "bootstrap",
                            ),
                        )
                        .await;
                    }
                }
            }));
        }

        // Initialize serverless BitTorrent Mainline DHT directory ONLY when DHT is enabled AND
        // Privacy Mode (`relay_only`) is OFF (DhtDirectory binds raw UDP sockets that would
        // expose the node's residential IP to public DHT peers).
        let dht_dir = if config.enable_mainline_dht && !config.relay_only {
            match DhtDirectory::new() {
                Ok(dir) => Some(Arc::new(dir)),
                Err(e) => {
                    warn!("DHT global directory unavailable, continuing without it: {e}");
                    None
                }
            }
        } else {
            None
        };

        // On startup, auto-discover online LocalPeer creators worldwide from the `"global"` DHT slot
        // so the Home / Discover feed populates automatically with zero manual ChannelId pasting.
        if let Some(ref dir) = dht_dir {
            let dir_bg = dir.clone();
            let ep = endpoint.clone();
            let disc = discovery.clone();
            let st = store.clone();
            // Honor persisted `public_discovery` preference (not only static CLI config).
            let public_on = effective_public_discovery;
            bg_tasks.push(tokio::spawn(async move {
                if public_on {
                    let mut slots = vec!["global".to_string()];
                    if let Ok(Some(prof)) = st.get_channel_profile(&local_channel).await {
                        slots.push(format!("handle:{}", prof.payload.slug));
                    }
                    if let Ok(creations) = st.list_creations(&local_channel).await {
                        for env in creations.iter().take(10) {
                            for tag in &env.payload.tags {
                                slots.push(sharded_topic_slot(tag, unix_now()));
                                slots.push(format!("topic:{tag}"));
                            }
                            for kw in extract_search_keywords(&env.payload.title) {
                                slots.push(format!("word:{kw}"));
                            }
                        }
                    }
                    dir_bg.announce_slots(slots, local_channel).await;
                }

                let found = dir_bg.lookup_slot("global").await;
                let futs = found.into_iter().filter(|c| *c != local_channel).map(|peer_ch| {
                    let ep_c = ep.clone();
                    let disc_c = disc.clone();
                    async move {
                        if let Ok(ep_id) = EndpointId::from_bytes(peer_ch.as_bytes()) {
                            let addr = EndpointAddr::from(ep_id);
                            if let Ok(Ok(_)) = tokio::time::timeout(
                                Duration::from_secs(5),
                                pull_peer_metadata_into_discovery(&ep_c, &disc_c, peer_ch, addr, "dht"),
                            )
                            .await
                                && let Some(tx) = disc_c.gossip_sender().await
                            {
                                let _ = tx.join_peers(vec![ep_id]).await;
                            }
                        }
                    }
                });
                join_all(futs).await;
            }));
        }

        info!(
            channel_id = %identity.channel_id(),
            gateway = %gateway.base_url(),
            mdns = config.enable_mdns,
            mainline_dht = config.enable_mainline_dht,
            "LocalPeerNode started"
        );

        // Background social outbox retry loop: automatically flushes any queued ViewReceipts,
        // Likes/Dislikes, Comments, or Subscription receipts that couldn't reach a creator
        // immediately (e.g., creator's PC was asleep or Privacy Mode cold DHT+relay lookup took >15s).
        {
            let outbox_store = store.clone();
            let outbox_ep = endpoint.clone();
            let outbox_disc = discovery.clone();
            let outbox_relay_only = config.relay_only;
            bg_tasks.push(tokio::spawn(async move {
                let mut ticker = tokio::time::interval(Duration::from_secs(30));
                ticker.tick().await; // skip immediate tick at t=0
                loop {
                    ticker.tick().await;
                    let _ = flush_pending_outbox_inner(
                        &outbox_store,
                        &outbox_ep,
                        &outbox_disc,
                        outbox_relay_only,
                    )
                    .await;
                }
            }));
        }

        let live = ChunkedBlobLive::new(blobs.clone());
        let active_live = Arc::new(RwLock::new(None));

        let node = Self {
            identity,
            config,
            endpoint,
            router,
            blobs,
            live,
            active_live,
            gossip,
            store,
            gateway,
            boost_tx,
            discovery,
            memory_lookup,
            dht_dir,
            bytes_fetched,
            blobs_fetched,
            bytes_uploaded,
            upload_limiter,
            started_at,
            auto_pin_budget_bytes,
            auto_pin_enabled,
            bg_tasks: Arc::new(std::sync::Mutex::new(bg_tasks)),
            safety_cache: std::sync::RwLock::new(None),
            refused_filter,
            live_mesh_tags: std::sync::Mutex::new(std::collections::VecDeque::new()),
        };

        // Rejoin any previously persisted `#topic` discovery shards so custom topic subscriptions
        // survive restarts automatically.
        let saved_topics: Vec<String> = node
            .store
            .get_setting("subscribed_topics")
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
            .unwrap_or_default();
        for tag in saved_topics {
            let _ = node.join_topic_mesh(&tag, Vec::new()).await;
        }

        Ok(node)
    }

    /// Current runtime auto-pin disk budget (bytes) and co-seeding enabled toggle.
    pub fn vault_settings(&self) -> (u64, bool) {
        (
            self.auto_pin_budget_bytes.load(Ordering::Relaxed),
            self.auto_pin_enabled.load(Ordering::Relaxed),
        )
    }

    /// Persist and apply a new auto-pin disk budget and co-seeding toggle, immediately evicting
    /// oldest cached foreign blobs if the budget was lowered (never touches creator's own uploads).
    pub async fn update_vault_settings(
        &self,
        budget_bytes: u64,
        enabled: bool,
    ) -> Result<usize, NodeError> {
        self.auto_pin_budget_bytes
            .store(budget_bytes, Ordering::Relaxed);
        self.auto_pin_enabled.store(enabled, Ordering::Relaxed);
        self.store
            .set_setting("auto_pin_budget_bytes", &budget_bytes.to_string())?;
        self.store
            .set_setting("auto_pin_enabled", &enabled.to_string())?;
        let evicted = self.store.enforce_auto_pin_budget(budget_bytes)?;
        let count = evicted.len();
        for ev in evicted {
            let _ = self
                .blobs
                .tags()
                .delete(format!("autopin-{}", ev.to_hex()))
                .await;
        }
        Ok(count)
    }

    /// Clear all cached auto-pinned blobs from subscribed channels (never deletes own uploads).
    pub async fn clear_cached_auto_pins(&self) -> Result<usize, NodeError> {
        let cleared = self.store.clear_auto_pin_ledger()?;
        let count = cleared.len();
        for hash in cleared {
            let _ = self
                .blobs
                .tags()
                .delete(format!("autopin-{}", hash.to_hex()))
                .await;
        }
        Ok(count)
    }

    /// Data directory path storing SQLite replica DB, blob vault, and staged uploads.
    pub fn data_dir(&self) -> &Path {
        &self.config.data_dir
    }

    /// Permanent cryptographic `ChannelId` of this node.
    pub fn channel_id(&self) -> ChannelId {
        self.identity.channel_id()
    }

    /// Exports the node's checksummed `LP1-...` recovery key for offline user backup.
    pub fn export_recovery_key(&self) -> String {
        localpeer_proto::encode_recovery_key(&self.identity)
    }

    /// Direct `iroh::EndpointAddr` (EndpointId + local socket addrs + optional relay URL).
    pub fn endpoint_addr(&self) -> EndpointAddr {
        self.endpoint.addr()
    }

    /// Underlying persistent SQLite replica store.
    pub fn store(&self) -> &SqliteReplicaStore {
        &self.store
    }

    /// Underlying `iroh-blobs` filesystem store.
    pub fn blobs(&self) -> &FsStore {
        &self.blobs
    }

    /// Loopback HTTP `206` gateway base URL (`http://127.0.0.1:<port>`).
    pub fn http_gateway_base_url(&self) -> String {
        self.gateway.base_url()
    }

    /// Loopback HTTP `206` streaming URL for a `BlobHash`.
    pub fn http_blob_url(&self, hash: &BlobHash) -> String {
        self.gateway.blob_url(hash)
    }

    /// Broadcast channel for verified `SignedBoost` OBS alerts.
    pub fn subscribe_boost_alerts(&self) -> broadcast::Receiver<SignedBoost> {
        self.boost_tx.subscribe()
    }

    /// Live stream of P2P discovery events (remote creations and online peers).
    pub fn subscribe_discovery_events(&self) -> broadcast::Receiver<DiscoveryNotification> {
        self.discovery.subscribe_events()
    }

    /// Returns whether public P2P discovery broadcasting is currently enabled for this channel.
    pub fn is_public_discovery_enabled(&self) -> bool {
        self.discovery.is_public_broadcast_enabled()
    }

    /// Enable or disable broadcasting this channel's signed metadata to the global P2P mesh
    /// and persist the preference in SQLite so it survives restarts.
    pub async fn set_public_discovery(&self, enabled: bool) -> Result<(), NodeError> {
        self.discovery.set_public_broadcast(enabled);
        self.store
            .set_setting("public_discovery", &enabled.to_string())?;
        if enabled {
            let _ = self.broadcast_local_catalog().await?;
        }
        Ok(())
    }

    /// List all remote peers discovered over LAN mDNS, `iroh-gossip`, DHT, or bootstrap links.
    pub fn discovered_peers(&self) -> Vec<DiscoveredPeer> {
        self.discovery.list_peers()
    }

    /// Returns the discovery mechanism recorded for `channel` (e.g. `"lan-mdns"`, `"bootstrap"`,
    /// `"gossip"`, `"dht"`), if seen in this session.
    pub fn peer_discovery_source(&self, channel: &ChannelId) -> Option<String> {
        self.discovery.peer_source(channel)
    }

    /// List all Ed25519-verified remote creation manifests discovered across the P2P network.
    pub fn discovered_creations(&self) -> Vec<SignedEnvelope<CreationManifest>> {
        self.discovery.list_creations()
    }

    /// Underlying `iroh-gossip` handle for topic subscriptions.
    pub fn gossip(&self) -> &Gossip {
        &self.gossip
    }

    /// Current `RelaySetting` active on this node (`Default`, `Custom(urls)`, or `Disabled`).
    pub fn relay_setting(&self) -> &RelaySetting {
        &self.config.relay
    }

    /// True when Privacy Mode (`relay_only` / `clear_ip_transports()`) is hiding home IPs.
    pub fn relay_only(&self) -> bool {
        self.config.relay_only
    }

    /// True when the raw-UDP Mainline DHT global directory is active (always `false` in `relay_only`
    /// Privacy Mode or when `enable_mainline_dht` is disabled).
    pub fn has_dht_directory(&self) -> bool {
        self.dht_dir.is_some()
    }

    /// Direct IPv4/IPv6 UDP sockets currently bound by the `iroh` endpoint (empty in `relay_only` mode).
    pub fn bound_sockets(&self) -> Vec<std::net::SocketAddr> {
        self.endpoint.bound_sockets()
    }

    /// Return the sorted list of normalized `#topic` gossip shards this node is actively joined to.
    pub async fn subscribed_topics(&self) -> Vec<String> {
        self.discovery.subscribed_topics().await
    }

    /// Returns `(blobs_fetched, bytes_fetched)` retrieved over P2P during this session.
    pub fn session_transfer_stats(&self) -> (u64, u64) {
        (
            self.blobs_fetched.load(Ordering::Relaxed),
            self.bytes_fetched.load(Ordering::Relaxed),
        )
    }

    /// Returns a cloneable handle to the shared home-ISP upload bandwidth limiter.
    pub fn upload_limiter(&self) -> UploadBandwidthLimiter {
        self.upload_limiter.clone()
    }

    /// Active home-ISP upload bandwidth cap in kilobits per second (`0` = unlimited).
    pub fn max_upload_kbps(&self) -> u64 {
        self.upload_limiter.max_upload_kbps()
    }

    /// Updates and persists the home-ISP upload bandwidth cap in kilobits per second
    /// (`0` = unlimited). Takes effect immediately across active P2P and HTTP transfers.
    pub fn set_max_upload_kbps(&self, kbps: u64) -> Result<(), NodeError> {
        self.upload_limiter.set_max_upload_kbps(kbps);
        self.store.set_setting("max_upload_kbps", &kbps.to_string())
    }

    /// Total outbound P2P blob bytes served by this node during the current session.
    pub fn bytes_uploaded(&self) -> u64 {
        self.bytes_uploaded.load(Ordering::Relaxed)
    }

    /// Unix timestamp (seconds) when this node instance started.
    pub fn started_at(&self) -> u64 {
        self.started_at
    }

    /// Creates an authenticated `irpc 1.0` client for controlling a remote `localpeerd` seedbox
    /// over `LOCALPEER_RPC_ALPN`. Accepts a 64-hex `ChannelId` or `EndpointAddr` JSON ticket.
    pub fn remote_rpc_client(
        &self,
        target: &str,
    ) -> Result<(ChannelId, RemoteSeedboxClient), NodeError> {
        let (peer_ch, raw_addr) = parse_peer_target(target)?;
        let dial_addr = self.sanitize_peer_addr(raw_addr);
        if !dial_addr.addrs.is_empty() {
            self.memory_lookup.add_endpoint_info(dial_addr.clone());
        }
        Ok((
            peer_ch,
            RemoteSeedboxClient::connect(self.endpoint.clone(), dial_addr),
        ))
    }

    /// Strip direct IPv4/IPv6 transport addresses when Privacy Mode (`relay_only`) is active so
    /// dialing never stalls or fails on missing local UDP sockets (preserving any `RelayUrl` or
    /// letting `DhtAddressLookup` resolve the peer's home relay cleanly).
    pub fn sanitize_peer_addr(&self, mut addr: EndpointAddr) -> EndpointAddr {
        if self.config.relay_only {
            addr.addrs.retain(|a| !a.is_ip());
        }
        addr
    }

    /// Resolve a peer's `EndpointAddr` from local discovery cache or bare `EndpointId` (DHT + relay).
    pub fn resolve_peer_addr(&self, peer: ChannelId) -> Result<EndpointAddr, NodeError> {
        if let Some(addr) = self.discovery.known_peer_addr(&peer) {
            return Ok(self.sanitize_peer_addr(addr));
        }
        let ep_id = EndpointId::from_bytes(peer.as_bytes())
            .map_err(|e| NodeError::Transport(format!("invalid peer EndpointId: {e}")))?;
        Ok(EndpointAddr::from(ep_id))
    }

    /// Gracefully shut down background discovery tasks, HTTP gateway, iroh router, and `FsStore`
    /// in place (safe to call through `Arc<LocalPeerNode>` / `Arc<UiState>`).
    ///
    /// Why `&self` + explicit `blobs.shutdown().await`:
    /// `iroh-blobs`'s `FsStore` owns a dedicated runtime and `redb::Database` file lock. Relying
    /// on sync `Drop` (or skipping shutdown if a transient `Arc` clone still exists on an HTTP
    /// connection task) closes `redb` asynchronously in the background, causing immediate restarts
    /// on Windows (`LockFileEx`) and macOS (`flock`) to fail with `Database already open`.
    pub async fn shutdown_in_place(&self) -> Result<(), NodeError> {
        let tasks: Vec<_> = self
            .bg_tasks
            .lock()
            .map(|mut guard| guard.drain(..).collect())
            .unwrap_or_default();
        for task in tasks {
            task.abort();
            let _ = task.await;
        }
        self.gateway.shutdown_and_wait().await;
        self.router
            .shutdown()
            .await
            .map_err(|e| NodeError::Transport(format!("router shutdown: {e}")))?;
        // Belt-and-suspenders: ensure the `FsStore` database actor finishes closing and releases
        // its OS file lock before returning (idempotent if `router.shutdown()` already closed it).
        let _ = self.blobs.shutdown().await;
        Ok(())
    }

    /// Gracefully shut down background discovery tasks, HTTP gateway, iroh router, and `FsStore`.
    pub async fn shutdown(self) -> Result<(), NodeError> {
        self.shutdown_in_place().await
    }
}

/// Shared gossip receive loop used by both the global discovery topic and per-`#topic` meshes.
///
/// Why unified here (`W6-P3-1`):
/// Eliminates duplicate ~75-line event loops across `start()` and `join_topic_mesh()` so
/// payload-size caps and `LiveSegmentSeeder` transport-sender authentication (`W1-P0-8`) stay
/// guaranteed identical everywhere.
pub(super) async fn run_discovery_gossip_loop(
    mut rx: iroh_gossip::GossipReceiver,
    tx: GossipSender,
    disc: Arc<NetworkDiscoveryState>,
    ep: Endpoint,
    st: SqliteReplicaStore,
    local_ch: ChannelId,
    source_label: String,
) {
    while let Some(item) = rx.next().await {
        match item {
            Ok(GossipEvent::NeighborUp(peer_id)) => {
                let peer_ch = ChannelId::from_bytes(*peer_id.as_bytes());
                disc.upsert_peer(peer_ch, &source_label, true, None);
                if disc.is_public_broadcast_enabled() {
                    let _ = broadcast_catalog_from_store(&st, &local_ch, &tx).await;
                }
                let ep_pull = ep.clone();
                let disc_pull = disc.clone();
                let src = source_label.clone();
                tokio::spawn(async move {
                    let _ = pull_peer_metadata_into_discovery(
                        &ep_pull,
                        &disc_pull,
                        peer_ch,
                        EndpointAddr::from(peer_id),
                        &src,
                    )
                    .await;
                });
            }
            Ok(GossipEvent::NeighborDown(peer_id)) => {
                let peer_ch = ChannelId::from_bytes(*peer_id.as_bytes());
                disc.mark_peer_offline(&peer_ch);
            }
            Ok(GossipEvent::Received(msg)) => {
                if msg.content.len() > MAX_DISCOVERY_GOSSIP_BYTES {
                    continue;
                }
                if let Ok(decoded) =
                    ciborium::from_reader::<DiscoveryGossipMessage, _>(msg.content.as_ref())
                {
                    match decoded {
                        DiscoveryGossipMessage::Profile(env) => {
                            disc.ingest_profile(env, &source_label);
                        }
                        DiscoveryGossipMessage::Creation(env) => {
                            disc.ingest_creation(env, &source_label);
                        }
                        DiscoveryGossipMessage::LiveSegment(env) => {
                            disc.ingest_live_segment(env, &source_label);
                        }
                        DiscoveryGossipMessage::LiveSegmentSeeder {
                            creator,
                            stream_slug,
                            segment_blob,
                            seeder,
                            ..
                        } => {
                            // Security (W1-P0-8): authenticate seeder against gossip transport sender.
                            let delivered_by =
                                ChannelId::from_bytes(*msg.delivered_from.as_bytes());
                            if seeder == delivered_by {
                                disc.record_live_segment_seeder(
                                    creator,
                                    &stream_slug,
                                    segment_blob,
                                    seeder,
                                    None,
                                );
                            }
                        }
                    }
                }
            }
            Ok(_) => {}
            Err(e) => {
                debug!("discovery gossip stream ({source_label}) ended: {e}");
                break;
            }
        }
    }
}

pub fn parse_peer_target(raw: &str) -> Result<(ChannelId, EndpointAddr), NodeError> {
    let trimmed = raw.trim();
    if trimmed.starts_with('{') {
        let addr: EndpointAddr = serde_json::from_str(trimmed)
            .map_err(|e| NodeError::Transport(format!("invalid peer ticket JSON: {e}")))?;
        let ch = ChannelId::from_bytes(*addr.id.as_bytes());
        return Ok((ch, addr));
    }

    let channel = ChannelId::from_hex(trimmed)?;
    let ep_id = EndpointId::from_bytes(channel.as_bytes())
        .map_err(|e| NodeError::Transport(format!("invalid ChannelId EndpointId: {e}")))?;
    Ok((channel, EndpointAddr::from(ep_id)))
}

pub(super) async fn broadcast_catalog_from_store(
    store: &SqliteReplicaStore,
    local_channel: &ChannelId,
    tx: &GossipSender,
) -> Result<usize, NodeError> {
    let mut sent = 0usize;
    if let Ok(Some(profile)) = store.get_channel_profile(local_channel).await {
        let raw = canonical_cbor_bytes(&DiscoveryGossipMessage::Profile(profile))?;
        let _ = tx.broadcast(Bytes::from(raw)).await;
        sent += 1;
    }
    if let Ok(creations) = store.list_creations(local_channel).await {
        for env in creations.into_iter().take(50) {
            let raw = canonical_cbor_bytes(&DiscoveryGossipMessage::Creation(env))?;
            let _ = tx.broadcast(Bytes::from(raw)).await;
            sent += 1;
        }
    }
    Ok(sent)
}

/// Paginate `RecordsSince` over an open `LOCALPEER_SYNC_ALPN` connection until the peer's log
/// is exhausted or `max_pages` (x500 records/page) have been fetched (`W1-P1-4`).
pub(super) async fn fetch_all_records_paginated(
    conn: &iroh::endpoint::Connection,
    channel: ChannelId,
    max_pages: usize,
) -> Result<Vec<SyncRecord>, NodeError> {
    const PAGE_SIZE: usize = 500;
    let mut cursor = 0u64;
    let mut all = Vec::new();
    for _ in 0..max_pages.max(1) {
        let (batch, next_seq) = fetch_records_since(conn, channel, cursor, PAGE_SIZE).await?;
        let count = batch.len();
        all.extend(batch);
        if count < PAGE_SIZE || next_seq <= cursor {
            break;
        }
        cursor = next_seq;
    }
    Ok(all)
}

pub(super) async fn pull_peer_metadata_into_discovery(
    endpoint: &Endpoint,
    discovery: &NetworkDiscoveryState,
    peer_ch: ChannelId,
    peer_addr: EndpointAddr,
    source: &str,
) -> Result<(Option<String>, usize), NodeError> {
    let conn = endpoint
        .connect(peer_addr, LOCALPEER_SYNC_ALPN)
        .await
        .map_err(|e| NodeError::Transport(format!("dial discovery peer {peer_ch}: {e}")))?;
    let records = fetch_all_records_paginated(&conn, peer_ch, 4).await?;
    conn.close(0u32.into(), b"discovery-done");

    let mut handle = None;
    let mut creations_seen = 0usize;
    for rec in records {
        match rec {
            SyncRecord::ChannelProfile(env) if env.verify().is_ok() => {
                handle = format_handle(&env.payload.slug, &env.author).ok();
                discovery.ingest_profile(env, source);
            }
            SyncRecord::CreationManifest(env) if env.verify().is_ok() => {
                discovery.ingest_creation(env, source);
                creations_seen += 1;
            }
            _ => {}
        }
    }
    Ok((handle, creations_seen))
}

pub(super) fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}


pub(super) fn derive_slug_from_title(title: &str, blob: &BlobHash) -> String {
    let mut clean: String = title
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c
            } else {
                '-'
            }
        })
        .collect();
    while clean.contains("--") {
        clean = clean.replace("--", "-");
    }
    clean = clean.trim_matches('-').chars().take(24).collect();
    if clean.len() < 3 {
        format!("creation-{}", &blob.to_hex()[..8])
    } else {
        clean
    }
}

pub(super) fn guess_mime(path: &Path, kind: &MediaKind) -> String {
    match path.extension().and_then(|e| e.to_str()).map(|s| s.to_ascii_lowercase()) {
        Some(ext) if ext == "mp4" || ext == "m4v" => "video/mp4".to_string(),
        Some(ext) if ext == "webm" => "video/webm".to_string(),
        Some(ext) if ext == "flac" => "audio/flac".to_string(),
        Some(ext) if ext == "mp3" => "audio/mpeg".to_string(),
        Some(ext) if ext == "opus" => "audio/opus".to_string(),
        Some(ext) if ext == "md" => "text/markdown".to_string(),
        Some(ext) if ext == "zip" => "application/zip".to_string(),
        _ => match kind {
            MediaKind::Video | MediaKind::ShortClip | MediaKind::LiveStream => {
                "video/mp4".to_string()
            }
            MediaKind::Audio => "audio/mpeg".to_string(),
            MediaKind::Article => "text/markdown".to_string(),
            MediaKind::AssetBundle => "application/octet-stream".to_string(),
        },
    }
}

/// Flush pending outbound social records (views, likes, comments, subscriptions) grouped by
/// target creator channel over `LOCALPEER_SYNC_ALPN`. Deletes delivered rows from SQLite.
pub(super) async fn flush_pending_outbox_inner(
    store: &SqliteReplicaStore,
    endpoint: &Endpoint,
    discovery: &NetworkDiscoveryState,
    relay_only: bool,
) -> usize {
    let Ok(rows) = store.list_pending_social_pushes(200) else {
        return 0;
    };
    if rows.is_empty() {
        return 0;
    }
    if relay_only {
        let _ = tokio::time::timeout(Duration::from_secs(3), endpoint.online()).await;
    }

    let mut grouped: std::collections::HashMap<ChannelId, (Vec<i64>, Vec<SyncRecord>)> =
        std::collections::HashMap::new();
    for (id, target, rec) in rows {
        let entry = grouped.entry(target).or_default();
        entry.0.push(id);
        entry.1.push(rec);
    }

    let timeout = if relay_only {
        Duration::from_secs(15)
    } else {
        Duration::from_secs(8)
    };
    let mut delivered_total = 0usize;
    for (target, (ids, batch)) in grouped {
        let mut addr = match discovery.known_peer_addr(&target) {
            Some(a) => a,
            None => match EndpointId::from_bytes(target.as_bytes()) {
                Ok(ep_id) => EndpointAddr::from(ep_id),
                Err(_) => continue,
            },
        };
        if relay_only {
            addr.addrs.retain(|a| !a.is_ip());
        }
        let pushed = tokio::time::timeout(timeout, async {
            let conn = endpoint.connect(addr, LOCALPEER_SYNC_ALPN).await.ok()?;
            let ack = push_records(&conn, batch).await.ok()?;
            conn.close(0u32.into(), b"outbox-flush-done");
            Some(ack)
        })
        .await;
        if let Ok(Some((accepted, rejected))) = pushed
            && (accepted > 0 || rejected > 0)
        {
            // Clear rows once the creator's node processed the batch (accepted or already-known/deduped).
            let _ = store.delete_pending_social_pushes(&ids);
            delivered_total += ids.len();
        }
    }
    delivered_total
}

