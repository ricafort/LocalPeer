//! Live `LocalPeerNode` runtime uniting `iroh 1.5`, `iroh-blobs 0.105`, `iroh-gossip 0.103`,
//! `SqliteReplicaStore`, subscriber auto-pinning LRU, and the loopback HTTP `206` gateway.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use iroh::endpoint::presets;
use iroh::protocol::Router;
use iroh::{Endpoint, EndpointAddr, RelayMap, RelayMode, RelayUrl, SecretKey};
use iroh_blobs::api::Store;
use iroh_blobs::protocol::GetRequest;
use iroh_blobs::store::fs::FsStore;
use iroh_blobs::{BlobsProtocol, HashAndFormat};
use iroh_gossip::Gossip;
use iroh_mainline_address_lookup::DhtAddressLookup;
use iroh_mdns_address_lookup::MdnsAddressLookup;
use localpeer_proto::{
    BlobHash, ChannelId, CommentEntry, CreationManifest, LicenseKind, MediaKind, MediaRendition,
    ReactionEntry, SignedBoost, SignedEnvelope, SigningIdentity, SponsorSlotManifest, compute_pow,
    normalize_slug,
};
use tokio::sync::broadcast;
use tracing::{debug, info, warn};

use crate::gateway::HttpRangeGateway;
use crate::store::SqliteReplicaStore;
use crate::sync::{LocalPeerSyncHandler, SyncRecord, fetch_records_since, push_records};
use crate::{LOCALPEER_SYNC_ALPN, NodeConfig, NodeError, RelaySetting, ReplicaStore};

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

/// Running LocalPeer P2P node holding the `iroh 1.5` Router, blob vault, SQLite store, and HTTP gateway.
pub struct LocalPeerNode {
    identity: SigningIdentity,
    config: NodeConfig,
    endpoint: Endpoint,
    router: Router,
    blobs: FsStore,
    #[allow(dead_code)]
    gossip: Gossip,
    store: SqliteReplicaStore,
    gateway: HttpRangeGateway,
    boost_tx: broadcast::Sender<SignedBoost>,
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
        let mut builder = Endpoint::builder(presets::Minimal)
            .secret_key(secret_key)
            .relay_mode(relay_mode);

        if config.enable_mdns {
            builder = builder.address_lookup(MdnsAddressLookup::builder());
        }
        if config.enable_mainline_dht {
            builder = builder.address_lookup(DhtAddressLookup::builder());
        }

        let endpoint = builder
            .bind()
            .await
            .map_err(|e| NodeError::Transport(format!("bind iroh endpoint: {e}")))?;

        let gossip = Gossip::builder().spawn(endpoint.clone());
        let (boost_tx, _) = broadcast::channel::<SignedBoost>(128);
        let sync_handler = LocalPeerSyncHandler::new(
            store.clone(),
            config.unknown_key_pow_bits,
            boost_tx.clone(),
        );
        let blobs_protocol = BlobsProtocol::new(&blobs, None);

        let router = Router::builder(endpoint.clone())
            .accept(iroh_blobs::ALPN, blobs_protocol)
            .accept(iroh_gossip::ALPN, gossip.clone())
            .accept(LOCALPEER_SYNC_ALPN, sync_handler)
            .spawn();

        let blob_store_api: Store = blobs.clone().into();
        let gateway =
            HttpRangeGateway::start(config.http_gateway_port, blob_store_api, boost_tx.clone())
                .await?;

        info!(
            channel_id = %identity.channel_id(),
            gateway = %gateway.base_url(),
            "LocalPeerNode started"
        );

        Ok(Self {
            identity,
            config,
            endpoint,
            router,
            blobs,
            gossip,
            store,
            gateway,
            boost_tx,
        })
    }

    /// Permanent cryptographic `ChannelId` of this node.
    pub fn channel_id(&self) -> ChannelId {
        self.identity.channel_id()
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
        let meta = tokio::fs::metadata(file_path)
            .await
            .map_err(|e| NodeError::Storage(format!("stat publish file: {e}")))?;
        let byte_len = meta.len();

        let tag_info = self
            .blobs
            .blobs()
            .add_path(file_path)
            .with_tag()
            .await
            .map_err(|e| NodeError::Storage(format!("import file into iroh-blobs: {e}")))?;
        let blob_hash = BlobHash::from_bytes(*tag_info.hash.as_bytes());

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
            duration_ms: None,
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
        Ok(env)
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

        let sync_conn = self
            .endpoint
            .connect(peer_addr.clone(), LOCALPEER_SYNC_ALPN)
            .await
            .map_err(|e| NodeError::Transport(format!("dial sync peer: {e}")))?;

        let (records, _next_seq) = fetch_records_since(&sync_conn, channel, 0, 500).await?;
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

        if auto_pin && self.config.auto_pin_enabled && !blobs_to_pin.is_empty() {
            let blob_conn = self
                .endpoint
                .connect(peer_addr, iroh_blobs::ALPN)
                .await
                .map_err(|e| NodeError::Transport(format!("dial blobs peer: {e}")))?;

            let now = unix_now();
            for (blob_hash, expected_len) in blobs_to_pin {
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
                    self.config.auto_pin_budget_bytes,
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
            let binding = entry.pow_binding_bytes()?;
            entry.pow = Some(compute_pow(&binding, pow_bits)?);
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
            let binding = entry.pow_binding_bytes()?;
            entry.pow = Some(compute_pow(&binding, pow_bits)?);
        }

        let env = SignedEnvelope::sign(&self.identity, now, entry)?;
        self.store.put_reaction(env.clone(), 0).await?;

        if let Some(addr) = peer_addr {
            self.push_records_to_peer(addr, vec![SyncRecord::Reaction(env.clone())])
                .await?;
        }
        Ok(env)
    }

    /// Push arbitrary signed records to a peer over `LOCALPEER_SYNC_ALPN` and return `(accepted, rejected)`.
    pub async fn push_records_to_peer(
        &self,
        peer_addr: EndpointAddr,
        records: Vec<SyncRecord>,
    ) -> Result<(usize, usize), NodeError> {
        let conn = self
            .endpoint
            .connect(peer_addr, LOCALPEER_SYNC_ALPN)
            .await
            .map_err(|e| NodeError::Transport(format!("dial push peer: {e}")))?;
        let ack = push_records(&conn, records).await?;
        conn.close(0u32.into(), b"push-done");
        Ok(ack)
    }

    /// Gracefully shut down the HTTP gateway, iroh router, and persistent `FsStore`.
    pub async fn shutdown(mut self) -> Result<(), NodeError> {
        self.gateway.shutdown();
        self.router
            .shutdown()
            .await
            .map_err(|e| NodeError::Transport(format!("router shutdown: {e}")))?;
        Ok(())
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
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
