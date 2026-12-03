//! Live `LocalPeerNode` runtime uniting `iroh 1.5`, `iroh-blobs 0.105`, `iroh-gossip 0.103`,
//! `SqliteReplicaStore`, subscriber auto-pinning LRU, and the loopback HTTP `206` gateway.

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
use crate::store::{SqliteReplicaStore, StoredDisputeNotice};
use crate::sync::{LocalPeerSyncHandler, SyncRecord, fetch_records_since, push_records};
use crate::{
    LOCALPEER_SYNC_ALPN, LiveTransport, NodeConfig, NodeError, RelaySetting, ReplicaStore,
};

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
    auto_pin_budget_bytes: Arc<AtomicU64>,
    auto_pin_enabled: Arc<AtomicBool>,
    /// All background task handles (including dynamically joined `#topic` gossip rooms and
    /// ephemeral pairing cleanup timers) so `shutdown()` aborts 100% of spawned tasks.
    bg_tasks: Arc<std::sync::Mutex<Vec<tokio::task::JoinHandle<()>>>>,
    /// In-memory cache of the parsed + Ed25519-verified `LocalSafetyPolicy` keyed by file mtime
    /// so hot watch/streaming paths don't re-read and re-verify `safety_policy.json` on every call.
    safety_cache: std::sync::RwLock<Option<(Option<SystemTime>, crate::LocalSafetyPolicy)>>,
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
        let blobs = FsStore::load(&blobs_dir)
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

        let gossip = Gossip::builder().spawn(endpoint.clone());
        let (boost_tx, _) = broadcast::channel::<SignedBoost>(128);
        let sync_handler = LocalPeerSyncHandler::new(
            store.clone(),
            config.unknown_key_pow_bits,
            boost_tx.clone(),
        );
        let (blob_events, mut blob_events_rx) = iroh_blobs::provider::events::EventSender::channel(
            512,
            iroh_blobs::provider::events::EventMask {
                connected: iroh_blobs::provider::events::ConnectMode::Notify,
                get: iroh_blobs::provider::events::RequestMode::NotifyLog,
                ..iroh_blobs::provider::events::EventMask::DEFAULT
            },
        );
        let blobs_protocol = BlobsProtocol::new(&blobs, Some(blob_events));

        let router = Router::builder(endpoint.clone())
            .accept(iroh_blobs::ALPN, blobs_protocol)
            .accept(iroh_gossip::ALPN, gossip.clone())
            .accept(LOCALPEER_SYNC_ALPN, sync_handler)
            .spawn();

        let local_channel = identity.channel_id();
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
        let bytes_fetched = Arc::new(AtomicU64::new(0));
        let blobs_fetched = Arc::new(AtomicU64::new(0));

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
        )
        .await?;

        let mut bg_tasks = Vec::new();

        // Direct P2P Stream & Outbound Seeded Telemetry (`v0.6.1`, `SPEC.md` §2.5):
        // Observes non-blocking `iroh-blobs` provider events strictly on this node to record exact
        // outbound payload bytes served per `(creation_slug, remote_peer, utc_day)` and qualify
        // `+1` Direct P2P Stream once cumulative daily bytes cross `min(2 MiB, 20% of file)`.
        {
            let telemetry_store = store.clone();
            let telemetry_task = tokio::spawn(async move {
                use iroh_blobs::provider::events::{ProviderMessage, RequestUpdate};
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
                        ProviderMessage::GetRequestReceivedNotify(mut msg) => {
                            let conn_id = msg.inner.connection_id;
                            let blob_hash =
                                BlobHash::from_bytes(*msg.inner.request.hash.as_bytes());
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
            let (gossip_tx, mut gossip_rx) = topic.split();
            discovery.set_gossip_sender(gossip_tx.clone()).await;

            let disc = discovery.clone();
            let ep = endpoint.clone();
            let st = store.clone();
            let tx_clone = gossip_tx;
            bg_tasks.push(tokio::spawn(async move {
                while let Some(item) = gossip_rx.next().await {
                    match item {
                        Ok(GossipEvent::NeighborUp(peer_id)) => {
                            let peer_ch = ChannelId::from_bytes(*peer_id.as_bytes());
                            disc.upsert_peer(peer_ch, "gossip", true, None);
                            // Share our signed catalog with the newly connected mesh neighbor.
                            if disc.is_public_broadcast_enabled() {
                                let _ = broadcast_catalog_from_store(&st, &local_channel, &tx_clone)
                                    .await;
                            }
                            // Pull the neighbor's lightweight signed metadata over QUIC without
                            // downloading video blobs until the user clicks Watch.
                            let ep_pull = ep.clone();
                            let disc_pull = disc.clone();
                            tokio::spawn(async move {
                                let _ = pull_peer_metadata_into_discovery(
                                    &ep_pull,
                                    &disc_pull,
                                    peer_ch,
                                    EndpointAddr::from(peer_id),
                                    "gossip",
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
                                ciborium::from_reader::<DiscoveryGossipMessage, _>(
                                    msg.content.as_ref(),
                                )
                            {
                                match decoded {
                                    DiscoveryGossipMessage::Profile(env) => {
                                        disc.ingest_profile(env, "gossip");
                                    }
                                    DiscoveryGossipMessage::Creation(env) => {
                                        disc.ingest_creation(env, "gossip");
                                    }
                                    DiscoveryGossipMessage::LiveSegment(env) => {
                                        disc.ingest_live_segment(env, "gossip");
                                    }
                                    DiscoveryGossipMessage::LiveSegmentSeeder {
                                        creator,
                                        stream_slug,
                                        segment_blob,
                                        seeder,
                                        ..
                                    } => {
                                        // Security (W1-P0-8): only accept a live re-seeder claim
                                        // when the gossip transport sender matches `seeder`,
                                        // preventing untrusted peers from poisoning our peer table
                                        // with spoofed third-party ChannelIds.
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
                            debug!("global discovery gossip stream ended: {e}");
                            break;
                        }
                    }
                }
            }));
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

        // Restore persisted user vault settings (auto-pin budget & toggle) if configured earlier.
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
            auto_pin_budget_bytes: Arc::new(AtomicU64::new(persisted_budget)),
            auto_pin_enabled: Arc::new(AtomicBool::new(persisted_enabled)),
            bg_tasks: Arc::new(std::sync::Mutex::new(bg_tasks)),
            safety_cache: std::sync::RwLock::new(None),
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

    /// List all Ed25519-verified remote creation manifests discovered across the P2P network.
    pub fn discovered_creations(&self) -> Vec<SignedEnvelope<CreationManifest>> {
        self.discovery.list_creations()
    }

    /// List currently tracked local and P2P-discovered live streams.
    pub fn live_streams(&self) -> Vec<LiveStreamSnapshot> {
        self.discovery.list_live_streams()
    }

    /// Return ordered `(segment_seq, BlobHash)` pairs and `ended` flag for a tracked live stream.
    pub fn live_stream_segments(
        &self,
        creator: &ChannelId,
        stream_slug: &str,
    ) -> Option<(Vec<(u64, BlobHash)>, bool)> {
        self.discovery.live_stream_segments(creator, stream_slug)
    }

    /// Number of unique peers currently re-seeding segments for `(creator, stream_slug)`.
    pub fn live_mesh_seeder_count(&self, creator: &ChannelId, stream_slug: &str) -> usize {
        self.discovery
            .live_stream_seeder_count(creator, stream_slug)
    }

    /// Explicitly register a sibling peer seeder (and optional direct `EndpointAddr`) for a live
    /// segment blob so peer-tree fan-out can dial sibling viewers directly.
    pub fn register_live_segment_seeder(
        &self,
        creator: ChannelId,
        stream_slug: &str,
        segment_blob: BlobHash,
        seeder: ChannelId,
        seeder_addr: Option<EndpointAddr>,
    ) {
        self.discovery.record_live_segment_seeder(
            creator,
            stream_slug,
            segment_blob,
            seeder,
            seeder_addr,
        );
    }

    /// Fetch a BLAKE3-verified 2-second live segment via peer-tree viewer re-seeding:
    /// prefers sibling viewers already caching `blob` (distributing live upload bandwidth off the
    /// broadcaster's home connection), falls back cleanly to `creator`, caches locally in `FsStore`,
    /// and advertises `LiveSegmentSeeder` on gossip so downstream viewers can pull from us next.
    pub async fn fetch_live_segment_mesh(
        &self,
        creator: ChannelId,
        stream_slug: &str,
        segment_seq: u64,
        blob: BlobHash,
        max_bytes: usize,
    ) -> Result<Vec<u8>, NodeError> {
        let iroh_hash = iroh_blobs::Hash::from_bytes(*blob.as_bytes());
        let already_have = self
            .blobs
            .blobs()
            .has(iroh_hash)
            .await
            .map_err(|e| NodeError::Storage(format!("check live segment presence: {e}")))?;

        if !already_have {
            // Sibling viewers first (reduces broadcaster fan-out load), then broadcaster fallback.
            let mut candidates = self.discovery.live_segment_seeders(&blob);
            if !candidates.contains(&creator) && creator != self.identity.channel_id() {
                candidates.push(creator);
            }

            let mut fetched = false;
            let mut last_err = None;
            for peer in candidates {
                let peer_addr = match self.resolve_peer_addr(peer) {
                    Ok(a) => a,
                    Err(e) => {
                        last_err = Some(e);
                        continue;
                    }
                };
                let attempt = tokio::time::timeout(Duration::from_secs(5), async {
                    let conn = self
                        .endpoint
                        .connect(peer_addr, iroh_blobs::ALPN)
                        .await
                        .map_err(|e| NodeError::Transport(format!("dial live mesh peer {peer}: {e}")))?;
                    self.blobs
                        .remote()
                        .execute_get(conn, GetRequest::blob(iroh_hash))
                        .complete()
                        .await
                        .map_err(|e| NodeError::Transport(format!("fetch live segment {blob} from {peer}: {e}")))
                })
                .await;

                match attempt {
                    Ok(Ok(_)) => {
                        fetched = true;
                        break;
                    }
                    Ok(Err(e)) => last_err = Some(e),
                    Err(_) => {
                        last_err = Some(NodeError::Transport(format!(
                            "live mesh peer {peer} timed out fetching {blob}"
                        )));
                    }
                }
            }

            if !fetched {
                return Err(last_err.unwrap_or_else(|| {
                    NodeError::NotFound(format!("no live mesh peer available for segment {blob}"))
                }));
            }

            // Pin briefly in FsStore so sibling viewers can immediately pull this verified segment,
            // evicting the oldest `live-mesh-*` tags past 64 segments so disk stays bounded.
            const MAX_LIVE_MESH_TAGS: usize = 64;
            let tag_name = format!("live-mesh-{}", blob.to_hex());
            let _ = self
                .blobs
                .tags()
                .set(tag_name.clone(), HashAndFormat::raw(iroh_hash))
                .await;
            let stale_tag = {
                let mut ring = self
                    .live_mesh_tags
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if !ring.iter().any(|t| t == &tag_name) {
                    ring.push_back(tag_name);
                }
                if ring.len() > MAX_LIVE_MESH_TAGS {
                    ring.pop_front()
                } else {
                    None
                }
            };
            if let Some(old_tag) = stale_tag {
                let _ = self.blobs.tags().delete(old_tag).await;
            }
        }

        let bytes = self
            .blobs
            .blobs()
            .get_bytes(iroh_hash)
            .await
            .map_err(|e| NodeError::Storage(format!("read live segment bytes {blob}: {e}")))?;
        if bytes.len() > max_bytes {
            return Err(NodeError::Storage(format!(
                "live segment {blob} exceeds max_bytes ({} > {max_bytes})",
                bytes.len()
            )));
        }
        // Cryptographic safety invariant: even from an untrusted sibling viewer, never serve
        // bytes whose BLAKE3 digest does not exactly match the creator-signed `segment_blob`.
        if BlobHash::of_bytes(&bytes) != blob {
            return Err(NodeError::Storage(format!(
                "live segment {blob} failed BLAKE3 integrity verification"
            )));
        }

        // Record & advertise ourselves as a live re-seeder for downstream sibling viewers.
        let local_ch = self.identity.channel_id();
        self.discovery.record_live_segment_seeder(
            creator,
            stream_slug,
            blob,
            local_ch,
            Some(self.endpoint_addr()),
        );
        if !stream_slug.is_empty() && self.discovery.is_public_broadcast_enabled() {
            let _ = self
                .gossip_broadcast_message(&DiscoveryGossipMessage::LiveSegmentSeeder {
                    creator,
                    stream_slug: stream_slug.to_string(),
                    segment_seq,
                    segment_blob: blob,
                    seeder: local_ch,
                })
                .await;
        }

        Ok(bytes.to_vec())
    }

    /// Return this node's currently active local broadcast session, if any.
    pub async fn active_live_session(&self) -> Option<ActiveLiveSession> {
        self.active_live.read().await.clone()
    }

    /// Start a new local live stream session, returning OBS RTMP server + fresh secret stream key.
    pub async fn start_live_stream(
        &self,
        title: String,
        description_md: String,
        tags: Vec<String>,
        simulcast_rtmp_url: Option<String>,
    ) -> Result<ActiveLiveSession, NodeError> {
        let now = unix_now();
        let rand_bytes = crate::iroh_secret_key_random();
        let mut key_hex = String::with_capacity(16);
        for b in &rand_bytes[..8] {
            use std::fmt::Write;
            let _ = write!(&mut key_hex, "{b:02x}");
        }
        let slug = derive_slug_from_title(&format!("live-{title}"), &BlobHash::from_bytes(rand_bytes));
        let session = ActiveLiveSession {
            slug,
            title,
            description_md,
            tags,
            rtmp_server_url: "rtmp://127.0.0.1:19350/live".to_string(),
            stream_key: format!("lp_live_{key_hex}"),
            simulcast_rtmp_url,
            started_at: now,
            segment_count: 0,
        };
        *self.active_live.write().await = Some(session.clone());
        Ok(session)
    }

    /// Sign and publish a 2-second CMAF/WebM live segment into `iroh-blobs` and broadcast its
    /// `LiveSegmentAnnouncement` over `iroh-gossip` so connected viewers stream live immediately.
    pub async fn publish_live_segment(
        &self,
        stream_slug: &str,
        segment_seq: u64,
        segment_bytes: Vec<u8>,
        duration_ms: u32,
        is_final: bool,
    ) -> Result<SignedEnvelope<LiveSegmentAnnouncement>, NodeError> {
        let blob_hash = BlobHash::of_bytes(&segment_bytes);
        let ann = LiveSegmentAnnouncement {
            stream_slug: stream_slug.to_string(),
            segment_seq,
            segment_blob: blob_hash,
            duration_ms,
            is_final,
        };
        let env = SignedEnvelope::sign(&self.identity, unix_now(), ann)?;
        self.live.publish_segment(env.clone(), segment_bytes).await?;
        self.discovery.ingest_live_segment(env.clone(), "local");

        if let Some(ref mut sess) = *self.active_live.write().await
            && sess.slug == stream_slug
        {
            sess.segment_count = sess.segment_count.saturating_add(1);
        }

        if self.discovery.is_public_broadcast_enabled() {
            let _ = self
                .gossip_broadcast_message(&DiscoveryGossipMessage::LiveSegment(env.clone()))
                .await;
        }
        Ok(env)
    }

    /// End the active live stream, concatenate all segments into a permanent BLAKE3 VOD replay
    /// blob via `ChunkedBlobLive::end_stream`, and publish it as a signed `CreationManifest`.
    pub async fn end_live_stream(
        &self,
        stream_slug: &str,
    ) -> Result<Option<SignedEnvelope<CreationManifest>>, NodeError> {
        let session = {
            let mut guard = self.active_live.write().await;
            let matched = guard
                .as_ref()
                .is_some_and(|s| s.slug == stream_slug || stream_slug.is_empty());
            if matched { guard.take() } else { None }
        };
        let effective_slug = session
            .as_ref()
            .map(|s| s.slug.clone())
            .unwrap_or_else(|| stream_slug.to_string());

        let vod_blob = match self.live.end_stream(&effective_slug).await {
            Ok(hash) => hash,
            Err(NodeError::NotFound(_)) => return Ok(None),
            Err(e) => return Err(e),
        };

        let iroh_hash = iroh_blobs::Hash::from_bytes(*vod_blob.as_bytes());
        let byte_len = match self.blobs.blobs().status(iroh_hash).await {
            Ok(iroh_blobs::api::blobs::BlobStatus::Complete { size }) => size,
            _ => 0,
        };

        // Notify live viewers that this stream has ended and transitioned to permanent VOD.
        let final_seq = session.as_ref().map(|s| s.segment_count).unwrap_or(0);
        let final_ann = SignedEnvelope::sign(
            &self.identity,
            unix_now(),
            LiveSegmentAnnouncement {
                stream_slug: effective_slug.clone(),
                segment_seq: final_seq.saturating_add(1),
                segment_blob: vod_blob,
                duration_ms: 0,
                is_final: true,
            },
        )?;
        self.discovery
            .ingest_live_segment(final_ann.clone(), "local");
        if self.discovery.is_public_broadcast_enabled() {
            let _ = self
                .gossip_broadcast_message(&DiscoveryGossipMessage::LiveSegment(final_ann))
                .await;
        }

        let now = unix_now();
        let (title, description_md, tags) = match session {
            Some(s) => (
                format!("{} (Live Replay)", s.title),
                s.description_md,
                s.tags,
            ),
            None => (
                format!("Live Replay: {effective_slug}"),
                "Auto-archived live broadcast replay.".to_string(),
                vec!["live-replay".to_string()],
            ),
        };

        let manifest = CreationManifest {
            slug: effective_slug,
            kind: MediaKind::Video,
            title,
            description_md,
            published_at: now,
            updated_at: now,
            duration_ms: None,
            renditions: vec![MediaRendition {
                label: "live-replay".to_string(),
                mime_type: "video/mp4".to_string(),
                blob: vod_blob,
                byte_len,
                width: None,
                height: None,
                bitrate_bps: None,
                sha256_mirror: None,
            }],
            thumbnail_blob: None,
            captions: vec![],
            chapters: vec![],
            tags,
            license: LicenseKind::AllRightsReserved,
            provenance_phash: None,
            remixed_from: vec![],
            member_tier_key_id: None,
            youtube_mirror_video_id: None,
        };

        let env = SignedEnvelope::sign(&self.identity, now, manifest)?;
        self.store.put_creation(env.clone()).await?;
        if self.discovery.is_public_broadcast_enabled() {
            let _ = self
                .gossip_broadcast_message(&DiscoveryGossipMessage::Creation(env.clone()))
                .await;
        }
        Ok(Some(env))
    }

    /// Encrypt a local media file with the creator's `XChaCha20-Poly1305` `tier_id` key, store
    /// the ciphertext blob in `iroh-blobs`, and publish a members-only `CreationManifest`.
    ///
    /// Anyone on the P2P network can co-seed the ciphertext, but ONLY holders of a valid
    /// `SignedEnvelope<MembershipPass>` (or the creator) can decrypt and watch it (0% platform cut).
    #[allow(clippy::too_many_arguments)]
    pub async fn publish_member_only_media(
        &self,
        file_path: &Path,
        thumbnail_path: Option<&Path>,
        caption_vtt_path: Option<&Path>,
        title: String,
        description_md: String,
        kind: MediaKind,
        tags: Vec<String>,
        duration_ms: Option<u64>,
        chapters: Vec<ChapterSegment>,
        tier_id: String,
    ) -> Result<SignedEnvelope<CreationManifest>, NodeError> {
        let clean_tier = normalize_slug(&tier_id)?;
        let now = unix_now();
        let tier_key = self.store.get_or_create_tier_key(
            &self.identity.channel_id(),
            &clean_tier,
            crate::iroh_secret_key_random,
            now,
        )?;

        let abs_media = std::path::absolute(file_path)
            .map_err(|e| NodeError::Storage(format!("resolve member media path: {e}")))?;
        let plaintext = tokio::fs::read(&abs_media)
            .await
            .map_err(|e| NodeError::Storage(format!("read member media file: {e}")))?;
        let rand32 = crate::iroh_secret_key_random();
        let mut nonce = [0u8; 24];
        nonce.copy_from_slice(&rand32[..24]);
        let sealed = crate::encrypt_member_blob(&tier_key, nonce, &plaintext)?;
        let byte_len = sealed.len() as u64;

        let tag_info = self
            .blobs
            .blobs()
            .add_slice(&sealed)
            .with_tag()
            .await
            .map_err(|e| NodeError::Storage(format!("store encrypted member blob: {e}")))?;
        let blob_hash = BlobHash::from_bytes(*tag_info.hash.as_bytes());

        let thumbnail_blob = if let Some(tp) = thumbnail_path {
            let abs_tp = std::path::absolute(tp)
                .map_err(|e| NodeError::Storage(format!("resolve thumbnail path: {e}")))?;
            let t_info = self
                .blobs
                .blobs()
                .add_path(&abs_tp)
                .with_tag()
                .await
                .map_err(|e| NodeError::Storage(format!("import thumbnail: {e:#}")))?;
            Some(BlobHash::from_bytes(*t_info.hash.as_bytes()))
        } else {
            None
        };

        let captions = if let Some(vp) = caption_vtt_path {
            let abs_vp = std::path::absolute(vp)
                .map_err(|e| NodeError::Storage(format!("resolve captions path: {e}")))?;
            let v_info = self
                .blobs
                .blobs()
                .add_path(&abs_vp)
                .with_tag()
                .await
                .map_err(|e| NodeError::Storage(format!("import captions: {e:#}")))?;
            vec![CaptionTrack {
                lang: "en".to_string(),
                label: "English".to_string(),
                vtt_blob: BlobHash::from_bytes(*v_info.hash.as_bytes()),
            }]
        } else {
            vec![]
        };

        let slug = derive_slug_from_title(&title, &blob_hash);
        let mime_type = guess_mime(file_path, &kind);
        let manifest = CreationManifest {
            slug,
            kind,
            title,
            description_md,
            published_at: now,
            updated_at: now,
            duration_ms,
            renditions: vec![MediaRendition {
                label: format!("member-{clean_tier}"),
                mime_type,
                blob: blob_hash,
                byte_len,
                width: None,
                height: None,
                bitrate_bps: None,
                sha256_mirror: None,
            }],
            thumbnail_blob,
            captions,
            chapters,
            tags,
            license: LicenseKind::AllRightsReserved,
            provenance_phash: None,
            remixed_from: vec![],
            member_tier_key_id: Some(clean_tier),
            youtube_mirror_video_id: None,
        };

        let env = SignedEnvelope::sign(&self.identity, now, manifest)?;
        self.store.put_creation(env.clone()).await?;
        if self.discovery.is_public_broadcast_enabled() {
            let _ = self
                .gossip_broadcast_message(&DiscoveryGossipMessage::Creation(env.clone()))
                .await;
        }
        Ok(env)
    }

    /// Issue a signed, X25519-sealed `MembershipPass` token (`LP_PASS1:<hex>`) granting `member`
    /// decryption access to `tier_id` for `valid_days` days (0% platform cut).
    pub fn issue_member_pass_token(
        &self,
        member: ChannelId,
        tier_id: &str,
        valid_days: u64,
    ) -> Result<(SignedEnvelope<MembershipPass>, String), NodeError> {
        let clean_tier = normalize_slug(tier_id)?;
        let now = unix_now();
        let tier_key = self.store.get_or_create_tier_key(
            &self.identity.channel_id(),
            &clean_tier,
            crate::iroh_secret_key_random,
            now,
        )?;
        let valid_until = now.saturating_add(valid_days.clamp(1, 3650) * 86_400);
        let rand32 = crate::iroh_secret_key_random();
        let mut nonce = [0u8; 24];
        nonce.copy_from_slice(&rand32[..24]);

        let env = crate::issue_membership_pass(
            &self.identity,
            member,
            clean_tier,
            valid_until,
            &tier_key,
            nonce,
            now,
        )?;
        self.store.put_membership_pass(env.clone())?;
        let cbor = canonical_cbor_bytes(&env)?;
        let token = format!("LP_PASS1:{}", bytes_to_hex(&cbor));
        Ok((env, token))
    }

    /// Verify, unseal (proving this pass was issued to this node and is unexpired), and store
    /// a portable `LP_PASS1:<hex>` membership pass token from a creator.
    pub fn import_member_pass_token(
        &self,
        token: &str,
    ) -> Result<SignedEnvelope<MembershipPass>, NodeError> {
        let hex_body = token
            .trim()
            .strip_prefix("LP_PASS1:")
            .ok_or_else(|| NodeError::Storage("pass token must start with LP_PASS1:".to_string()))?;
        let raw = hex_to_bytes(hex_body)
            .ok_or_else(|| NodeError::Storage("invalid hex in LP_PASS1 token".to_string()))?;
        let env: SignedEnvelope<MembershipPass> = ciborium::from_reader(raw.as_slice())
            .map_err(|e| NodeError::Storage(format!("decode LP_PASS1 token: {e}")))?;

        // Cryptographically unseal right now so invalid, forged, wrong-recipient, or expired passes fail fast.
        let _ = crate::unseal_membership_pass(&self.identity, &env, unix_now())?;
        self.store.put_membership_pass(env.clone())?;
        Ok(env)
    }

    /// Returns `true` if this node can decrypt members-only content for `(creator, tier_id)`.
    pub fn has_member_access(&self, creator: &ChannelId, tier_id: &str) -> bool {
        if *creator == self.identity.channel_id() {
            return true;
        }
        let Ok(Some(pass)) =
            self.store
                .get_membership_pass(creator, tier_id, &self.identity.channel_id())
        else {
            return false;
        };
        crate::unseal_membership_pass(&self.identity, &pass, unix_now()).is_ok()
    }

    /// Fetch an encrypted member-only blob over P2P (if remote) and decrypt it using either the
    /// creator's own local tier key or this viewer's verified `MembershipPass`.
    pub async fn read_decrypted_member_blob(
        &self,
        creator: ChannelId,
        blob: BlobHash,
        tier_id: &str,
    ) -> Result<Vec<u8>, NodeError> {
        let tier_key = if creator == self.identity.channel_id() {
            self.store
                .get_tier_key(&creator, tier_id)?
                .ok_or_else(|| NodeError::NotFound(format!("tier key '{tier_id}' not found")))?
        } else {
            let pass = self
                .store
                .get_membership_pass(&creator, tier_id, &self.identity.channel_id())?
                .ok_or_else(|| {
                    NodeError::NotFound("membership pass required to unlock this video".to_string())
                })?;
            crate::unseal_membership_pass(&self.identity, &pass, unix_now())?
        };

        self.ensure_blob_available(creator, blob).await?;
        let iroh_hash = iroh_blobs::Hash::from_bytes(*blob.as_bytes());
        let sealed = self
            .blobs
            .blobs()
            .get_bytes(iroh_hash)
            .await
            .map_err(|e| NodeError::Storage(format!("read encrypted member blob: {e}")))?;
        crate::decrypt_member_blob(&tier_key, &sealed)
    }

    /// Issue a creator-countersigned `SignedBoost` SuperChat receipt, persist it in SQLite,
    /// and broadcast it live to `/obs-alerts` SSE and `/obs-overlay` OBS Browser Sources.
    pub async fn issue_superchat_boost(
        &self,
        creation_slug: String,
        sender: ChannelId,
        message: String,
        display_amount: String,
        payment_rail: String,
    ) -> Result<SignedBoost, NodeError> {
        let now = unix_now();
        let rand_nonce = crate::iroh_secret_key_random();
        let mut receipt_input = Vec::new();
        receipt_input.extend_from_slice(&rand_nonce);
        receipt_input.extend_from_slice(creation_slug.as_bytes());
        receipt_input.extend_from_slice(display_amount.as_bytes());
        let receipt_hash = BlobHash::of_bytes(&receipt_input);

        let boost = SignedBoost::issue(
            &self.identity,
            creation_slug,
            sender,
            message,
            display_amount,
            payment_rail,
            receipt_hash,
            now,
        )?;
        if self.store.put_signed_boost_dedup(boost.clone()).await? {
            let _ = self.boost_tx.send(boost.clone());
        }
        Ok(boost)
    }

    /// Underlying `iroh-gossip` handle for topic subscriptions.
    pub fn gossip(&self) -> &Gossip {
        &self.gossip
    }

    /// Sign, store, and (if public discovery is enabled) broadcast this node's `ChannelProfile`.
    /// Preserves existing avatar, banner, and payment links if already configured.
    pub async fn publish_channel_profile(
        &self,
        display_name: String,
        preferred_slug: String,
        bio_md: String,
    ) -> Result<SignedEnvelope<ChannelProfile>, NodeError> {
        let existing = self
            .store
            .get_channel_profile(&self.identity.channel_id())
            .await
            .ok()
            .flatten()
            .map(|e| e.payload);
        let payment_links = existing
            .as_ref()
            .map(|p| p.payment_links.clone())
            .unwrap_or_default();
        self.publish_channel_profile_full(
            display_name,
            preferred_slug,
            bio_md,
            None,
            None,
            payment_links,
        )
        .await
    }

    /// Sign, store, and broadcast a full `ChannelProfile` including optional avatar/banner image
    /// uploads and non-custodial viewer-to-creator payment/tip links.
    pub async fn publish_channel_profile_full(
        &self,
        display_name: String,
        preferred_slug: String,
        bio_md: String,
        avatar_path: Option<&Path>,
        banner_path: Option<&Path>,
        payment_links: Vec<PaymentMethod>,
    ) -> Result<SignedEnvelope<ChannelProfile>, NodeError> {
        let existing = self
            .store
            .get_channel_profile(&self.identity.channel_id())
            .await
            .ok()
            .flatten()
            .map(|e| e.payload);

        let avatar_blob = if let Some(ap) = avatar_path {
            let abs = std::path::absolute(ap)
                .map_err(|e| NodeError::Storage(format!("resolve avatar path: {e}")))?;
            let info = self
                .blobs
                .blobs()
                .add_path(&abs)
                .with_tag()
                .await
                .map_err(|e| NodeError::Storage(format!("import avatar into iroh-blobs: {e:#}")))?;
            Some(BlobHash::from_bytes(*info.hash.as_bytes()))
        } else {
            existing.as_ref().and_then(|p| p.avatar_blob)
        };

        let banner_blob = if let Some(bp) = banner_path {
            let abs = std::path::absolute(bp)
                .map_err(|e| NodeError::Storage(format!("resolve banner path: {e}")))?;
            let info = self
                .blobs
                .blobs()
                .add_path(&abs)
                .with_tag()
                .await
                .map_err(|e| NodeError::Storage(format!("import banner into iroh-blobs: {e:#}")))?;
            Some(BlobHash::from_bytes(*info.hash.as_bytes()))
        } else {
            existing.as_ref().and_then(|p| p.banner_blob)
        };

        let now = unix_now();
        let next_seq = existing
            .as_ref()
            .map(|p| p.seq.saturating_add(1).max(now))
            .unwrap_or(now);
        let slug = normalize_slug(&preferred_slug)?;
        let profile = ChannelProfile {
            display_name,
            slug,
            vanity_domain: existing.as_ref().and_then(|p| p.vanity_domain.clone()),
            bio: bio_md,
            avatar_blob,
            avatar_phash: existing.as_ref().and_then(|p| p.avatar_phash),
            banner_blob,
            topics: existing
                .as_ref()
                .map(|p| p.topics.clone())
                .unwrap_or_default(),
            blossom_mirrors: existing
                .as_ref()
                .map(|p| p.blossom_mirrors.clone())
                .unwrap_or_default(),
            payment_links,
            seq: next_seq,
        };
        let env = SignedEnvelope::sign(&self.identity, now, profile)?;
        self.store.put_channel_profile(env.clone()).await?;
        if self.discovery.is_public_broadcast_enabled() {
            let _ = self
                .gossip_broadcast_message(&DiscoveryGossipMessage::Profile(env.clone()))
                .await;
            if let Some(ref dir) = self.dht_dir {
                let dir_c = dir.clone();
                let ch = self.identity.channel_id();
                let slug_slot = format!("handle:{}", env.payload.slug);
                tokio::spawn(async move {
                    dir_c
                        .announce_slots(vec!["global".to_string(), slug_slot], ch)
                        .await;
                });
            }
        }
        Ok(env)
    }

    /// Dual-rail verified software update staging (`VISION_AND_PRD.md` §4.2):
    /// accepts a `SignedEnvelope<ReleaseManifest>` and either a local file path (GitHub Releases
    /// HTTPS rail) OR a peer-seeded `iroh-blobs` source (P2P swarm rail), enforces BOTH the pinned
    /// `trusted_release_key` Ed25519 signature AND exact BLAKE3 binary hash via
    /// `verify_release_artifact`, stores the verified manifest locally, and stages the verified
    /// update file cleanly under `<data_dir>/updates/v<version>/<target_triple>.bin`.
    pub async fn verify_and_stage_release_update(
        &self,
        manifest_env: SignedEnvelope<localpeer_proto::ReleaseManifest>,
        trusted_release_key: ChannelId,
        target_triple: &str,
        local_artifact_path: Option<&Path>,
        peer_source: Option<ChannelId>,
    ) -> Result<(std::path::PathBuf, BlobHash, u64), NodeError> {
        // First validate signature + trusted author + matching platform artifact entry.
        manifest_env.verify()?;
        if manifest_env.author != trusted_release_key {
            return Err(NodeError::Storage(
                "release manifest was not signed by the pinned trusted release key".to_string(),
            ));
        }
        let target_artifact = manifest_env
            .payload
            .artifacts
            .iter()
            .find(|a| a.target_triple == target_triple)
            .ok_or_else(|| {
                NodeError::NotFound(format!(
                    "no release artifact for target '{target_triple}' in v{}",
                    manifest_env.payload.version
                ))
            })?
            .clone();

        // Cap staged update bytes to 512 MiB to prevent unbounded memory allocation.
        const MAX_UPDATE_BYTES: usize = 512 * 1024 * 1024;
        let bytes = if let Some(path) = local_artifact_path {
            let meta = tokio::fs::metadata(path)
                .await
                .map_err(|e| NodeError::Storage(format!("stat local release artifact: {e}")))?;
            if meta.len() as usize > MAX_UPDATE_BYTES {
                return Err(NodeError::Storage(
                    "release artifact exceeds 512 MiB safety limit".to_string(),
                ));
            }
            tokio::fs::read(path)
                .await
                .map_err(|e| NodeError::Storage(format!("read local release artifact: {e}")))?
        } else {
            let source_peer = peer_source.unwrap_or(trusted_release_key);
            self.read_blob_bytes(source_peer, target_artifact.blob_hash, MAX_UPDATE_BYTES)
                .await?
        };

        // Run the canonical Ed25519 + exact length + exact BLAKE3 cryptographic verification gate.
        let verified = crate::verify_release_artifact(
            &manifest_env,
            &trusted_release_key,
            target_triple,
            &bytes,
        )?;
        let verified_hash = verified.blob_hash;
        let verified_len = verified.byte_len;

        // Persist verified manifest into SQLite so this node can co-seed the update manifest.
        let _ = self.store.put_release_manifest(manifest_env.clone());

        // Stage the verified binary cleanly inside `<data_dir>/updates/v<safe_ver>/`.
        let safe_ver: String = manifest_env
            .payload
            .version
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
            .take(32)
            .collect();
        let safe_target: String = target_triple
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
            .take(48)
            .collect();
        let stage_dir = self
            .data_dir()
            .join("updates")
            .join(format!("v{safe_ver}"));
        tokio::fs::create_dir_all(&stage_dir)
            .await
            .map_err(|e| NodeError::Storage(format!("create updates stage dir: {e}")))?;
        let stage_path = stage_dir.join(format!("{safe_target}.bin"));
        tokio::fs::write(&stage_path, &bytes)
            .await
            .map_err(|e| NodeError::Storage(format!("write staged update: {e}")))?;

        Ok((stage_path, verified_hash, verified_len))
    }

    /// Update or clear this channel's Layer-2 claimed `vanity_domain` (e.g. `"ricafort.github.io"`),
    /// re-sign `ChannelProfile`, and broadcast over `iroh-gossip`.
    pub async fn set_channel_vanity_domain(
        &self,
        vanity_domain: Option<String>,
    ) -> Result<SignedEnvelope<ChannelProfile>, NodeError> {
        let local_ch = self.identity.channel_id();
        let existing = self
            .store
            .get_channel_profile(&local_ch)
            .await
            .ok()
            .flatten()
            .map(|e| e.payload);
        let now = unix_now();
        let mut profile = existing.unwrap_or_else(|| ChannelProfile {
            display_name: "LocalPeer Creator".to_string(),
            slug: "creator".to_string(),
            vanity_domain: None,
            bio: String::new(),
            avatar_blob: None,
            avatar_phash: None,
            banner_blob: None,
            topics: vec![],
            blossom_mirrors: vec![],
            payment_links: vec![],
            seq: 0,
        });
        profile.vanity_domain = vanity_domain;
        profile.seq = profile.seq.saturating_add(1).max(now);

        let env = SignedEnvelope::sign(&self.identity, now, profile)?;
        self.store.put_channel_profile(env.clone()).await?;
        if self.discovery.is_public_broadcast_enabled() {
            let _ = self
                .gossip_broadcast_message(&DiscoveryGossipMessage::Profile(env.clone()))
                .await;
        }
        Ok(env)
    }

    /// Generate a signed Layer-2 `.well-known/localpeer.json` verification payload and DNS TXT record
    /// binding `domain` to this channel's permanent Ed25519 `ChannelId`.
    pub fn generate_domain_verification_proof(
        &self,
        domain: &str,
    ) -> Result<(String, String, String), NodeError> {
        let now = unix_now();
        let proof = VanityDomainProof {
            domain: domain.to_string(),
            seq: now,
        };
        let env = SignedEnvelope::sign(&self.identity, now, proof)?;
        let cbor = canonical_cbor_bytes(&env)?;
        let proof_cbor_hex = bytes_to_hex(&cbor);
        let dns_txt = format_dns_txt_record(&self.identity.channel_id());
        let well_known_json = serde_json::to_string_pretty(&serde_json::json!({
            "version": 1,
            "domain": domain,
            "channel_id": self.identity.channel_id().to_hex(),
            "dns_txt": dns_txt,
            "proof_cbor_hex": proof_cbor_hex,
        }))
        .map_err(|e| NodeError::Storage(format!("serialize well-known proof: {e}")))?;
        Ok((dns_txt, proof_cbor_hex, well_known_json))
    }

    /// Cryptographically verify a hex-encoded CBOR `SignedEnvelope<VanityDomainProof>` against
    /// `expected_channel` and `expected_domain`.
    pub fn verify_domain_proof_cbor_hex(
        proof_cbor_hex: &str,
        expected_channel: &ChannelId,
        expected_domain: &str,
    ) -> bool {
        let Some(bytes) = hex_to_bytes(proof_cbor_hex) else {
            return false;
        };
        let Ok(env) =
            ciborium::from_reader::<SignedEnvelope<VanityDomainProof>, _>(bytes.as_slice())
        else {
            return false;
        };
        env.verify().is_ok()
            && env.author == *expected_channel
            && env.payload.domain.eq_ignore_ascii_case(expected_domain)
    }

    /// Search human-friendly keywords, `@handle`, or `#topic` across the live public BitTorrent
    /// Mainline DHT directory, dial newly discovered online peers (with a bounded 4s timeout),
    /// pull their signed profiles + creation manifests, and join them into the global gossip mesh.
    pub async fn search_internet(
        &self,
        query: &str,
        topic: Option<&str>,
    ) -> Vec<DiscoveredPeerSummary> {
        let Some(ref dir) = self.dht_dir else {
            return Vec::new();
        };
        let local_ch = self.identity.channel_id();
        let candidates = dir.search_channels(query, topic).await;
        let futs = candidates
            .into_iter()
            .filter(|ch| *ch != local_ch)
            .map(|ch| async move {
                let hex = ch.to_hex();
                match tokio::time::timeout(
                    Duration::from_secs(4),
                    self.connect_and_discover_peer(&hex),
                )
                .await
                {
                    Ok(Ok(summary)) => Some(summary),
                    _ => None,
                }
            });
        join_all(futs).await.into_iter().flatten().collect()
    }

    /// Fetch `blob` on demand if missing and return its verified bytes (bounded by `max_bytes`).
    /// Ideal for serving remote 16:9 JPEG/WebP creator thumbnails cleanly inside Discover cards.
    pub async fn read_blob_bytes(
        &self,
        creator: ChannelId,
        blob: BlobHash,
        max_bytes: usize,
    ) -> Result<Vec<u8>, NodeError> {
        self.ensure_blob_available(creator, blob).await?;
        let iroh_hash = iroh_blobs::Hash::from_bytes(*blob.as_bytes());
        let bytes = self
            .blobs
            .blobs()
            .get_bytes(iroh_hash)
            .await
            .map_err(|e| NodeError::Storage(format!("read blob bytes {blob}: {e}")))?;
        if bytes.len() > max_bytes {
            return Err(NodeError::Storage(format!(
                "blob {blob} exceeds max_bytes ({} > {max_bytes})",
                bytes.len()
            )));
        }
        Ok(bytes.to_vec())
    }

    /// Stream a locally complete `iroh-blobs` entry to `dest` on disk without buffering the
    /// entire file in RAM (used by passive R2/Blossom mirror sync for multi-GB 4K VODs).
    pub async fn export_local_blob_to_path(
        &self,
        blob: BlobHash,
        dest: &Path,
    ) -> Result<u64, NodeError> {
        let iroh_hash = iroh_blobs::Hash::from_bytes(*blob.as_bytes());
        let has_blob = self
            .blobs
            .blobs()
            .has(iroh_hash)
            .await
            .map_err(|e| NodeError::Storage(format!("check local blob {blob}: {e}")))?;
        if !has_blob {
            return Err(NodeError::NotFound(format!(
                "blob {blob} is not complete in local vault"
            )));
        }
        let mut reader = self.blobs.blobs().reader(iroh_hash);
        let mut file = tokio::fs::File::create(dest)
            .await
            .map_err(|e| NodeError::Storage(format!("create export temp file: {e}")))?;
        let copied = tokio::io::copy(&mut reader, &mut file)
            .await
            .map_err(|e| NodeError::Storage(format!("stream local blob {blob} to disk: {e}")))?;
        tokio::io::AsyncWriteExt::flush(&mut file)
            .await
            .map_err(|e| NodeError::Storage(format!("flush exported blob {blob}: {e}")))?;
        Ok(copied)
    }

    /// Broadcast this node's signed profile and local creation catalog to the global gossip mesh.
    pub async fn broadcast_local_catalog(&self) -> Result<usize, NodeError> {
        let Some(tx) = self.discovery.gossip_sender().await else {
            return Ok(0);
        };
        broadcast_catalog_from_store(&self.store, &self.identity.channel_id(), &tx).await
    }

    /// Resolve a remote peer by bare 64-hex `ChannelId` (via Mainline DHT / `iroh` relay) OR
    /// full `EndpointAddr` JSON Peer Ticket, join them into the global `iroh-gossip` mesh,
    /// and pull their signed profile + creation metadata without downloading video blobs yet.
    pub async fn connect_and_discover_peer(
        &self,
        target: &str,
    ) -> Result<DiscoveredPeerSummary, NodeError> {
        let (peer_ch, raw_peer_addr) = parse_peer_target(target)?;
        if peer_ch == self.identity.channel_id() {
            return Err(NodeError::Transport(
                "cannot discover self as remote peer".to_string(),
            ));
        }
        // Strip direct IP addresses in Privacy Mode (`relay_only`) before caching or dialing.
        let peer_addr = self.sanitize_peer_addr(raw_peer_addr);

        let source = if target.trim().starts_with('{') {
            "bootstrap"
        } else {
            "dht"
        };
        // Register any known direct/relay addresses into `MemoryLookup` so `iroh-gossip`
        // `join_peers(EndpointId)` can dial immediately even in offline/air-gapped LANs.
        if !peer_addr.addrs.is_empty() {
            self.memory_lookup.add_endpoint_info(peer_addr.clone());
        }
        self.discovery
            .upsert_peer(peer_ch, source, true, Some(peer_addr.clone()));

        if let Some(tx) = self.discovery.gossip_sender().await {
            let _ = tx.join_peers(vec![peer_addr.id]).await;
            if self.discovery.is_public_broadcast_enabled() {
                let _ = broadcast_catalog_from_store(&self.store, &self.identity.channel_id(), &tx)
                    .await;
            }
        }

        let dial_timeout = if self.config.relay_only {
            Duration::from_secs(15)
        } else {
            Duration::from_secs(10)
        };
        let (handle, count) = tokio::time::timeout(
            dial_timeout,
            pull_peer_metadata_into_discovery(
                &self.endpoint,
                &self.discovery,
                peer_ch,
                peer_addr,
                source,
            ),
        )
        .await
        .map_err(|_| NodeError::Transport("timeout discovering remote peer".to_string()))??;

        Ok(DiscoveredPeerSummary {
            channel_id: peer_ch,
            handle,
            creations_discovered: count,
        })
    }

    /// Register a remote blob source with the local HTTP `206` gateway so any subsequent
    /// byte-range requests (`Range: bytes=start-end`) lazily swarm only the needed Bao chunks
    /// across co-seeding peers + creator (with automatic passive Blossom/R2 HTTP fallback if
    /// configured on the creator's signed `ChannelProfile`).
    pub async fn register_remote_stream(
        &self,
        creator: ChannelId,
        blob: BlobHash,
        total_size: u64,
    ) {
        let blossom_mirrors = self
            .store
            .get_channel_profile(&creator)
            .await
            .ok()
            .flatten()
            .map(|env| env.payload.blossom_mirrors)
            .unwrap_or_default();

        self.gateway
            .register_remote_hint(
                blob,
                RemoteBlobHint {
                    creator,
                    seeders: Vec::new(),
                    blossom_mirrors,
                    total_size,
                },
            )
            .await;
    }

    /// Register a remote blob with explicit co-seeding peers and/or passive Blossom/R2 HTTP
    /// fallback mirrors (merging with any previously recorded seeders for `blob`).
    pub async fn register_remote_stream_with_sources(
        &self,
        creator: ChannelId,
        blob: BlobHash,
        total_size: u64,
        seeders: Vec<ChannelId>,
        mut blossom_mirrors: Vec<String>,
    ) {
        if let Ok(Some(env)) = self.store.get_channel_profile(&creator).await {
            for m in env.payload.blossom_mirrors {
                if !blossom_mirrors.contains(&m) {
                    blossom_mirrors.push(m);
                }
            }
        }
        self.gateway
            .register_remote_hint(
                blob,
                RemoteBlobHint {
                    creator,
                    seeders,
                    blossom_mirrors,
                    total_size,
                },
            )
            .await;
    }

    /// Record an additional co-seeding peer (fan or 24/7 seedbox) holding `blob` so
    /// `HttpRangeGateway` can offload the creator's upload pipe and fail over seamlessly
    /// if the creator goes offline.
    pub async fn register_blob_seeder(&self, blob: BlobHash, seeder: ChannelId) {
        self.gateway.add_blob_seeder(blob, seeder).await;
    }

    /// Update the local creator's signed `ChannelProfile` with passive Blossom / Cloudflare R2
    /// HTTP fallback mirror base URLs (e.g., `["https://cdn.example.com/blobs"]`).
    /// Viewers always verify every downloaded byte against the exact BLAKE3 `BlobHash`.
    pub async fn set_blossom_mirrors(
        &self,
        mirrors: Vec<String>,
    ) -> Result<SignedEnvelope<ChannelProfile>, NodeError> {
        let mut sanitized = Vec::new();
        for raw in mirrors {
            let trimmed = raw.trim().trim_end_matches('/').to_string();
            let lower = trimmed.to_ascii_lowercase();
            if lower.starts_with("http://") || lower.starts_with("https://") {
                if !sanitized.contains(&trimmed) {
                    sanitized.push(trimmed);
                }
            } else if !trimmed.is_empty() {
                return Err(NodeError::Storage(format!(
                    "blossom mirror URL must start with http:// or https://: {trimmed}"
                )));
            }
        }

        let existing = self
            .store
            .get_channel_profile(&self.identity.channel_id())
            .await
            .ok()
            .flatten()
            .map(|e| e.payload);
        let now = unix_now();
        let next_seq = existing
            .as_ref()
            .map(|p| p.seq.saturating_add(1).max(now))
            .unwrap_or(now);
        let profile = match existing {
            Some(mut p) => {
                p.blossom_mirrors = sanitized;
                p.seq = next_seq;
                p
            }
            None => ChannelProfile {
                display_name: "creator".to_string(),
                slug: "creator".to_string(),
                vanity_domain: None,
                bio: String::new(),
                avatar_blob: None,
                avatar_phash: None,
                banner_blob: None,
                topics: vec![],
                blossom_mirrors: sanitized,
                payment_links: vec![],
                seq: next_seq,
            },
        };
        let env = SignedEnvelope::sign(&self.identity, now, profile)?;
        self.store.put_channel_profile(env.clone()).await?;
        if self.discovery.is_public_broadcast_enabled() {
            let _ = self
                .gossip_broadcast_message(&DiscoveryGossipMessage::Profile(env.clone()))
                .await;
        }
        Ok(env)
    }

    /// Prepare instant progressive P2P playback for a remote video without waiting for a full
    /// download. Registers the creator, any known co-seeders & passive Blossom mirrors with
    /// `HttpRangeGateway` and prefetches only the initial faststart header window (`<= 256 KiB`)
    /// so `<video>` metadata loads immediately — failing over cleanly if the creator is offline.
    ///
    /// Returns `Ok(true)` if remote chunks were prepared, `Ok(false)` if already complete.
    pub async fn prepare_progressive_stream(
        &self,
        creator: ChannelId,
        blob: BlobHash,
        total_size: u64,
    ) -> Result<bool, NodeError> {
        // Client-side refusal guard: never download or serve a locally refused BLAKE3 hash.
        if self.is_blob_locally_refused(&blob) {
            return Err(NodeError::Storage(format!(
                "blob {} is blocked by your local safety refusal list",
                blob.to_hex()
            )));
        }
        let iroh_hash = iroh_blobs::Hash::from_bytes(*blob.as_bytes());
        let already_complete = self
            .blobs
            .blobs()
            .has(iroh_hash)
            .await
            .map_err(|e| NodeError::Storage(format!("check blob presence: {e}")))?;
        if already_complete {
            return Ok(false);
        }

        if total_size == 0 {
            return self.ensure_blob_available(creator, blob).await;
        }

        self.register_remote_stream(creator, blob, total_size).await;

        // Prefetch only the first 256 KiB faststart header (`moov` atom) via the multi-peer +
        // Blossom fallback pipeline; remaining ranges stream lazily on demand via `HttpRangeGateway`.
        let prefetch_end_inclusive = total_size.min(256 * 1024).saturating_sub(1);
        self.gateway
            .prefetch_range(blob, 0, prefetch_end_inclusive)
            .await?;

        self.blobs_fetched.fetch_add(1, Ordering::Relaxed);
        Ok(true)
    }

    /// Ensure `blob` exists in the local `iroh-blobs` vault; if missing, stream it on demand from
    /// `creator` (via cached direct address or global Mainline DHT + relay) and verify its BLAKE3 hash.
    ///
    /// Returns `Ok(true)` if the blob was fetched from the network, `Ok(false)` if already local.
    pub async fn ensure_blob_available(
        &self,
        creator: ChannelId,
        blob: BlobHash,
    ) -> Result<bool, NodeError> {
        let iroh_hash = iroh_blobs::Hash::from_bytes(*blob.as_bytes());
        let already_have = self
            .blobs
            .blobs()
            .has(iroh_hash)
            .await
            .map_err(|e| NodeError::Storage(format!("check blob presence: {e}")))?;
        if already_have {
            return Ok(false);
        }

        // Route through `resolve_peer_addr` so Privacy Mode (`relay_only`) strips direct IPs.
        let peer_addr = self.resolve_peer_addr(creator)?;
        let connect_timeout = if self.config.relay_only {
            Duration::from_secs(15)
        } else {
            Duration::from_secs(10)
        };
        let blob_conn = tokio::time::timeout(
            connect_timeout,
            self.endpoint.connect(peer_addr, iroh_blobs::ALPN),
        )
        .await
        .map_err(|_| NodeError::Transport("timeout dialing creator for on-demand blob".to_string()))?
        .map_err(|e| NodeError::Transport(format!("dial creator for on-demand blob: {e}")))?;

        self.blobs
            .remote()
            .execute_get(blob_conn.clone(), GetRequest::blob(iroh_hash))
            .complete()
            .await
            .map_err(|e| NodeError::Transport(format!("fetch on-demand blob {blob}: {e}")))?;

        let tag_name = format!("autopin-{}", blob.to_hex());
        self.blobs
            .tags()
            .set(tag_name, HashAndFormat::raw(iroh_hash))
            .await
            .map_err(|e| NodeError::Storage(format!("pin fetched blob tag: {e}")))?;

        let actual_size = match self.blobs.blobs().status(iroh_hash).await {
            Ok(iroh_blobs::api::blobs::BlobStatus::Complete { size }) => size,
            _ => 0,
        };
        self.bytes_fetched.fetch_add(actual_size, Ordering::Relaxed);
        self.blobs_fetched.fetch_add(1, Ordering::Relaxed);
        let evicted = self.store.record_auto_pin_and_compute_evictions(
            &blob,
            &creator,
            actual_size,
            unix_now(),
            self.auto_pin_budget_bytes.load(Ordering::Relaxed),
        )?;
        for ev in evicted {
            let _ = self
                .blobs
                .tags()
                .delete(format!("autopin-{}", ev.to_hex()))
                .await;
        }
        blob_conn.close(0u32.into(), b"ondemand-blob-done");
        Ok(true)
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

    /// Join a sharded `#topic` `iroh-gossip` mesh (e.g., `"#local-ai"` -> `tag_topic_id("local-ai")`).
    ///
    /// Why sharded topic meshes exist:
    /// At 10k-100k+ nodes, broadcasting every catalog update to one global topic saturates
    /// gossip fan-out. Subscribing to focused `#topic` shards lets creators & viewers discover
    /// each other inside interest rooms with bounded bandwidth and Ed25519 signature verification.
    pub async fn join_topic_mesh(
        &self,
        tag: &str,
        bootstrap_peers: Vec<EndpointId>,
    ) -> Result<String, NodeError> {
        let norm = normalize_topic_tag(tag)
            .ok_or_else(|| NodeError::Storage(format!("invalid empty topic tag '{tag}'")))?;

        if let Some(existing_tx) = self.discovery.topic_sender(&norm).await {
            if !bootstrap_peers.is_empty() {
                let _ = existing_tx.join_peers(bootstrap_peers).await;
            }
            return Ok(norm);
        }

        let topic_id = tag_topic_id(&norm);
        let topic = self
            .gossip
            .subscribe(topic_id, bootstrap_peers)
            .await
            .map_err(|e| NodeError::Transport(format!("subscribe topic #{norm}: {e}")))?;
        let (tx, mut rx) = topic.split();
        self.discovery.set_topic_sender(norm.clone(), tx.clone()).await;

        // Persist joined `#topic` shards in SQLite so custom discovery rooms survive restarts.
        let mut persisted_topics: Vec<String> = self
            .store
            .get_setting("subscribed_topics")
            .ok()
            .flatten()
            .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
            .unwrap_or_default();
        if !persisted_topics.iter().any(|t| t == &norm) {
            persisted_topics.push(norm.clone());
            persisted_topics.sort();
            if let Ok(json) = serde_json::to_string(&persisted_topics) {
                let _ = self.store.set_setting("subscribed_topics", &json);
            }
        }

        let disc = self.discovery.clone();
        let ep = self.endpoint.clone();
        let st = self.store.clone();
        let local_ch = self.identity.channel_id();
        let topic_label = format!("topic:#{norm}");
        let handle = tokio::spawn(async move {
            while let Some(item) = rx.next().await {
                match item {
                    Ok(GossipEvent::NeighborUp(peer_id)) => {
                        let peer_ch = ChannelId::from_bytes(*peer_id.as_bytes());
                        disc.upsert_peer(peer_ch, &topic_label, true, None);
                        if disc.is_public_broadcast_enabled() {
                            let _ = broadcast_catalog_from_store(&st, &local_ch, &tx).await;
                        }
                        let ep_pull = ep.clone();
                        let disc_pull = disc.clone();
                        let src_label = topic_label.clone();
                        tokio::spawn(async move {
                            let _ = pull_peer_metadata_into_discovery(
                                &ep_pull,
                                &disc_pull,
                                peer_ch,
                                EndpointAddr::from(peer_id),
                                &src_label,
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
                                    disc.ingest_profile(env, &topic_label);
                                }
                                DiscoveryGossipMessage::Creation(env) => {
                                    disc.ingest_creation(env, &topic_label);
                                }
                                DiscoveryGossipMessage::LiveSegment(env) => {
                                    disc.ingest_live_segment(env, &topic_label);
                                }
                                DiscoveryGossipMessage::LiveSegmentSeeder {
                                    creator,
                                    stream_slug,
                                    segment_blob,
                                    seeder,
                                    ..
                                } => {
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
                        debug!("topic gossip stream ({topic_label}) ended: {e}");
                        break;
                    }
                }
            }
        });
        if let Ok(mut tasks) = self.bg_tasks.lock() {
            tasks.push(handle);
        }

        Ok(norm)
    }

    async fn gossip_broadcast_message(
        &self,
        msg: &DiscoveryGossipMessage,
    ) -> Result<(), NodeError> {
        let encoded = Bytes::from(canonical_cbor_bytes(msg)?);

        // 1. Broadcast into the global directory mesh if active.
        if let Some(tx) = self.discovery.gossip_sender().await {
            let _ = tx.broadcast(encoded.clone()).await;
        }

        // 2. Fan out creations into their matching `#topic` gossip shards (joining lazily)
        //    so viewers subscribed strictly to interest shards receive updates in real time.
        if let DiscoveryGossipMessage::Creation(env) = msg {
            for raw_tag in &env.payload.tags {
                if let Some(norm) = normalize_topic_tag(raw_tag) {
                    if self.discovery.topic_sender(&norm).await.is_none() {
                        let _ = self.join_topic_mesh(&norm, vec![]).await;
                    }
                    if let Some(topic_tx) = self.discovery.topic_sender(&norm).await {
                        let _ = topic_tx.broadcast(encoded.clone()).await;
                    }
                }
            }
        }

        Ok(())
    }

    /// Import a local file into `iroh-blobs`, sign a `CreationManifest`, and persist it locally.
    pub async fn publish_file(
        &self,
        file_path: &Path,
        title: String,
        description_md: String,
        kind: MediaKind,
        slug_override: Option<String>,
    ) -> Result<SignedEnvelope<CreationManifest>, NodeError> {
        self.publish_file_with_tags(file_path, title, description_md, kind, slug_override, vec![])
            .await
    }

    /// Import a local file with normalized discovery topic `tags`, sign `CreationManifest`, and persist.
    pub async fn publish_file_with_tags(
        &self,
        file_path: &Path,
        title: String,
        description_md: String,
        kind: MediaKind,
        slug_override: Option<String>,
        tags: Vec<String>,
    ) -> Result<SignedEnvelope<CreationManifest>, NodeError> {
        self.publish_media_with_thumbnail(
            file_path,
            None,
            title,
            description_md,
            kind,
            slug_override,
            tags,
            None,
        )
        .await
    }

    /// Import a local media file plus optional 16:9 thumbnail image & duration, sign `CreationManifest`,
    /// broadcast over `iroh-gossip`, and announce searchable handle/topic/keyword slots on Mainline DHT.
    #[allow(clippy::too_many_arguments)]
    pub async fn publish_media_with_thumbnail(
        &self,
        file_path: &Path,
        thumbnail_path: Option<&Path>,
        title: String,
        description_md: String,
        kind: MediaKind,
        slug_override: Option<String>,
        tags: Vec<String>,
        duration_ms: Option<u64>,
    ) -> Result<SignedEnvelope<CreationManifest>, NodeError> {
        self.publish_media_full(
            file_path,
            thumbnail_path,
            None,
            title,
            description_md,
            kind,
            slug_override,
            tags,
            duration_ms,
            vec![],
        )
        .await
    }

    /// Full Studio publish pipeline: media file + optional 16:9 thumbnail + optional `.vtt`
    /// captions + interactive timeline chapters, signed and broadcast to gossip & Mainline DHT.
    #[allow(clippy::too_many_arguments)]
    pub async fn publish_media_full(
        &self,
        file_path: &Path,
        thumbnail_path: Option<&Path>,
        caption_vtt_path: Option<&Path>,
        title: String,
        description_md: String,
        kind: MediaKind,
        slug_override: Option<String>,
        tags: Vec<String>,
        duration_ms: Option<u64>,
        chapters: Vec<ChapterSegment>,
    ) -> Result<SignedEnvelope<CreationManifest>, NodeError> {
        // `iroh-blobs::add_path` requires an absolute path; normalize relative paths (e.g. `.localpeer/uploads/...`)
        // using `std::path::absolute` (avoids Windows `\\?\` verbatim prefix quirks from `canonicalize`).
        let abs_media_path = std::path::absolute(file_path)
            .map_err(|e| NodeError::Storage(format!("resolve media path: {e}")))?;
        let meta = tokio::fs::metadata(&abs_media_path)
            .await
            .map_err(|e| NodeError::Storage(format!("stat publish file: {e}")))?;
        let byte_len = meta.len();

        let tag_info = self
            .blobs
            .blobs()
            .add_path(&abs_media_path)
            .with_tag()
            .await
            .map_err(|e| NodeError::Storage(format!("import file into iroh-blobs: {e:#}")))?;
        let blob_hash = BlobHash::from_bytes(*tag_info.hash.as_bytes());

        let thumbnail_blob = if let Some(tp) = thumbnail_path {
            let abs_thumb_path = std::path::absolute(tp)
                .map_err(|e| NodeError::Storage(format!("resolve thumbnail path: {e}")))?;
            let t_info = self
                .blobs
                .blobs()
                .add_path(&abs_thumb_path)
                .with_tag()
                .await
                .map_err(|e| {
                    NodeError::Storage(format!("import thumbnail into iroh-blobs: {e:#}"))
                })?;
            Some(BlobHash::from_bytes(*t_info.hash.as_bytes()))
        } else {
            None
        };

        let captions = if let Some(vp) = caption_vtt_path {
            let abs_vtt = std::path::absolute(vp)
                .map_err(|e| NodeError::Storage(format!("resolve captions path: {e}")))?;
            let v_info = self
                .blobs
                .blobs()
                .add_path(&abs_vtt)
                .with_tag()
                .await
                .map_err(|e| NodeError::Storage(format!("import captions into iroh-blobs: {e:#}")))?;
            vec![CaptionTrack {
                lang: "en".to_string(),
                label: "English".to_string(),
                vtt_blob: BlobHash::from_bytes(*v_info.hash.as_bytes()),
            }]
        } else {
            vec![]
        };

        let now = unix_now();
        let slug = match slug_override {
            Some(s) => normalize_slug(&s)?,
            None => derive_slug_from_title(&title, &blob_hash),
        };
        let mime_type = guess_mime(file_path, &kind);
        let manifest = CreationManifest {
            slug,
            kind,
            title,
            description_md,
            published_at: now,
            updated_at: now,
            duration_ms,
            renditions: vec![MediaRendition {
                label: "original".to_string(),
                mime_type,
                blob: blob_hash,
                byte_len,
                width: None,
                height: None,
                bitrate_bps: None,
                sha256_mirror: None,
            }],
            thumbnail_blob,
            captions,
            chapters,
            tags,
            license: LicenseKind::AllRightsReserved,
            provenance_phash: None,
            remixed_from: vec![],
            member_tier_key_id: None,
            youtube_mirror_video_id: None,
        };

        let env = SignedEnvelope::sign(&self.identity, now, manifest)?;
        self.store.put_creation(env.clone()).await?;
        if self.discovery.is_public_broadcast_enabled() {
            let _ = self
                .gossip_broadcast_message(&DiscoveryGossipMessage::Creation(env.clone()))
                .await;
            if let Some(ref dir) = self.dht_dir {
                let dir_c = dir.clone();
                let ch = self.identity.channel_id();
                let mut slots = vec!["global".to_string()];
                if let Ok(Some(prof)) = self.store.get_channel_profile(&ch).await {
                    slots.push(format!("handle:{}", prof.payload.slug));
                }
                for tag in &env.payload.tags {
                    slots.push(sharded_topic_slot(tag, unix_now()));
                                slots.push(format!("topic:{tag}"));
                }
                for kw in extract_search_keywords(&env.payload.title) {
                    slots.push(format!("word:{kw}"));
                }
                tokio::spawn(async move {
                    dir_c.announce_slots(slots, ch).await;
                });
            }
        }
        Ok(env)
    }

    /// Publish a text/Markdown Community Post or Devlog (`MediaKind::Article`) directly into
    /// `iroh-blobs` without requiring a video file, signed and broadcast to gossip & DHT.
    pub async fn publish_article_post(
        &self,
        title: String,
        body_md: String,
        tags: Vec<String>,
        thumbnail_path: Option<&Path>,
    ) -> Result<SignedEnvelope<CreationManifest>, NodeError> {
        let md_bytes = body_md.as_bytes();
        let byte_len = md_bytes.len() as u64;
        let tag_info = self
            .blobs
            .blobs()
            .add_slice(md_bytes)
            .with_tag()
            .await
            .map_err(|e| NodeError::Storage(format!("store markdown article blob: {e}")))?;
        let blob_hash = BlobHash::from_bytes(*tag_info.hash.as_bytes());

        let thumbnail_blob = if let Some(tp) = thumbnail_path {
            let abs_tp = std::path::absolute(tp)
                .map_err(|e| NodeError::Storage(format!("resolve post thumbnail path: {e}")))?;
            let t_info = self
                .blobs
                .blobs()
                .add_path(&abs_tp)
                .with_tag()
                .await
                .map_err(|e| NodeError::Storage(format!("import post thumbnail: {e:#}")))?;
            Some(BlobHash::from_bytes(*t_info.hash.as_bytes()))
        } else {
            None
        };

        let now = unix_now();
        let slug = derive_slug_from_title(&title, &blob_hash);
        // Keep a concise excerpt in `description_md` for feed previews while full Markdown lives in the blob.
        let excerpt: String = body_md.chars().take(400).collect();
        let manifest = CreationManifest {
            slug,
            kind: MediaKind::Article,
            title,
            description_md: excerpt,
            published_at: now,
            updated_at: now,
            duration_ms: None,
            renditions: vec![MediaRendition {
                label: "markdown".to_string(),
                mime_type: "text/markdown".to_string(),
                blob: blob_hash,
                byte_len,
                width: None,
                height: None,
                bitrate_bps: None,
                sha256_mirror: None,
            }],
            thumbnail_blob,
            captions: vec![],
            chapters: vec![],
            tags,
            license: LicenseKind::AllRightsReserved,
            provenance_phash: None,
            remixed_from: vec![],
            member_tier_key_id: None,
            youtube_mirror_video_id: None,
        };

        let env = SignedEnvelope::sign(&self.identity, now, manifest)?;
        self.store.put_creation(env.clone()).await?;
        if self.discovery.is_public_broadcast_enabled() {
            let _ = self
                .gossip_broadcast_message(&DiscoveryGossipMessage::Creation(env.clone()))
                .await;
            if let Some(ref dir) = self.dht_dir {
                let dir_c = dir.clone();
                let ch = self.identity.channel_id();
                let mut slots = vec!["global".to_string()];
                for tag in &env.payload.tags {
                    slots.push(sharded_topic_slot(tag, unix_now()));
                                slots.push(format!("topic:{tag}"));
                }
                for kw in extract_search_keywords(&env.payload.title) {
                    slots.push(format!("word:{kw}"));
                }
                tokio::spawn(async move {
                    dir_c.announce_slots(slots, ch).await;
                });
            }
        }
        Ok(env)
    }

    /// Attach an additional encoded quality rendition (e.g. `"720p"`, `"1080p-av1"`) to an owned
    /// creation so viewers can switch qualities cleanly inside the Watch Page player.
    pub async fn add_creation_rendition(
        &self,
        slug: &str,
        label: String,
        file_path: &Path,
        width: Option<u32>,
        height: Option<u32>,
    ) -> Result<SignedEnvelope<CreationManifest>, NodeError> {
        let local_ch = self.identity.channel_id();
        let existing = self
            .store
            .get_creation(&local_ch, slug)?
            .ok_or_else(|| NodeError::NotFound(format!("creation '{slug}' not found")))?;

        let abs_path = std::path::absolute(file_path)
            .map_err(|e| NodeError::Storage(format!("resolve rendition path: {e}")))?;
        let meta = tokio::fs::metadata(&abs_path)
            .await
            .map_err(|e| NodeError::Storage(format!("stat rendition file: {e}")))?;
        let tag_info = self
            .blobs
            .blobs()
            .add_path(&abs_path)
            .with_tag()
            .await
            .map_err(|e| NodeError::Storage(format!("import rendition blob: {e:#}")))?;
        let blob_hash = BlobHash::from_bytes(*tag_info.hash.as_bytes());

        let mut manifest = existing.payload;
        let mime_type = guess_mime(&abs_path, &manifest.kind);
        // Replace an existing rendition with the same label, or append a new quality rung.
        manifest.renditions.retain(|r| !r.label.eq_ignore_ascii_case(&label));
        manifest.renditions.push(MediaRendition {
            label,
            mime_type,
            blob: blob_hash,
            byte_len: meta.len(),
            width,
            height,
            bitrate_bps: None,
            sha256_mirror: None,
        });
        manifest.updated_at = unix_now().max(manifest.updated_at.saturating_add(1));

        let env = SignedEnvelope::sign(&self.identity, unix_now(), manifest)?;
        self.store.put_creation(env.clone()).await?;
        if self.discovery.is_public_broadcast_enabled() {
            let _ = self
                .gossip_broadcast_message(&DiscoveryGossipMessage::Creation(env.clone()))
                .await;
        }
        Ok(env)
    }

    /// Sign and store a human-to-human `DisputeNotice` (never triggers automated bans or strikes).
    #[allow(clippy::too_many_arguments)]
    pub fn submit_dispute_notice(
        &self,
        target_creator: ChannelId,
        target_blob: BlobHash,
        target_slug: String,
        claimant_name: String,
        claimant_contact: String,
        claim_summary: String,
        evidence_url: Option<String>,
    ) -> Result<(BlobHash, SignedEnvelope<DisputeNotice>), NodeError> {
        let notice = DisputeNotice {
            target_blob,
            target_slug,
            claimant_name,
            claimant_contact,
            claim_summary,
            evidence_url,
        };
        let env = SignedEnvelope::sign(&self.identity, unix_now(), notice)?;
        let id = self.store.put_dispute_notice(&target_creator, env.clone())?;
        Ok((id, env))
    }

    /// List all verified `DisputeNotice` entries addressed to this channel.
    pub fn list_dispute_notices(&self) -> Result<Vec<StoredDisputeNotice>, NodeError> {
        self.store.list_dispute_notices(&self.identity.channel_id())
    }

    /// Mark a stored `DisputeNotice` in this channel's inbox as resolved or reopened.
    pub fn resolve_dispute_notice(
        &self,
        dispute_id: &BlobHash,
        resolved: bool,
    ) -> Result<bool, NodeError> {
        self.store.mark_dispute_resolved(dispute_id, resolved)
    }

    /// Sign and store a hot-swappable `SponsorSlotManifest` across targeted creations.
    pub async fn publish_sponsor_slot(
        &self,
        manifest: SponsorSlotManifest,
    ) -> Result<SignedEnvelope<SponsorSlotManifest>, NodeError> {
        let env = SignedEnvelope::sign(&self.identity, unix_now(), manifest)?;
        self.store.put_sponsor_slot(env.clone()).await?;
        Ok(env)
    }

    /// Subscribe to `channel`, sync its signed history from `peer_addr`, and auto-pin blobs if enabled.
    pub async fn subscribe_and_sync(
        &self,
        channel: ChannelId,
        peer_addr: EndpointAddr,
        auto_pin: bool,
    ) -> Result<SubscribeSyncSummary, NodeError> {
        self.store.subscribe(channel, auto_pin).await?;

        // Strip direct IP addresses in Privacy Mode (`relay_only`) and cache the peer's address
        // in both `memory_lookup` and `discovery` so immediately following subscription receipts,
        // likes, comments, and view receipts reuse the creator's relay URL instead of timing out
        // on a cold Mainline DHT lookup.
        let dial_addr = self.sanitize_peer_addr(peer_addr);
        if !dial_addr.addrs.is_empty() {
            self.memory_lookup.add_endpoint_info(dial_addr.clone());
        }
        self.discovery
            .upsert_peer(channel, "subscribe", true, Some(dial_addr.clone()));

        if self.config.relay_only {
            let _ = tokio::time::timeout(Duration::from_secs(3), self.endpoint.online()).await;
        }
        let connect_timeout = if self.config.relay_only {
            Duration::from_secs(15)
        } else {
            Duration::from_secs(8)
        };
        let sync_conn = tokio::time::timeout(
            connect_timeout,
            self.endpoint.connect(dial_addr.clone(), LOCALPEER_SYNC_ALPN),
        )
        .await
        .map_err(|_| NodeError::Transport("timeout dialing sync peer".to_string()))?
        .map_err(|e| NodeError::Transport(format!("dial sync peer: {e}")))?;

        let records = fetch_all_records_paginated(&sync_conn, channel, 20).await?;
        let mut records_ingested = 0usize;
        let mut blobs_to_pin: Vec<(BlobHash, u64)> = Vec::new();

        for rec in records {
            if let SyncRecord::CreationManifest(ref env) = rec {
                for r in &env.payload.renditions {
                    blobs_to_pin.push((r.blob, r.byte_len));
                }
            }
            if let SyncRecord::SponsorSlot(ref env) = rec
                && let Some(clip) = env.payload.clip_blob
            {
                blobs_to_pin.push((clip, 0));
            }
            if let Err(e) = self
                .store
                .ingest_sync_record(rec, self.config.unknown_key_pow_bits)
                .await
            {
                warn!("skipping invalid synced record from {channel}: {e}");
                continue;
            }
            records_ingested += 1;
        }
        sync_conn.close(0u32.into(), b"sync-done");

        let mut blobs_pinned = 0usize;
        let mut blobs_evicted = 0usize;

        if auto_pin && self.auto_pin_enabled.load(Ordering::Relaxed) && !blobs_to_pin.is_empty() {
            let blob_conn = self
                .endpoint
                .connect(dial_addr, iroh_blobs::ALPN)
                .await
                .map_err(|e| NodeError::Transport(format!("dial blobs peer: {e}")))?;

            let now = unix_now();
            let safety_policy = self.load_safety_policy();
            for (blob_hash, expected_len) in blobs_to_pin {
                // Client-side refusal guard: never fetch or co-seed a BLAKE3 hash refused locally
                // or via an opt-in Safety Labeler's `RefusedContent` list.
                if safety_policy.is_blob_refused(&blob_hash) {
                    continue;
                }
                let iroh_hash = iroh_blobs::Hash::from_bytes(*blob_hash.as_bytes());
                let already_have = self
                    .blobs
                    .blobs()
                    .has(iroh_hash)
                    .await
                    .map_err(|e| NodeError::Storage(format!("check blob presence: {e}")))?;
                if !already_have {
                    self.blobs
                        .remote()
                        .execute_get(blob_conn.clone(), GetRequest::blob(iroh_hash))
                        .complete()
                        .await
                        .map_err(|e| NodeError::Transport(format!("fetch blob {blob_hash}: {e}")))?;
                }

                // Persist a named pin tag so iroh-blobs GC retains the auto-pinned blob.
                let tag_name = format!("autopin-{}", blob_hash.to_hex());
                self.blobs
                    .tags()
                    .set(tag_name, HashAndFormat::raw(iroh_hash))
                    .await
                    .map_err(|e| NodeError::Storage(format!("pin blob tag: {e}")))?;

                let actual_size = match self.blobs.blobs().status(iroh_hash).await {
                    Ok(iroh_blobs::api::blobs::BlobStatus::Complete { size }) => size,
                    _ => expected_len,
                };
                blobs_pinned += 1;

                let evicted = self.store.record_auto_pin_and_compute_evictions(
                    &blob_hash,
                    &channel,
                    actual_size,
                    now,
                    self.auto_pin_budget_bytes.load(Ordering::Relaxed),
                )?;
                for ev in evicted {
                    let ev_tag = format!("autopin-{}", ev.to_hex());
                    let _ = self.blobs.tags().delete(ev_tag).await;
                    blobs_evicted += 1;
                }
            }
            blob_conn.close(0u32.into(), b"blobs-done");
        }

        debug!(
            %channel,
            records_ingested,
            blobs_pinned,
            blobs_evicted,
            "completed subscribe_and_sync"
        );

        Ok(SubscribeSyncSummary {
            records_ingested,
            blobs_pinned,
            blobs_evicted,
        })
    }

    /// Mine a BLAKE3 micro-PoW stamp, sign a `CommentEntry`, persist locally, and push to `peer_addr`.
    pub async fn post_comment(
        &self,
        creation_author: ChannelId,
        creation_slug: String,
        body_md: String,
        pow_bits: u8,
        peer_addr: Option<EndpointAddr>,
    ) -> Result<SignedEnvelope<CommentEntry>, NodeError> {
        let now = unix_now();
        let comment_id_input = format!(
            "{}:{}:{}:{}",
            self.channel_id().to_hex(),
            creation_slug,
            now,
            body_md
        );
        let mut entry = CommentEntry {
            creation_author,
            creation_slug,
            comment_id: BlobHash::of_bytes(comment_id_input.as_bytes()),
            parent_id: None,
            body_md,
            timestamp_ref_ms: None,
            deleted: false,
            seq: 1,
            pow: None,
        };
        if pow_bits > 0 {
            let binding = entry.pow_binding_bytes(&self.channel_id())?;
            let stamp = tokio::task::spawn_blocking(move || compute_pow(&binding, pow_bits))
                .await
                .map_err(|e| NodeError::Storage(format!("pow task join: {e}")))??;
            entry.pow = Some(stamp);
        }

        let env = SignedEnvelope::sign(&self.identity, now, entry)?;
        self.store.put_comment(env.clone(), 0).await?;

        if let Some(addr) = peer_addr {
            self.push_records_to_peer(addr, vec![SyncRecord::Comment(env.clone())])
                .await?;
        }
        Ok(env)
    }

    /// Mine a BLAKE3 micro-PoW stamp, sign a Like (`+1`) / Dislike (`-1`) reaction, persist, and push.
    pub async fn post_reaction(
        &self,
        creation_author: ChannelId,
        creation_slug: String,
        vote: i8,
        pow_bits: u8,
        peer_addr: Option<EndpointAddr>,
    ) -> Result<SignedEnvelope<ReactionEntry>, NodeError> {
        let now = unix_now();
        let mut entry = ReactionEntry {
            creation_author,
            creation_slug,
            vote,
            seq: now,
            pow: None,
        };
        entry.validate_vote()?;
        if pow_bits > 0 {
            let binding = entry.pow_binding_bytes(&self.channel_id())?;
            let stamp = tokio::task::spawn_blocking(move || compute_pow(&binding, pow_bits))
                .await
                .map_err(|e| NodeError::Storage(format!("pow task join: {e}")))??;
            entry.pow = Some(stamp);
        }

        let env = SignedEnvelope::sign(&self.identity, now, entry)?;
        self.store.put_reaction(env.clone(), 0).await?;

        if let Some(addr) = peer_addr {
            self.push_records_to_peer(addr, vec![SyncRecord::Reaction(env.clone())])
                .await?;
        }
        Ok(env)
    }

    /// Returns `(blobs_fetched, bytes_fetched)` retrieved over P2P during this session.
    pub fn session_transfer_stats(&self) -> (u64, u64) {
        (
            self.blobs_fetched.load(Ordering::Relaxed),
            self.bytes_fetched.load(Ordering::Relaxed),
        )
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

    /// Update an owned creation's title, description, tags, and optional thumbnail, re-sign,
    /// and re-broadcast over `iroh-gossip` and Mainline DHT.
    pub async fn update_creation_metadata(
        &self,
        slug: &str,
        title: String,
        description_md: String,
        tags: Vec<String>,
        thumbnail_path: Option<&Path>,
    ) -> Result<SignedEnvelope<CreationManifest>, NodeError> {
        let local_ch = self.identity.channel_id();
        let existing = self
            .store
            .get_creation(&local_ch, slug)?
            .ok_or_else(|| NodeError::NotFound(format!("creation '{slug}' not found")))?;

        let mut manifest = existing.payload;
        manifest.title = title;
        manifest.description_md = description_md;
        manifest.tags = tags;
        manifest.updated_at = unix_now().max(manifest.updated_at.saturating_add(1));

        if let Some(tp) = thumbnail_path {
            let abs_tp = std::path::absolute(tp)
                .map_err(|e| NodeError::Storage(format!("resolve thumbnail path: {e}")))?;
            let t_info = self
                .blobs
                .blobs()
                .add_path(&abs_tp)
                .with_tag()
                .await
                .map_err(|e| NodeError::Storage(format!("import updated thumbnail: {e:#}")))?;
            manifest.thumbnail_blob = Some(BlobHash::from_bytes(*t_info.hash.as_bytes()));
        }

        let env = SignedEnvelope::sign(&self.identity, unix_now(), manifest)?;
        self.store.put_creation(env.clone()).await?;
        if self.discovery.is_public_broadcast_enabled() {
            let _ = self
                .gossip_broadcast_message(&DiscoveryGossipMessage::Creation(env.clone()))
                .await;
            if let Some(ref dir) = self.dht_dir {
                let dir_c = dir.clone();
                let mut slots = vec!["global".to_string()];
                for tag in &env.payload.tags {
                    slots.push(sharded_topic_slot(tag, unix_now()));
                                slots.push(format!("topic:{tag}"));
                }
                for kw in extract_search_keywords(&env.payload.title) {
                    slots.push(format!("word:{kw}"));
                }
                tokio::spawn(async move {
                    dir_c.announce_slots(slots, local_ch).await;
                });
            }
        }
        Ok(env)
    }

    /// Replace the primary video/audio media file of an existing owned creation in-place while
    /// keeping its permanent `slug`, comments, likes/dislikes, share links, and `SponsorSlotManifest`
    /// targets 100% intact.
    ///
    /// Why this exists (Pre-YouTube Early-Cut QA workflow):
    /// Lets creators publish an early cut to LocalPeer subscribers, fix a render glitch, typo, or
    /// factual error by swapping in a v2 file without losing community engagement or breaking URLs,
    /// and then push the battle-tested final file to YouTube or other platforms.
    pub async fn replace_creation_media(
        &self,
        slug: &str,
        file_path: &Path,
        duration_ms: Option<u64>,
        provenance_phash: Option<PerceptualHash>,
    ) -> Result<SignedEnvelope<CreationManifest>, NodeError> {
        let local_ch = self.identity.channel_id();
        let existing = self
            .store
            .get_creation(&local_ch, slug)?
            .ok_or_else(|| NodeError::NotFound(format!("creation '{slug}' not found")))?;

        let abs_media = std::path::absolute(file_path)
            .map_err(|e| NodeError::Storage(format!("resolve replacement media path: {e}")))?;
        let now = unix_now();
        let mut manifest = existing.payload;

        let (blob_hash, byte_len) = if let Some(ref tier_id) = manifest.member_tier_key_id {
            // Preserve end-to-end XChaCha20-Poly1305 encryption for members-only creations.
            let tier_key = self.store.get_or_create_tier_key(
                &local_ch,
                tier_id,
                crate::iroh_secret_key_random,
                now,
            )?;
            let plaintext = tokio::fs::read(&abs_media)
                .await
                .map_err(|e| NodeError::Storage(format!("read replacement member media: {e}")))?;
            let rand32 = crate::iroh_secret_key_random();
            let mut nonce = [0u8; 24];
            nonce.copy_from_slice(&rand32[..24]);
            let sealed = crate::encrypt_member_blob(&tier_key, nonce, &plaintext)?;
            let len = sealed.len() as u64;
            let tag_info = self
                .blobs
                .blobs()
                .add_slice(&sealed)
                .with_tag()
                .await
                .map_err(|e| NodeError::Storage(format!("store replacement member blob: {e}")))?;
            (BlobHash::from_bytes(*tag_info.hash.as_bytes()), len)
        } else {
            let meta = tokio::fs::metadata(&abs_media)
                .await
                .map_err(|e| NodeError::Storage(format!("stat replacement media: {e}")))?;
            let tag_info = self
                .blobs
                .blobs()
                .add_path(&abs_media)
                .with_tag()
                .await
                .map_err(|e| NodeError::Storage(format!("import replacement media: {e:#}")))?;
            (BlobHash::from_bytes(*tag_info.hash.as_bytes()), meta.len())
        };

        let inferred_mime = guess_mime(&abs_media, &manifest.kind);
        let new_primary = MediaRendition {
            label: manifest
                .renditions
                .first()
                .map(|r| r.label.clone())
                .unwrap_or_else(|| "original".to_string()),
            mime_type: inferred_mime,
            blob: blob_hash,
            byte_len,
            width: None,
            height: None,
            bitrate_bps: None,
            sha256_mirror: None,
        };
        // Replace all renditions with the new canonical master so stale v1 qualities are never served.
        manifest.renditions = vec![new_primary];
        if duration_ms.is_some() {
            manifest.duration_ms = duration_ms;
        }
        if provenance_phash.is_some() {
            manifest.provenance_phash = provenance_phash;
        }
        manifest.updated_at = now.max(manifest.updated_at.saturating_add(1));

        let env = SignedEnvelope::sign(&self.identity, now, manifest)?;
        self.store.put_creation(env.clone()).await?;
        if self.discovery.is_public_broadcast_enabled() {
            let _ = self
                .gossip_broadcast_message(&DiscoveryGossipMessage::Creation(env.clone()))
                .await;
        }
        Ok(env)
    }

    /// Attach a 16-byte perceptual fingerprint (`pHash`) and optional remix/collab credits
    /// (`remixed_from`) to an owned creation, re-sign, and re-broadcast over `iroh-gossip`.
    pub async fn set_creation_provenance_and_remixes(
        &self,
        slug: &str,
        provenance_phash: Option<PerceptualHash>,
        remixed_from: Vec<CreationRef>,
    ) -> Result<SignedEnvelope<CreationManifest>, NodeError> {
        let local_ch = self.identity.channel_id();
        let existing = self
            .store
            .get_creation(&local_ch, slug)?
            .ok_or_else(|| NodeError::NotFound(format!("creation '{slug}' not found")))?;

        let mut manifest = existing.payload;
        if provenance_phash.is_some() {
            manifest.provenance_phash = provenance_phash;
        }
        if !remixed_from.is_empty() {
            manifest.remixed_from = remixed_from;
        }
        manifest.updated_at = unix_now().max(manifest.updated_at.saturating_add(1));

        let env = SignedEnvelope::sign(&self.identity, unix_now(), manifest)?;
        self.store.put_creation(env.clone()).await?;
        if self.discovery.is_public_broadcast_enabled() {
            let _ = self
                .gossip_broadcast_message(&DiscoveryGossipMessage::Creation(env.clone()))
                .await;
        }
        Ok(env)
    }

    /// Push this channel's full signed catalog (profile, creations, sponsors) directly to a
    /// creator-owned 24/7 `localpeerd` seedbox over `LOCALPEER_SYNC_ALPN` (`iroh 1.5`),
    /// paginating beyond 500 records and pushing in bounded batches of 256.
    pub async fn sync_to_remote_seedbox(
        &self,
        seedbox_target: &str,
    ) -> Result<(ChannelId, usize, usize), NodeError> {
        let (seedbox_ch, raw_addr) = parse_peer_target(seedbox_target)?;
        let seedbox_addr = self.sanitize_peer_addr(raw_addr);
        if !seedbox_addr.addrs.is_empty() {
            self.memory_lookup.add_endpoint_info(seedbox_addr.clone());
        }

        let local_ch = self.identity.channel_id();
        let mut cursor = 0u64;
        let mut all_records = Vec::new();
        for _ in 0..20 {
            let (batch, next_seq) = self.store.list_sync_records_since(&local_ch, cursor, 500)?;
            let count = batch.len();
            all_records.extend(batch);
            if count < 500 || next_seq <= cursor {
                break;
            }
            cursor = next_seq;
        }
        if all_records.is_empty() {
            return Ok((seedbox_ch, 0, 0));
        }
        let mut total_accepted = 0usize;
        let mut total_rejected = 0usize;
        for chunk in all_records.chunks(256) {
            let (acc, rej) = self
                .push_records_to_peer(seedbox_addr.clone(), chunk.to_vec())
                .await?;
            total_accepted += acc;
            total_rejected += rej;
        }
        Ok((seedbox_ch, total_accepted, total_rejected))
    }

    /// Load this node's persisted local safety policy (Safe Mode, Family PIN Mode,
    /// muted channels, refused BLAKE3/`pHash` lists, and opt-in signed Safety Labelers),
    /// using an mtime-validated in-memory cache so hot watch/streaming paths avoid repeated
    /// disk reads and Ed25519 signature checks on every chunk.
    pub fn load_safety_policy(&self) -> crate::LocalSafetyPolicy {
        let path = self.config.data_dir.join(crate::SAFETY_POLICY_FILENAME);
        let current_mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        if let Ok(guard) = self.safety_cache.read()
            && let Some((cached_mtime, ref policy)) = *guard
            && cached_mtime == current_mtime
        {
            return policy.clone();
        }
        let fresh = crate::LocalSafetyPolicy::load_from_dir(&self.config.data_dir);
        if let Ok(mut guard) = self.safety_cache.write() {
            *guard = Some((current_mtime, fresh.clone()));
        }
        fresh
    }

    /// Persist updated local safety preferences into `<data_dir>/safety_policy.json` and refresh
    /// the in-memory policy cache immediately.
    pub fn save_safety_policy(
        &self,
        policy: &crate::LocalSafetyPolicy,
    ) -> Result<(), NodeError> {
        policy.save_to_dir(&self.config.data_dir)?;
        let path = self.config.data_dir.join(crate::SAFETY_POLICY_FILENAME);
        let new_mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        if let Ok(mut guard) = self.safety_cache.write() {
            *guard = Some((new_mtime, policy.clone()));
        }
        Ok(())
    }

    /// Returns `true` if `blob` is blocked by the user's local BLAKE3 refusal list or an
    /// opt-in subscribed Safety Labeler's `RefusedContent` entry.
    pub fn is_blob_locally_refused(&self, blob: &BlobHash) -> bool {
        self.load_safety_policy().is_blob_refused(blob)
    }

    /// Signs a community-curated `SafetyLabelList` using this node's Ed25519 identity so
    /// viewers who choose to trust this key can subscribe to the pack cleanly offline/P2P.
    pub fn sign_safety_label_list(
        &self,
        list: localpeer_proto::SafetyLabelList,
    ) -> Result<SignedEnvelope<localpeer_proto::SafetyLabelList>, NodeError> {
        Ok(SignedEnvelope::sign(&self.identity, unix_now(), list)?)
    }

    // === v0.5.2 Zero-Server Encrypted Multi-Device Sync ===

    /// Captures subscriptions, playlists, watch-later, watch history, verified supporter passes,
    /// safety policy, and revocable device grants into a portable snapshot (NEVER exports the
    /// user's root `identity.key` private seed).
    pub async fn build_sync_bundle_payload(&self) -> Result<crate::SyncBundlePayload, NodeError> {
        let now = unix_now();
        let subs: Vec<String> = self
            .store
            .list_subscriptions()
            .await?
            .into_iter()
            .map(|c| c.to_hex())
            .collect();
        let playlists: Vec<crate::SyncPlaylistEntry> = self
            .store
            .list_playlists()?
            .into_iter()
            .map(|p| crate::SyncPlaylistEntry {
                playlist_id: p.playlist_id,
                owner_hex: p.owner_id.to_hex(),
                title: p.title,
                description: p.description,
                created_at: p.created_at,
                updated_at: p.updated_at,
                items: p
                    .items
                    .into_iter()
                    .map(|(ch, slug)| (ch.to_hex(), slug))
                    .collect(),
            })
            .collect();
        let watch_later: Vec<(String, String, u64)> = self
            .store
            .list_watch_later()?
            .into_iter()
            .map(|(ch, slug, ts)| (ch.to_hex(), slug, ts))
            .collect();
        let watch_history: Vec<(String, String, u64, u64)> = self
            .store
            .list_watch_history(500)?
            .into_iter()
            .map(|(ch, slug, pos, ts)| (ch.to_hex(), slug, pos, ts))
            .collect();
        let membership_passes = self.store.list_membership_passes()?;
        let safety_policy = Some(self.load_safety_policy());
        let device_grants = self.list_device_subkeys();

        Ok(crate::SyncBundlePayload {
            version: 1,
            source_channel: self.identity.channel_id().to_hex(),
            exported_at: now,
            subscriptions: subs,
            playlists,
            watch_later,
            watch_history,
            membership_passes,
            safety_policy,
            device_grants,
        })
    }

    /// Exports an `XChaCha20-Poly1305` encrypted `.lpsync` bundle protected by `passphrase`.
    pub async fn export_encrypted_sync_bundle(
        &self,
        passphrase: &str,
    ) -> Result<crate::EncryptedSyncBundle, NodeError> {
        let payload = self.build_sync_bundle_payload().await?;
        crate::seal_sync_bundle(&payload, passphrase)
    }

    /// Idempotently merges a decrypted `SyncBundlePayload` into this node's local SQLite store,
    /// safety policy, and revocable device registry (never overwrites this device's identity).
    pub async fn apply_sync_bundle_payload(
        &self,
        payload: crate::SyncBundlePayload,
    ) -> Result<crate::SyncBundleImportReport, NodeError> {
        let mut report = crate::SyncBundleImportReport {
            source_channel: payload.source_channel,
            ..Default::default()
        };

        // 1. Merge subscriptions.
        let existing_subs: std::collections::HashSet<ChannelId> = self
            .store
            .list_subscriptions()
            .await?
            .into_iter()
            .collect();
        for ch_hex in payload.subscriptions {
            if let Ok(ch) = ChannelId::from_hex(&ch_hex)
                && !existing_subs.contains(&ch)
                && self.store.subscribe(ch, true).await.is_ok()
            {
                report.subscriptions_merged += 1;
            }
        }

        // 2. Merge playlists and ordered items.
        let existing_pl: std::collections::HashSet<String> = self
            .store
            .list_playlists()?
            .into_iter()
            .map(|p| p.playlist_id)
            .collect();
        for pl in payload.playlists {
            let Ok(owner) = ChannelId::from_hex(&pl.owner_hex) else {
                continue;
            };
            if !existing_pl.contains(&pl.playlist_id) {
                let _ = self.store.create_playlist(
                    &pl.playlist_id,
                    &owner,
                    &pl.title,
                    &pl.description,
                    pl.created_at,
                );
                report.playlists_merged += 1;
            }
            for (item_ch_hex, item_slug) in pl.items {
                if let Ok(item_ch) = ChannelId::from_hex(&item_ch_hex) {
                    let _ = self
                        .store
                        .add_playlist_item(&pl.playlist_id, &item_ch, &item_slug, pl.updated_at);
                }
            }
        }

        // 3. Merge Watch Later entries without toggling off already-saved items.
        let existing_wl: std::collections::HashSet<(ChannelId, String)> = self
            .store
            .list_watch_later()?
            .into_iter()
            .map(|(ch, slug, _)| (ch, slug))
            .collect();
        for (ch_hex, slug, added_at) in payload.watch_later {
            if let Ok(ch) = ChannelId::from_hex(&ch_hex)
                && !existing_wl.contains(&(ch, slug.clone()))
                && self.store.toggle_watch_later(&ch, &slug, added_at).is_ok()
            {
                report.watch_later_merged += 1;
            }
        }

        // 4. Merge Watch History resume positions.
        for (ch_hex, slug, pos, watched_at) in payload.watch_history {
            if let Ok(ch) = ChannelId::from_hex(&ch_hex)
                && self
                    .store
                    .record_watch_history(&ch, &slug, pos, watched_at)
                    .is_ok()
            {
                report.watch_history_merged += 1;
            }
        }

        // 5. Merge cryptographically verified MembershipPasses.
        for pass in payload.membership_passes {
            if pass.verify().is_ok() && self.store.put_membership_pass(pass).is_ok() {
                report.membership_passes_merged += 1;
            }
        }

        // 6. Merge safety policy (muted channels, refused hashes, and verified labelers).
        if let Some(incoming_safety) = payload.safety_policy {
            let mut local = self.load_safety_policy();
            for m in incoming_safety.muted_channels {
                if !local.muted_channels.contains(&m) {
                    local.muted_channels.push(m);
                }
            }
            for b in incoming_safety.refused_blobs {
                if !local.refused_blobs.contains(&b) {
                    local.refused_blobs.push(b);
                }
            }
            for p in incoming_safety.refused_phashes {
                if !local.refused_phashes.contains(&p) {
                    local.refused_phashes.push(p);
                }
            }
            for lab in incoming_safety.subscribed_labelers {
                let _ = local.import_signed_labeler(lab);
            }
            self.save_safety_policy(&local)?;
            report.safety_policy_merged = true;
        }

        // 7. Merge verified revocable DeviceSubKeyGrant entries (highest seq wins).
        if !payload.device_grants.is_empty() {
            let mut local_grants = self.list_device_subkeys();
            for grant in payload.device_grants {
                if crate::upsert_device_grant(&mut local_grants, grant).unwrap_or(false) {
                    report.device_grants_merged += 1;
                }
            }
            crate::save_device_grants(&self.config.data_dir, &local_grants)?;
        }

        Ok(report)
    }

    /// Decrypts and imports an `.lpsync` bundle using `passphrase`.
    pub async fn import_encrypted_sync_bundle(
        &self,
        bundle: &crate::EncryptedSyncBundle,
        passphrase: &str,
    ) -> Result<crate::SyncBundleImportReport, NodeError> {
        let payload = crate::open_sync_bundle(bundle, passphrase)?;
        self.apply_sync_bundle_payload(payload).await
    }

    /// Creates a 60-second ephemeral P2P device pairing offer: seals the current library into
    /// an `XChaCha20-Poly1305` blob pinned in `iroh-blobs` and returns the compact `LPPAIR1-...`
    /// code + deterministic 4-digit visual SAS code.
    pub async fn create_ephemeral_pairing_offer(
        &self,
        device_name: String,
        role: localpeer_proto::DeviceSubKeyRole,
    ) -> Result<crate::EphemeralPairingOffer, NodeError> {
        let now = unix_now();
        let expires_at = now.saturating_add(crate::EPHEMERAL_PAIRING_TTL_SECS);
        let secret_bytes = crate::iroh_secret_key_random();
        let mut pairing_secret_hex = String::with_capacity(64);
        for b in secret_bytes {
            use std::fmt::Write;
            let _ = write!(&mut pairing_secret_hex, "{b:02x}");
        }

        let bundle = self.export_encrypted_sync_bundle(&pairing_secret_hex).await?;
        let bundle_json = serde_json::to_vec(&bundle)
            .map_err(|e| NodeError::Storage(format!("serialize pairing bundle: {e}")))?;

        let add_out = self
            .blobs
            .blobs()
            .add_slice(&bundle_json)
            .with_tag()
            .await
            .map_err(|e| NodeError::Storage(format!("stage ephemeral pairing blob: {e}")))?;
        let bundle_blob = BlobHash::from_bytes(*add_out.hash.as_bytes());
        // Schedule automatic unpinning right after the 60-second pairing TTL expires so
        // encrypted pairing snapshots do not stay pinned in `FsStore` indefinitely (`W1-P1-10`).
        {
            let blobs_cleanup = self.blobs.clone();
            let temp_tag = add_out.name;
            let cleanup_handle = tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(crate::EPHEMERAL_PAIRING_TTL_SECS + 5))
                    .await;
                let _ = blobs_cleanup.tags().delete(temp_tag).await;
            });
            if let Ok(mut tasks) = self.bg_tasks.lock() {
                tasks.push(cleanup_handle);
            }
        }
        let host_peer_ticket = serde_json::to_string(&self.endpoint_addr())
            .map_err(|e| NodeError::Storage(format!("serialize host peer ticket: {e}")))?;

        let pairing_payload = crate::EphemeralPairingPayload {
            host_channel: self.identity.channel_id().to_hex(),
            host_peer_ticket,
            bundle_blob: bundle_blob.to_hex(),
            pairing_secret_hex,
            device_name: if device_name.trim().is_empty() {
                "Paired Device".to_string()
            } else {
                device_name.trim().to_string()
            },
            role,
            expires_at,
        };
        let sas_code = crate::pairing_payload_sas(&pairing_payload)?;
        let pairing_code = crate::encode_pairing_code(&pairing_payload)?;

        Ok(crate::EphemeralPairingOffer {
            pairing_code,
            sas_code,
            expires_at,
            bundle_blob: bundle_blob.to_hex(),
        })
    }

    /// Redeems a 60-second `LPPAIR1-...` ephemeral pairing code directly over `iroh 1.5` QUIC:
    /// validates the strict 60-second expiry, checks the optional 4-digit visual SAS code, fetches
    /// the encrypted `.lpsync` blob from the host peer, decrypts, and merges all library state.
    pub async fn redeem_ephemeral_pairing_code(
        &self,
        code: &str,
        expected_sas: Option<&str>,
    ) -> Result<crate::PairingRedeemReport, NodeError> {
        let payload = crate::decode_pairing_code(code)?;
        let now = unix_now();
        if now > payload.expires_at {
            return Err(NodeError::Storage(
                "Ephemeral pairing code has expired (60-second window elapsed); generate a fresh code".into(),
            ));
        }

        let sas_code = crate::pairing_payload_sas(&payload)?;
        if let Some(expected) = expected_sas.map(str::trim).filter(|s| !s.is_empty())
            && expected != sas_code
        {
            return Err(NodeError::Storage(format!(
                "4-digit visual verification code mismatch (expected {expected}, computed {sas_code})"
            )));
        }

        let blob_hash = BlobHash::from_hex(&payload.bundle_blob)?;
        let iroh_hash = iroh_blobs::Hash::from_bytes(*blob_hash.as_bytes());

        // Fetch encrypted `.lpsync` blob directly from the host over `iroh-blobs` if not local.
        let already_have = self
            .blobs
            .blobs()
            .has(iroh_hash)
            .await
            .map_err(|e| NodeError::Storage(format!("check pairing blob: {e}")))?;
        if !already_have {
            let (host_ch, raw_host_addr) = parse_peer_target(&payload.host_peer_ticket)?;
            // Security: verify the peer ticket's EndpointId matches the claimed `host_channel`
            // so a forged pairing ticket cannot redirect this device to dial an arbitrary host.
            if !host_ch.to_hex().eq_ignore_ascii_case(&payload.host_channel) {
                return Err(NodeError::Storage(
                    "pairing host_peer_ticket EndpointId does not match host_channel".into(),
                ));
            }
            let host_addr = self.sanitize_peer_addr(raw_host_addr);
            if !host_addr.addrs.is_empty() {
                self.memory_lookup.add_endpoint_info(host_addr.clone());
            }
            let dial_timeout = if self.config.relay_only {
                Duration::from_secs(15)
            } else {
                Duration::from_secs(10)
            };
            let blob_conn = tokio::time::timeout(
                dial_timeout,
                self.endpoint.connect(host_addr, iroh_blobs::ALPN),
            )
            .await
            .map_err(|_| NodeError::Transport("timeout dialing pairing host".into()))?
            .map_err(|e| NodeError::Transport(format!("dial pairing host: {e}")))?;
            tokio::time::timeout(
                Duration::from_secs(30),
                self.blobs
                    .remote()
                    .execute_get(blob_conn, GetRequest::blob(iroh_hash))
                    .complete(),
            )
            .await
            .map_err(|_| NodeError::Transport("timeout fetching pairing bundle blob".into()))?
            .map_err(|e| NodeError::Transport(format!("fetch pairing bundle blob: {e}")))?;
        }

        let bundle_bytes = self
            .blobs
            .blobs()
            .get_bytes(iroh_hash)
            .await
            .map_err(|e| NodeError::Storage(format!("read pairing bundle bytes: {e}")))?;
        let encrypted: crate::EncryptedSyncBundle = serde_json::from_slice(&bundle_bytes)
            .map_err(|e| NodeError::Storage(format!("decode pairing bundle json: {e}")))?;

        let import_report = self
            .import_encrypted_sync_bundle(&encrypted, &payload.pairing_secret_hex)
            .await?;

        Ok(crate::PairingRedeemReport {
            host_channel: payload.host_channel,
            sas_code,
            import_report,
        })
    }

    /// Lists all verified revocable `DeviceSubKeyGrant` entries stored on this node.
    pub fn list_device_subkeys(&self) -> Vec<SignedEnvelope<localpeer_proto::DeviceSubKeyGrant>> {
        crate::load_device_grants(&self.config.data_dir)
    }

    /// Signs and persists a revocable `DeviceSubKeyGrant` delegating `role` to `device_key`
    /// without ever copying this node's root Ed25519 private seed.
    pub fn authorize_device_subkey(
        &self,
        device_key: ChannelId,
        device_name: String,
        role: localpeer_proto::DeviceSubKeyRole,
        valid_days: u64,
    ) -> Result<SignedEnvelope<localpeer_proto::DeviceSubKeyGrant>, NodeError> {
        let now = unix_now();
        let mut grants = self.list_device_subkeys();
        let next_seq = grants
            .iter()
            .find(|g| g.payload.device_key == device_key && g.payload.root_channel == self.identity.channel_id())
            .map(|g| g.payload.seq.saturating_add(1))
            .unwrap_or(1);

        let grant = localpeer_proto::DeviceSubKeyGrant {
            root_channel: self.identity.channel_id(),
            device_key,
            device_name: if device_name.trim().is_empty() {
                "Secondary Device".to_string()
            } else {
                device_name.trim().to_string()
            },
            role,
            issued_at: now,
            expires_at: now.saturating_add(valid_days.max(1) * 86_400),
            revoked: false,
            seq: next_seq,
        };
        let env = SignedEnvelope::sign(&self.identity, now, grant)?;
        crate::upsert_device_grant(&mut grants, env.clone())?;
        crate::save_device_grants(&self.config.data_dir, &grants)?;
        Ok(env)
    }

    /// Permanently revokes a secondary device sub-key by signing a higher-`seq` grant with `revoked: true`.
    pub fn revoke_device_subkey(
        &self,
        device_key: ChannelId,
    ) -> Result<SignedEnvelope<localpeer_proto::DeviceSubKeyGrant>, NodeError> {
        let now = unix_now();
        let mut grants = self.list_device_subkeys();
        let existing = grants
            .iter()
            .find(|g| g.payload.device_key == device_key && g.payload.root_channel == self.identity.channel_id())
            .cloned();
        let (device_name, role, next_seq) = match existing {
            Some(g) => (
                g.payload.device_name,
                g.payload.role,
                g.payload.seq.saturating_add(1),
            ),
            None => (
                "Revoked Device".to_string(),
                localpeer_proto::DeviceSubKeyRole::ViewerSync,
                1,
            ),
        };
        let grant = localpeer_proto::DeviceSubKeyGrant {
            root_channel: self.identity.channel_id(),
            device_key,
            device_name,
            role,
            issued_at: now,
            expires_at: now,
            revoked: true,
            seq: next_seq,
        };
        let env = SignedEnvelope::sign(&self.identity, now, grant)?;
        crate::upsert_device_grant(&mut grants, env.clone())?;
        crate::save_device_grants(&self.config.data_dir, &grants)?;
        Ok(env)
    }

    // === v0.6.0 Web-of-Trust Curated Links & Swarm-Seeded Offline Knowledge Packs ===

    /// Signs and stores a human-curated link endorsement (`CuratedLinkEntry`) locally.
    pub fn endorse_curated_link(
        &self,
        raw_url: &str,
        title: String,
        snippet: String,
        tags: Vec<String>,
    ) -> Result<SignedEnvelope<localpeer_proto::CuratedLinkEntry>, NodeError> {
        let canonical = localpeer_proto::canonicalize_curated_url(raw_url)?;
        let title_clean: String = title
            .trim()
            .chars()
            .take(localpeer_proto::MAX_CURATED_TITLE_CHARS)
            .collect();
        if title_clean.is_empty() {
            return Err(NodeError::Storage(
                "curated link title cannot be empty".into(),
            ));
        }
        let snippet_clean: String = snippet
            .trim()
            .chars()
            .take(localpeer_proto::MAX_CURATED_SNIPPET_CHARS)
            .collect();
        let link_id = localpeer_proto::curated_link_id(&canonical);
        let now = unix_now();
        let mut links = self.list_curated_links();
        let next_seq = links
            .iter()
            .find(|e| e.author == self.identity.channel_id() && e.payload.link_id == link_id)
            .map(|e| e.payload.seq.saturating_add(1))
            .unwrap_or(1);

        let entry = localpeer_proto::CuratedLinkEntry {
            link_id,
            url: canonical,
            title: title_clean,
            snippet: snippet_clean,
            tags: tags
                .into_iter()
                .map(|t| t.trim().trim_start_matches('#').to_ascii_lowercase())
                .filter(|t| !t.is_empty())
                .collect(),
            endorsed: true,
            seq: next_seq,
        };
        let env = SignedEnvelope::sign(&self.identity, now, entry)?;
        crate::upsert_curated_link(&mut links, env.clone())?;
        crate::save_curated_links(&self.config.data_dir, &links)?;
        Ok(env)
    }

    /// Soft-retracts an existing curated link endorsement signed by this channel (`endorsed = false`).
    pub fn retract_curated_link(
        &self,
        link_id: BlobHash,
    ) -> Result<SignedEnvelope<localpeer_proto::CuratedLinkEntry>, NodeError> {
        let mut links = self.list_curated_links();
        let existing = links
            .iter()
            .find(|e| e.author == self.identity.channel_id() && e.payload.link_id == link_id)
            .cloned()
            .ok_or_else(|| NodeError::NotFound(format!("curated link {} not found", link_id.to_hex())))?;
        let now = unix_now();
        let mut payload = existing.payload;
        payload.endorsed = false;
        payload.seq = payload.seq.saturating_add(1);
        let env = SignedEnvelope::sign(&self.identity, now, payload)?;
        crate::upsert_curated_link(&mut links, env.clone())?;
        crate::save_curated_links(&self.config.data_dir, &links)?;
        Ok(env)
    }

    /// Verifies and merges incoming signed `CuratedLinkEntry` endorsements from peers/curators.
    pub fn import_curated_links(
        &self,
        incoming: Vec<SignedEnvelope<localpeer_proto::CuratedLinkEntry>>,
    ) -> Result<usize, NodeError> {
        let mut links = self.list_curated_links();
        let mut merged = 0usize;
        for env in incoming {
            if crate::upsert_curated_link(&mut links, env)? {
                merged += 1;
            }
        }
        crate::save_curated_links(&self.config.data_dir, &links)?;
        Ok(merged)
    }

    /// Lists all signature-verified `CuratedLinkEntry` endorsements stored locally.
    pub fn list_curated_links(&self) -> Vec<SignedEnvelope<localpeer_proto::CuratedLinkEntry>> {
        crate::load_curated_links(&self.config.data_dir)
    }

    /// Computes a 2-hop Web-of-Trust snapshot `(direct_subs, two_hop_endorser_counts)` from
    /// this node's local subscription table and synced `SubscribeEntry` receipts.
    pub async fn wot_follow_graph(
        &self,
    ) -> (
        std::collections::HashSet<ChannelId>,
        std::collections::HashMap<ChannelId, u32>,
    ) {
        let direct_subs: std::collections::HashSet<ChannelId> = self
            .store
            .list_subscriptions()
            .await
            .unwrap_or_default()
            .into_iter()
            .collect();
        let mut two_hop_counts: std::collections::HashMap<ChannelId, u32> =
            std::collections::HashMap::new();
        for link in self.list_curated_links() {
            let candidate = link.author;
            if candidate == self.identity.channel_id()
                || direct_subs.contains(&candidate)
                || two_hop_counts.contains_key(&candidate)
            {
                continue;
            }
            if let Ok(sub_rows) = self.store.list_subscribers(&candidate, 500) {
                let count = sub_rows
                    .iter()
                    .filter(|(sub_id, _)| direct_subs.contains(sub_id))
                    .count() as u32;
                if count > 0 {
                    two_hop_counts.insert(candidate, count);
                }
            }
        }
        (direct_subs, two_hop_counts)
    }

    /// Imports a compiled `.zip` `tantivy` Knowledge Pack into `iroh-blobs` (BLAKE3-addressed),
    /// caches a local copy for instant mounting, signs `SearchPackManifest`, and persists it.
    #[allow(clippy::too_many_arguments)]
    pub async fn publish_search_pack(
        &self,
        pack_slug: String,
        title: String,
        description: String,
        topics: Vec<String>,
        source_license: String,
        doc_count: u64,
        zip_path: &Path,
    ) -> Result<SignedEnvelope<localpeer_proto::SearchPackManifest>, NodeError> {
        let abs_zip = std::path::absolute(zip_path)
            .map_err(|e| NodeError::Storage(format!("resolve pack zip path: {e}")))?;
        let meta = tokio::fs::metadata(&abs_zip)
            .await
            .map_err(|e| NodeError::Storage(format!("stat pack zip: {e}")))?;
        let add_out = self
            .blobs
            .blobs()
            .add_path(&abs_zip)
            .with_tag()
            .await
            .map_err(|e| NodeError::Storage(format!("import search pack into iroh-blobs: {e:#}")))?;
        let archive_blob = BlobHash::from_bytes(*add_out.hash.as_bytes());
        let now = unix_now();

        let clean_slug = pack_slug
            .trim()
            .to_ascii_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' })
            .collect::<String>()
            .trim_matches('-')
            .to_string();
        let manifest = localpeer_proto::SearchPackManifest {
            pack_slug: if clean_slug.is_empty() {
                format!("pack-{}", &archive_blob.to_hex()[..8])
            } else {
                clean_slug
            },
            title: title.trim().to_string(),
            description: description.trim().to_string(),
            topics: topics
                .into_iter()
                .map(|t| t.trim().trim_start_matches('#').to_ascii_lowercase())
                .filter(|t| !t.is_empty())
                .collect(),
            doc_count,
            archive_blob,
            byte_len: meta.len(),
            published_at: now,
            source_license: if source_license.trim().is_empty() {
                "MIT OR Apache-2.0".to_string()
            } else {
                source_license.trim().to_string()
            },
        };

        let cache_zip = crate::search_pack_zip_path(&self.config.data_dir, &manifest);
        if let Some(parent) = cache_zip.parent() {
            let _ = tokio::fs::create_dir_all(parent).await;
        }
        if abs_zip != cache_zip {
            let _ = tokio::fs::copy(&abs_zip, &cache_zip).await;
        }

        let env = SignedEnvelope::sign(&self.identity, now, manifest)?;
        let mut packs = self.list_search_packs();
        crate::upsert_search_pack(&mut packs, env.clone())?;
        crate::save_search_packs(&self.config.data_dir, &packs)?;
        Ok(env)
    }

    /// Verifies a signed `SearchPackManifest`, checks the local BLAKE3 refusal list, fetches the
    /// verified `.zip` shard over `iroh-blobs` from `peer_ticket` if not already local, caches it
    /// to `<data_dir>/search_packs/<blake3>.zip`, and registers the pack locally.
    pub async fn install_search_pack(
        &self,
        manifest_env: SignedEnvelope<localpeer_proto::SearchPackManifest>,
        peer_ticket: Option<&str>,
    ) -> Result<std::path::PathBuf, NodeError> {
        manifest_env.verify()?;
        let pack = &manifest_env.payload;
        if self.is_blob_locally_refused(&pack.archive_blob) {
            return Err(NodeError::Storage(format!(
                "SearchPack archive {} is blocked by your local BLAKE3 refusal list",
                pack.archive_blob.to_hex()
            )));
        }

        let iroh_hash = iroh_blobs::Hash::from_bytes(*pack.archive_blob.as_bytes());
        let already_have = self
            .blobs
            .blobs()
            .has(iroh_hash)
            .await
            .map_err(|e| NodeError::Storage(format!("check pack blob: {e}")))?;

        if !already_have {
            let target = peer_ticket
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    NodeError::NotFound(
                        "SearchPack blob not in local vault; provide a peer_ticket or ChannelId to fetch over P2P"
                            .into(),
                    )
                })?;
            let (_peer_ch, raw_peer_addr) = parse_peer_target(target)?;
            let peer_addr = self.sanitize_peer_addr(raw_peer_addr);
            if !peer_addr.addrs.is_empty() {
                self.memory_lookup.add_endpoint_info(peer_addr.clone());
            }
            let dial_timeout = if self.config.relay_only {
                Duration::from_secs(15)
            } else {
                Duration::from_secs(10)
            };
            let blob_conn = tokio::time::timeout(
                dial_timeout,
                self.endpoint.connect(peer_addr, iroh_blobs::ALPN),
            )
            .await
            .map_err(|_| NodeError::Transport("timeout dialing search pack peer".into()))?
            .map_err(|e| NodeError::Transport(format!("dial search pack peer: {e}")))?;
            self.blobs
                .remote()
                .execute_get(blob_conn, GetRequest::blob(iroh_hash))
                .complete()
                .await
                .map_err(|e| NodeError::Transport(format!("fetch search pack blob: {e}")))?;
        }

        let zip_dest = crate::search_pack_zip_path(&self.config.data_dir, pack);
        if let Some(parent) = zip_dest.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .map_err(|e| NodeError::Storage(format!("create search_packs dir: {e}")))?;
        }
        if !zip_dest.exists() {
            // Stream the verified blob directly to a sibling temp file while incrementally hashing
            // BLAKE3 so multi-hundred-MB Knowledge Packs never OOM viewer RAM (`W1-P0-9`).
            let tmp_dest = zip_dest.with_extension("zip.part");
            let stream_res = async {
                let mut reader = self.blobs.blobs().reader(iroh_hash);
                let mut file = tokio::fs::File::create(&tmp_dest)
                    .await
                    .map_err(|e| NodeError::Storage(format!("create pack temp zip: {e}")))?;
                let mut hasher = blake3::Hasher::new();
                let mut buf = vec![0u8; 64 * 1024];
                loop {
                    let n = tokio::io::AsyncReadExt::read(&mut reader, &mut buf)
                        .await
                        .map_err(|e| NodeError::Storage(format!("stream pack blob: {e}")))?;
                    if n == 0 {
                        break;
                    }
                    hasher.update(&buf[..n]);
                    tokio::io::AsyncWriteExt::write_all(&mut file, &buf[..n])
                        .await
                        .map_err(|e| NodeError::Storage(format!("write pack temp zip: {e}")))?;
                }
                tokio::io::AsyncWriteExt::flush(&mut file)
                    .await
                    .map_err(|e| NodeError::Storage(format!("flush pack temp zip: {e}")))?;
                drop(file);

                let digest = hasher.finalize();
                if digest.as_bytes() != pack.archive_blob.as_bytes() {
                    return Err(NodeError::Storage(
                        "fetched SearchPack blob failed BLAKE3 integrity verification".into(),
                    ));
                }
                tokio::fs::rename(&tmp_dest, &zip_dest)
                    .await
                    .map_err(|e| NodeError::Storage(format!("commit pack zip cache: {e}")))?;
                Ok::<(), NodeError>(())
            }
            .await;
            if let Err(err) = stream_res {
                let _ = tokio::fs::remove_file(&tmp_dest).await;
                return Err(err);
            }
        }

        let mut packs = self.list_search_packs();
        crate::upsert_search_pack(&mut packs, manifest_env)?;
        crate::save_search_packs(&self.config.data_dir, &packs)?;
        Ok(zip_dest)
    }

    /// Lists all signature-verified `SearchPackManifest` packs installed or published on this node.
    pub fn list_search_packs(&self) -> Vec<SignedEnvelope<localpeer_proto::SearchPackManifest>> {
        crate::load_search_packs(&self.config.data_dir)
    }

    // === v0.6.1 Honest 3-Tier Privacy-Preserving View Analytics ===

    /// Emits a privacy-preserving, unlinkable `ViewReceipt` after a viewer actively watches a video
    /// for `>= 30s` (or `>= 50%` of a short clip), mining `16-bit` BLAKE3 micro-PoW off the async
    /// runtime and delivering the receipt to the creator's node/seedbox over `LOCALPEER_SYNC_ALPN`.
    ///
    /// Privacy guarantees:
    /// - Returns `Ok(None)` immediately when `watch_privately` is enabled locally (or Family Mode is active).
    /// - Uses a per-video derived ephemeral Ed25519 key (`derive_unlinkable_view_identity`) so
    ///   repeat plays deduplicate cleanly to 1 unique view without ever linking back to the viewer's
    ///   real `ChannelId` or allowing cross-video tracking.
    pub async fn emit_view_receipt_and_sync(
        &self,
        creation_author: ChannelId,
        creation_slug: String,
        watch_secs: u32,
        duration_ms: Option<u64>,
    ) -> Result<Option<(SignedEnvelope<localpeer_proto::ViewReceipt>, bool)>, NodeError> {
        let policy = self.load_safety_policy();
        if policy.watch_privately || policy.family_mode_enabled {
            return Ok(None);
        }
        if !localpeer_proto::qualifies_for_view_receipt(watch_secs, duration_ms) {
            return Ok(None);
        }

        // Derive an unlinkable per-video Ed25519 identity scoped strictly to (viewer, creator, slug).
        let viewer_seed = self.identity.to_seed_bytes();
        let epoch_bucket = 0u32; // lifetime-unique deduplication per video
        let view_identity = localpeer_proto::derive_unlinkable_view_identity(
            &viewer_seed,
            &creation_author,
            &creation_slug,
            epoch_bucket,
        );
        let view_pubkey = view_identity.channel_id();

        let mut receipt = localpeer_proto::ViewReceipt {
            creation_author,
            creation_slug,
            epoch_bucket,
            watch_secs,
            pow: None,
        };
        let pow_bits = self
            .config
            .unknown_key_pow_bits
            .min(localpeer_proto::DEFAULT_VIEW_POW_BITS);
        if pow_bits > 0 {
            let binding = receipt.pow_binding_bytes(&view_pubkey)?;
            let stamp = tokio::task::spawn_blocking(move || compute_pow(&binding, pow_bits))
                .await
                .map_err(|e| NodeError::Storage(format!("view pow task join: {e}")))??;
            receipt.pow = Some(stamp);
        }

        let env = SignedEnvelope::sign(&view_identity, unix_now(), receipt)?;
        self.store.put_view_receipt(env.clone(), pow_bits)?;

        // Push directly to the creator's node (or queue in durable SQLite outbox if temporarily
        // unreachable or slow on cold Privacy Mode DHT+relay lookup).
        let delivered = if creation_author == self.identity.channel_id() {
            true
        } else {
            self.push_social_record_or_queue(creation_author, SyncRecord::ViewReceipt(env.clone()))
                .await
        };
        Ok(Some((env, delivered)))
    }

    /// Attach or clear an optional mirrored YouTube video ID on an owned creation so the
    /// LocalPeer Companion extension can auto-match active or terminated YouTube URLs offline.
    pub async fn set_creation_youtube_mirror_id(
        &self,
        slug: &str,
        youtube_video_id: Option<String>,
    ) -> Result<SignedEnvelope<CreationManifest>, NodeError> {
        let local_ch = self.identity.channel_id();
        let existing = self
            .store
            .get_creation(&local_ch, slug)?
            .ok_or_else(|| NodeError::NotFound(format!("creation '{slug}' not found")))?;

        let mut manifest = existing.payload;
        manifest.youtube_mirror_video_id = youtube_video_id;
        manifest.updated_at = unix_now().max(manifest.updated_at.saturating_add(1));

        let env = SignedEnvelope::sign(&self.identity, unix_now(), manifest)?;
        self.store.put_creation(env.clone()).await?;
        if self.discovery.is_public_broadcast_enabled() {
            let _ = self
                .gossip_broadcast_message(&DiscoveryGossipMessage::Creation(env.clone()))
                .await;
        }
        Ok(env)
    }

    /// Delete an owned creation from this node's local catalog.
    pub fn delete_creation(&self, slug: &str) -> Result<bool, NodeError> {
        self.store.delete_creation(&self.identity.channel_id(), slug)
    }

    /// Sign and store a thread-scoped moderation toggle (`"pin"`, `"heart"`, `"hide"`) owned by
    /// this channel. Strictly affects ONLY this creation's thread—never bans any `ChannelId`.
    pub async fn moderate_comment(
        &self,
        creation_slug: String,
        comment_id: BlobHash,
        action: &str,
    ) -> Result<SignedEnvelope<ThreadModerationList>, NodeError> {
        let local_ch = self.identity.channel_id();
        let existing = self.store.get_thread_moderation(&local_ch, &creation_slug)?;
        let mut list = existing
            .map(|e| e.payload)
            .unwrap_or_else(|| ThreadModerationList {
                creation_slug: creation_slug.clone(),
                pinned_comment: None,
                hearted_comments: Vec::new(),
                hidden_comments: Vec::new(),
                seq: 0,
            });

        match action {
            "pin" => {
                if list.pinned_comment == Some(comment_id) {
                    list.pinned_comment = None;
                } else {
                    list.pinned_comment = Some(comment_id);
                }
            }
            "heart" => {
                if let Some(pos) = list.hearted_comments.iter().position(|h| h == &comment_id) {
                    list.hearted_comments.remove(pos);
                } else {
                    list.hearted_comments.push(comment_id);
                }
            }
            "hide" => {
                if let Some(pos) = list.hidden_comments.iter().position(|h| h == &comment_id) {
                    list.hidden_comments.remove(pos);
                } else {
                    list.hidden_comments.push(comment_id);
                }
            }
            other => {
                return Err(NodeError::Storage(format!(
                    "unsupported thread moderation action '{other}'"
                )));
            }
        }

        list.seq = list.seq.saturating_add(1).max(unix_now());
        let env = SignedEnvelope::sign(&self.identity, unix_now(), list)?;
        self.store.put_thread_moderation(env.clone()).await?;
        Ok(env)
    }

    /// Post a signed top-level comment and push it live over `LOCALPEER_SYNC_ALPN`.
    pub async fn post_comment_and_sync(
        &self,
        creation_author: ChannelId,
        creation_slug: String,
        body_md: String,
    ) -> Result<(SignedEnvelope<CommentEntry>, bool), NodeError> {
        self.post_comment_and_sync_with_parent(creation_author, creation_slug, body_md, None)
            .await
    }

    /// Post a signed comment or threaded reply (`parent_id`) mining micro-PoW off the async
    /// executor for remote creators and pushing live over `LOCALPEER_SYNC_ALPN`.
    pub async fn post_comment_and_sync_with_parent(
        &self,
        creation_author: ChannelId,
        creation_slug: String,
        body_md: String,
        parent_id: Option<BlobHash>,
    ) -> Result<(SignedEnvelope<CommentEntry>, bool), NodeError> {
        let is_local = creation_author == self.identity.channel_id();
        let pow_bits = if is_local {
            0
        } else {
            self.config.unknown_key_pow_bits
        };
        let now = unix_now();
        let comment_id_input = format!(
            "{}:{}:{}:{}:{:?}",
            self.channel_id().to_hex(),
            creation_slug,
            now,
            body_md,
            parent_id.map(|p| p.to_hex())
        );
        let mut entry = CommentEntry {
            creation_author,
            creation_slug,
            comment_id: BlobHash::of_bytes(comment_id_input.as_bytes()),
            parent_id,
            body_md,
            timestamp_ref_ms: None,
            deleted: false,
            seq: 1,
            pow: None,
        };
        if pow_bits > 0 {
            let binding = entry.pow_binding_bytes(&self.channel_id())?;
            // Offload BLAKE3 micro-PoW mining so Tokio networking tasks never stall.
            let stamp = tokio::task::spawn_blocking(move || compute_pow(&binding, pow_bits))
                .await
                .map_err(|e| NodeError::Storage(format!("pow task join: {e}")))??;
            entry.pow = Some(stamp);
        }

        let env = SignedEnvelope::sign(&self.identity, now, entry)?;
        self.store.put_comment(env.clone(), 0).await?;

        if is_local {
            return Ok((env, true));
        }

        let synced = self
            .push_social_record_or_queue(creation_author, SyncRecord::Comment(env.clone()))
            .await;
        Ok((env, synced))
    }

    /// Post a signed Like (`+1`) or Dislike (`-1`) reaction (with offloaded micro-PoW for remote
    /// creators) and push it live over `LOCALPEER_SYNC_ALPN` to the creator's node.
    pub async fn post_reaction_and_sync(
        &self,
        creation_author: ChannelId,
        creation_slug: String,
        vote: i8,
    ) -> Result<(SignedEnvelope<ReactionEntry>, bool), NodeError> {
        let is_local = creation_author == self.identity.channel_id();
        let pow_bits = if is_local {
            0
        } else {
            self.config.unknown_key_pow_bits
        };
        let now = unix_now();
        let mut entry = ReactionEntry {
            creation_author,
            creation_slug,
            vote,
            seq: now,
            pow: None,
        };
        entry.validate_vote()?;
        if pow_bits > 0 {
            let binding = entry.pow_binding_bytes(&self.channel_id())?;
            let stamp = tokio::task::spawn_blocking(move || compute_pow(&binding, pow_bits))
                .await
                .map_err(|e| NodeError::Storage(format!("pow task join: {e}")))??;
            entry.pow = Some(stamp);
        }

        let env = SignedEnvelope::sign(&self.identity, now, entry)?;
        self.store.put_reaction(env.clone(), 0).await?;

        if is_local {
            return Ok((env, true));
        }

        let synced = self
            .push_social_record_or_queue(creation_author, SyncRecord::Reaction(env.clone()))
            .await;
        Ok((env, synced))
    }

    /// Sign, mine BLAKE3 Micro-PoW for, store, and push a public `SubscribeEntry` receipt
    /// (`active = true` for subscribe, `false` for unsubscribe) to `creator`.
    ///
    /// Why: Lets creators and viewers observe unfakeable, Sybil-resistant subscriber counts
    /// without a central server or global follow-list dossier, while privacy-sensitive viewers
    /// can skip calling this method via Private Subscribe mode.
    pub async fn publish_subscription_receipt(
        &self,
        creator: ChannelId,
        active: bool,
    ) -> Result<(SignedEnvelope<SubscribeEntry>, bool), NodeError> {
        if creator == self.identity.channel_id() {
            return Err(NodeError::Storage(
                "cannot subscribe to your own channel".to_string(),
            ));
        }
        let pow_bits = self.config.unknown_key_pow_bits;
        let now = unix_now();
        // Use millisecond-granular monotonic seq so rapid subscribe -> unsubscribe clicks always advance.
        let seq = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(now.saturating_mul(1000));
        let mut entry = SubscribeEntry {
            creator,
            active,
            seq,
            pow: None,
        };
        if pow_bits > 0 {
            let binding = entry.pow_binding_bytes(&self.channel_id())?;
            let stamp = tokio::task::spawn_blocking(move || compute_pow(&binding, pow_bits))
                .await
                .map_err(|e| NodeError::Storage(format!("pow task join: {e}")))??;
            entry.pow = Some(stamp);
        }
        let env = SignedEnvelope::sign(&self.identity, now, entry)?;
        self.store.put_subscriber_receipt(env.clone(), 0).await?;

        let synced = self
            .push_social_record_or_queue(creator, SyncRecord::Subscription(env.clone()))
            .await;
        Ok((env, synced))
    }

    /// Remove `channel` from local subscriptions and optionally broadcast a signed unsubscribe receipt.
    pub async fn unsubscribe_channel(
        &self,
        channel: ChannelId,
        send_receipt: bool,
    ) -> Result<bool, NodeError> {
        self.store.unsubscribe_local(&channel)?;
        if send_receipt && channel != self.identity.channel_id() {
            let (_, synced) = self.publish_subscription_receipt(channel, false).await?;
            return Ok(synced);
        }
        Ok(false)
    }

    /// Pull latest verified social records (comments, likes/dislikes, thread moderation, sponsors,
    /// and profile) from a remote creator over `LOCALPEER_SYNC_ALPN` with a bounded timeout, and
    /// flush any pending outbound views/likes/comments/subscriptions queued for this creator.
    pub async fn sync_channel_social(&self, creator: ChannelId) -> Result<usize, NodeError> {
        if creator == self.identity.channel_id() {
            return Ok(0);
        }
        if self.config.relay_only {
            let _ = tokio::time::timeout(Duration::from_secs(3), self.endpoint.online()).await;
        }
        let addr = self.resolve_peer_addr(creator)?;
        let dial_timeout = if self.config.relay_only {
            Duration::from_secs(12)
        } else {
            Duration::from_secs(5)
        };
        let conn = tokio::time::timeout(
            dial_timeout,
            self.endpoint.connect(addr, LOCALPEER_SYNC_ALPN),
        )
        .await
        .map_err(|_| NodeError::Transport("timeout dialing creator for social sync".to_string()))?
        .map_err(|e| NodeError::Transport(format!("dial creator social sync: {e}")))?;

        let records = fetch_all_records_paginated(&conn, creator, 20).await?;
        // Also flush any queued outbound social records for this creator over the already-open QUIC conn!
        if let Ok(queued) = self.store.list_pending_social_pushes(200) {
            let mut ids = Vec::new();
            let mut batch = Vec::new();
            for (id, target, rec) in queued {
                if target == creator {
                    ids.push(id);
                    batch.push(rec);
                }
            }
            if !batch.is_empty()
                && let Ok((accepted, rejected)) = push_records(&conn, batch).await
                && (accepted > 0 || rejected > 0)
            {
                let _ = self.store.delete_pending_social_pushes(&ids);
            }
        }
        conn.close(0u32.into(), b"social-sync-done");

        let mut ingested = 0usize;
        for rec in records {
            match &rec {
                SyncRecord::ChannelProfile(env) => {
                    self.discovery.ingest_profile(env.clone(), "dht");
                }
                SyncRecord::CreationManifest(env) => {
                    self.discovery.ingest_creation(env.clone(), "dht");
                }
                _ => {}
            }
            // Ingest verified comments, reactions, moderation lists, sponsors, and profiles into SQLite.
            if self.store.ingest_sync_record(rec, 0).await.is_ok() {
                ingested += 1;
            }
        }
        Ok(ingested)
    }

    /// Push a signed social record (view receipt, like/dislike, comment, or subscription) to
    /// `target` over `LOCALPEER_SYNC_ALPN` using relay-safe peer resolution and generous timeouts
    /// in Privacy Mode (`relay_only`). If `target` is currently unreachable, durably enqueues the
    /// record in SQLite `pending_social_outbox` for automatic background retry.
    async fn push_social_record_or_queue(&self, target: ChannelId, record: SyncRecord) -> bool {
        if self.config.relay_only {
            let _ = tokio::time::timeout(Duration::from_secs(3), self.endpoint.online()).await;
        }
        let push_timeout = if self.config.relay_only {
            Duration::from_secs(15)
        } else {
            Duration::from_secs(8)
        };
        let delivered = match self.resolve_peer_addr(target) {
            Ok(addr) => matches!(
                tokio::time::timeout(
                    push_timeout,
                    self.push_records_to_peer(addr, vec![record.clone()]),
                )
                .await,
                Ok(Ok((accepted, _))) if accepted > 0
            ),
            Err(_) => false,
        };
        if !delivered {
            let _ = self
                .store
                .enqueue_pending_social_push(&target, &record, unix_now());
        }
        delivered
    }

    /// Immediately attempt to flush all queued outbound social records (views, likes, comments,
    /// subscriptions) to their target creator nodes. Returns the number of delivered rows.
    pub async fn flush_pending_social_outbox(&self) -> usize {
        flush_pending_outbox_inner(
            &self.store,
            &self.endpoint,
            &self.discovery,
            self.config.relay_only,
        )
        .await
    }

    /// Push arbitrary signed records to a peer over `LOCALPEER_SYNC_ALPN` and return `(accepted, rejected)`.
    pub async fn push_records_to_peer(
        &self,
        peer_addr: EndpointAddr,
        records: Vec<SyncRecord>,
    ) -> Result<(usize, usize), NodeError> {
        let dial_addr = self.sanitize_peer_addr(peer_addr);
        let conn = self
            .endpoint
            .connect(dial_addr, LOCALPEER_SYNC_ALPN)
            .await
            .map_err(|e| NodeError::Transport(format!("dial push peer: {e}")))?;
        let ack = push_records(&conn, records).await?;
        conn.close(0u32.into(), b"push-done");
        Ok(ack)
    }

    /// Gracefully shut down background discovery tasks, HTTP gateway, iroh router, and `FsStore`.
    pub async fn shutdown(mut self) -> Result<(), NodeError> {
        if let Ok(mut tasks) = self.bg_tasks.lock() {
            for task in tasks.drain(..) {
                task.abort();
            }
        }
        self.gateway.shutdown();
        self.router
            .shutdown()
            .await
            .map_err(|e| NodeError::Transport(format!("router shutdown: {e}")))?;
        Ok(())
    }
}

/// Parse either a full `EndpointAddr` JSON Peer Ticket OR a bare 64-hex `ChannelId` (resolved via DHT).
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

async fn broadcast_catalog_from_store(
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
async fn fetch_all_records_paginated(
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

async fn pull_peer_metadata_into_discovery(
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

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn bytes_to_hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut s, "{b:02x}");
    }
    s
}

fn hex_to_bytes(hex: &str) -> Option<Vec<u8>> {
    let clean = hex.trim();
    if !clean.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(clean.len() / 2);
    let (chunks, _) = clean.as_bytes().as_chunks::<2>();
    for chunk in chunks {
        let s = std::str::from_utf8(chunk).ok()?;
        let val = u8::from_str_radix(s, 16).ok()?;
        out.push(val);
    }
    Some(out)
}

fn derive_slug_from_title(title: &str, blob: &BlobHash) -> String {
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

fn guess_mime(path: &Path, kind: &MediaKind) -> String {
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
async fn flush_pending_outbox_inner(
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
