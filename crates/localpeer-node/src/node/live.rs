//! Live streaming sessions, segment publishing, mesh seeder lookup, and SuperChat boosts.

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
    /// List currently tracked local and P2P-discovered live streams.
    pub fn live_streams(&self) -> Vec<LiveStreamSnapshot> {
        self.discovery.list_live_streams()
    }

    /// Return a lightweight read-only handle for observing active live streams and SSE segment
    /// events without holding ownership of `LocalPeerNode` (used by `localpeerd --public-web`).
    pub fn live_reader(&self) -> crate::discovery::LiveStreamReader {
        crate::discovery::LiveStreamReader::new(self.discovery.clone())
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
        let policy = self.load_safety_policy();
        if policy.is_blob_refused(&blob) || policy.is_channel_refused(&creator) {
            return Err(NodeError::Storage(format!(
                "live segment {} is blocked by your local safety refusal policy",
                blob.to_hex()
            )));
        }

        let local_ch = self.identity.channel_id();
        let is_subscribed = self.store.is_subscribed_sync(&creator).unwrap_or(false);
        let is_unsolicited_global_stranger = creator != local_ch
            && !is_subscribed
            && matches!(
                self.discovery.peer_source(&creator).as_deref(),
                Some("gossip" | "dht")
            );
        // `VULN-6` (*Christchurch Call* live amplification gate):
        // - Never pin `live-mesh-*` segments for unsolicited 0-trust global gossip/DHT strangers.
        // - Never broadcast `LiveSegmentSeeder` onto global public gossip unless watching our own
        //   stream or an explicitly subscribed creator.
        let allow_local_mesh_cache = !is_unsolicited_global_stranger;
        let allow_public_gossip_reseed = creator == local_ch || is_subscribed;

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

            if allow_local_mesh_cache {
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

        // Record local peer-tree state for non-stranger streams, and ONLY advertise on global
        // public gossip when subscribed or broadcasting our own stream.
        if allow_local_mesh_cache {
            self.discovery.record_live_segment_seeder(
                creator,
                stream_slug,
                blob,
                local_ch,
                Some(self.endpoint_addr()),
            );
        }
        if allow_public_gossip_reseed
            && !stream_slug.is_empty()
            && self.discovery.is_public_broadcast_enabled()
        {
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
            frame_phashes: vec![],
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
}
