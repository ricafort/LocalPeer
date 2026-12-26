//! P2P discovery, progressive streaming, topic meshes, subscriptions, seedbox & social sync.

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
use crate::store::{SqliteReplicaStore, StoredDisputeNotice};
use crate::sync::{LocalPeerSyncHandler, SyncRecord, fetch_records_since, push_records};
use crate::{
    LOCALPEER_SYNC_ALPN, LiveTransport, NodeConfig, NodeError, RelaySetting, ReplicaStore,
};

use super::{
    ActiveLiveSession, LocalPeerNode, SubscribeSyncSummary, broadcast_catalog_from_store,
    derive_slug_from_title, fetch_all_records_paginated, flush_pending_outbox_inner, guess_mime,
    parse_peer_target, pull_peer_metadata_into_discovery, run_discovery_gossip_loop, unix_now,
};

impl LocalPeerNode {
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
    /// Enforces local BLAKE3 / BadBits / channel refusal policies before dialing or reading.
    pub async fn read_blob_bytes(
        &self,
        creator: ChannelId,
        blob: BlobHash,
        max_bytes: usize,
    ) -> Result<Vec<u8>, NodeError> {
        let policy = self.load_safety_policy();
        if policy.is_blob_refused(&blob) || policy.is_channel_refused(&creator) {
            return Err(NodeError::Storage(format!(
                "blob {} is blocked by your local safety refusal list",
                blob.to_hex()
            )));
        }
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

    /// Read verified bytes for a thumbnail or `.vtt` subtitle track WITHOUT permanently pinning
    /// `autopin-<hash>` or co-seeding when `pin_permanently` is `false` (`VULN-1` defense).
    ///
    /// Why this exists:
    /// Previously, loading a remote Discover thumbnail called `ensure_blob_available`, which
    /// pinned `autopin-<hash>` in `FsStore` and caused the viewer's PC to permanently store and
    /// co-seed strangers' images. With `pin_permanently = false`, we hold only a scoped RAII
    /// `temp_tag` during the read so `FsStore`'s background GC sweeps unsubscribed remote
    /// previews off disk automatically once served.
    pub async fn read_blob_bytes_ephemeral(
        &self,
        creator: ChannelId,
        blob: BlobHash,
        max_bytes: usize,
        pin_permanently: bool,
    ) -> Result<Vec<u8>, NodeError> {
        if pin_permanently {
            return self.read_blob_bytes(creator, blob, max_bytes).await;
        }
        let policy = self.load_safety_policy();
        if policy.is_blob_refused(&blob) || policy.is_channel_refused(&creator) {
            return Err(NodeError::Storage(format!(
                "blob {} is blocked by your local safety refusal list",
                blob.to_hex()
            )));
        }

        let iroh_hash = iroh_blobs::Hash::from_bytes(*blob.as_bytes());
        // Scoped temp tag protects the blob only for the duration of this read; drops at return.
        let _temp_tag = self
            .blobs
            .tags()
            .temp_tag(HashAndFormat::raw(iroh_hash))
            .await
            .ok();

        let already_have = self
            .blobs
            .blobs()
            .has(iroh_hash)
            .await
            .map_err(|e| NodeError::Storage(format!("check blob presence: {e}")))?;
        if !already_have {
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
            .map_err(|_| NodeError::Transport("timeout dialing creator for ephemeral preview".into()))?
            .map_err(|e| NodeError::Transport(format!("dial creator for ephemeral preview: {e}")))?;

            self.blobs
                .remote()
                .execute_get(blob_conn.clone(), GetRequest::blob(iroh_hash))
                .complete()
                .await
                .map_err(|e| NodeError::Transport(format!("fetch ephemeral preview {blob}: {e}")))?;
            blob_conn.close(0u32.into(), b"ephemeral-preview-done");
        }

        let bytes = self
            .blobs
            .blobs()
            .get_bytes(iroh_hash)
            .await
            .map_err(|e| NodeError::Storage(format!("read ephemeral blob bytes {blob}: {e}")))?;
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
        // Universal client-side refusal gate (`VULN-1`): never fetch, pin, or serve a refused hash.
        let policy = self.load_safety_policy();
        if policy.is_blob_refused(&blob) || policy.is_channel_refused(&creator) {
            return Err(NodeError::Storage(format!(
                "blob {} is blocked by your local safety refusal list",
                blob.to_hex()
            )));
        }
        let iroh_hash = iroh_blobs::Hash::from_bytes(*blob.as_bytes());
        let _temp_tag = self
            .blobs
            .tags()
            .temp_tag(HashAndFormat::raw(iroh_hash))
            .await
            .ok();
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
        let (tx, rx) = topic.split();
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
        let handle = tokio::spawn(run_discovery_gossip_loop(
            rx,
            tx,
            disc,
            ep,
            st,
            local_ch,
            topic_label,
        ));
        if let Ok(mut tasks) = self.bg_tasks.lock() {
            tasks.push(handle);
        }

        Ok(norm)
    }

    pub(super) async fn gossip_broadcast_message(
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

    /// Subscribe to `channel`, sync its signed history from `peer_addr`, and auto-pin blobs if enabled.
    pub async fn subscribe_and_sync(
        &self,
        channel: ChannelId,
        peer_addr: EndpointAddr,
        auto_pin: bool,
    ) -> Result<SubscribeSyncSummary, NodeError> {
        let ctx = SubscribeSyncContext {
            data_dir: &self.config.data_dir,
            store: &self.store,
            blobs: &self.blobs,
            endpoint: &self.endpoint,
            discovery: &self.discovery,
            memory_lookup: &self.memory_lookup,
            relay_only: self.config.relay_only,
            unknown_key_pow_bits: self.config.unknown_key_pow_bits,
            auto_pin_enabled: &self.auto_pin_enabled,
            auto_pin_budget_bytes: &self.auto_pin_budget_bytes,
        };
        subscribe_and_sync_components(&ctx, channel, peer_addr, auto_pin).await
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
        self.discovery.set_channel_protected(channel, false);
        if send_receipt && channel != self.identity.channel_id() {
            let (_, synced) = self.publish_subscription_receipt(channel, false).await?;
            return Ok(synced);
        }
        Ok(false)
    }

    /// Mark or unmark `channel` as protected against public gossip/DHT LRU eviction in discovery
    /// (used when UI routes add/remove local subscriptions directly in `ReplicaStore`).
    pub fn set_channel_discovery_protected(&self, channel: ChannelId, protected: bool) {
        self.discovery.set_channel_protected(channel, protected);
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
    pub(super) async fn push_social_record_or_queue(&self, target: ChannelId, record: SyncRecord) -> bool {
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
}

/// Borrowed component bundle allowing both `LocalPeerNode::subscribe_and_sync` and the
/// `irpc 1.0` `LocalPeerRpcHandler` to share one tested sync + auto-pin implementation
/// without creating an `Arc<LocalPeerNode>` reference cycle.
pub(crate) struct SubscribeSyncContext<'a> {
    pub(crate) data_dir: &'a Path,
    pub(crate) store: &'a SqliteReplicaStore,
    pub(crate) blobs: &'a FsStore,
    pub(crate) endpoint: &'a Endpoint,
    pub(crate) discovery: &'a NetworkDiscoveryState,
    pub(crate) memory_lookup: &'a MemoryLookup,
    pub(crate) relay_only: bool,
    pub(crate) unknown_key_pow_bits: u8,
    pub(crate) auto_pin_enabled: &'a AtomicBool,
    pub(crate) auto_pin_budget_bytes: &'a AtomicU64,
}

/// Shared subscribe + `LOCALPEER_SYNC_ALPN` catch-up + safety-guarded auto-pin workflow.
pub(crate) async fn subscribe_and_sync_components(
    ctx: &SubscribeSyncContext<'_>,
    channel: ChannelId,
    mut peer_addr: EndpointAddr,
    auto_pin: bool,
) -> Result<SubscribeSyncSummary, NodeError> {
    ctx.store.subscribe(channel, auto_pin).await?;
    ctx.discovery.set_channel_protected(channel, true);

    // Strip direct IP addresses in Privacy Mode (`relay_only`) and cache the peer's address
    // in both `memory_lookup` and `discovery` so immediately following subscription receipts,
    // likes, comments, and view receipts reuse the creator's relay URL instead of timing out
    // on a cold Mainline DHT lookup.
    if ctx.relay_only {
        peer_addr.addrs.retain(|a| !a.is_ip());
    }
    let dial_addr = peer_addr;
    if !dial_addr.addrs.is_empty() {
        ctx.memory_lookup.add_endpoint_info(dial_addr.clone());
    }
    ctx.discovery
        .upsert_peer(channel, "subscribe", true, Some(dial_addr.clone()));

    if ctx.relay_only {
        let _ = tokio::time::timeout(Duration::from_secs(3), ctx.endpoint.online()).await;
    }
    let connect_timeout = if ctx.relay_only {
        Duration::from_secs(15)
    } else {
        Duration::from_secs(8)
    };
    let sync_conn = tokio::time::timeout(
        connect_timeout,
        ctx.endpoint.connect(dial_addr.clone(), LOCALPEER_SYNC_ALPN),
    )
    .await
    .map_err(|_| NodeError::Transport("timeout dialing sync peer".to_string()))?
    .map_err(|e| NodeError::Transport(format!("dial sync peer: {e}")))?;

    let records = fetch_all_records_paginated(&sync_conn, channel, 20).await?;
    let mut records_ingested = 0usize;
    let mut blobs_to_pin: Vec<(BlobHash, u64)> = Vec::new();
    let pre_sync_safety = crate::LocalSafetyPolicy::load_from_dir(ctx.data_dir);
    let channel_refused = pre_sync_safety.is_channel_refused(&channel);

    for rec in records {
        if let SyncRecord::CreationManifest(ref env) = rec {
            // Skip ingesting or auto-pinning any manifest matched by multi-frame pHash,
            // BLAKE3, or BadBits opaque refusal entries.
            let phash_refused = pre_sync_safety.is_any_phash_refused(
                env.payload.provenance_phash.as_ref(),
                &env.payload.frame_phashes,
            );
            let any_blob_refused = env
                .payload
                .renditions
                .iter()
                .any(|r| pre_sync_safety.is_blob_refused(&r.blob));
            if channel_refused || phash_refused || any_blob_refused {
                continue;
            }
            for r in &env.payload.renditions {
                blobs_to_pin.push((r.blob, r.byte_len));
            }
        }
        if let SyncRecord::SponsorSlot(ref env) = rec
            && let Some(clip) = env.payload.clip_blob
        {
            blobs_to_pin.push((clip, 0));
        }
        if let Err(e) = ctx
            .store
            .ingest_sync_record(rec, ctx.unknown_key_pow_bits)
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

    if auto_pin && ctx.auto_pin_enabled.load(Ordering::Relaxed) && !blobs_to_pin.is_empty() {
        let blob_conn = ctx
            .endpoint
            .connect(dial_addr, iroh_blobs::ALPN)
            .await
            .map_err(|e| NodeError::Transport(format!("dial blobs peer: {e}")))?;

        let now = unix_now();
        let safety_policy = crate::LocalSafetyPolicy::load_from_dir(ctx.data_dir);
        for (blob_hash, expected_len) in blobs_to_pin {
            // Client-side refusal guard: never fetch or co-seed a BLAKE3 hash refused locally
            // or via an opt-in Safety Labeler's `RefusedContent` list.
            if safety_policy.is_blob_refused(&blob_hash) {
                continue;
            }
            let iroh_hash = iroh_blobs::Hash::from_bytes(*blob_hash.as_bytes());
            let _temp_tag = ctx
                .blobs
                .tags()
                .temp_tag(HashAndFormat::raw(iroh_hash))
                .await
                .ok();
            let already_have = ctx
                .blobs
                .blobs()
                .has(iroh_hash)
                .await
                .map_err(|e| NodeError::Storage(format!("check blob presence: {e}")))?;
            if !already_have {
                ctx.blobs
                    .remote()
                    .execute_get(blob_conn.clone(), GetRequest::blob(iroh_hash))
                    .complete()
                    .await
                    .map_err(|e| NodeError::Transport(format!("fetch blob {blob_hash}: {e}")))?;
            }

            // Persist a named pin tag so iroh-blobs GC retains the auto-pinned blob.
            let tag_name = format!("autopin-{}", blob_hash.to_hex());
            ctx.blobs
                .tags()
                .set(tag_name, HashAndFormat::raw(iroh_hash))
                .await
                .map_err(|e| NodeError::Storage(format!("pin blob tag: {e}")))?;

            let actual_size = match ctx.blobs.blobs().status(iroh_hash).await {
                Ok(iroh_blobs::api::blobs::BlobStatus::Complete { size }) => size,
                _ => expected_len,
            };
            blobs_pinned += 1;

            let evicted = ctx.store.record_auto_pin_and_compute_evictions(
                &blob_hash,
                &channel,
                actual_size,
                now,
                ctx.auto_pin_budget_bytes.load(Ordering::Relaxed),
            )?;
            for ev in evicted {
                let ev_tag = format!("autopin-{}", ev.to_hex());
                let _ = ctx.blobs.tags().delete(ev_tag).await;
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
