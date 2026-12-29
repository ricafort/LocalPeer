//! Zero-server live P2P discovery over `iroh-gossip 0.103`, LAN mDNS, and Mainline DHT.
//!
//! Why this module exists:
//! Enables viewers to search and discover online LocalPeer creators across both LAN and
//! the public internet without any central search server or ban switch. Every message
//! exchanged on the global discovery mesh is a compact Ed25519 `SignedEnvelope` (~1-2 KB
//! of metadata, never video blob bytes), verified before entering the in-memory discovery
//! registry or the local `tantivy` search index.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use iroh::EndpointAddr;
use iroh_gossip::{GossipSender, TopicId};
use localpeer_proto::{
    BlobHash, ChannelId, ChannelProfile, CreationManifest, LiveSegmentAnnouncement, SignedEnvelope,
    format_handle,
};
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

/// Maximum wire size (256 KiB) accepted for a single discovery gossip broadcast message.
pub const MAX_DISCOVERY_GOSSIP_BYTES: usize = 256 * 1024;

/// Bounded in-memory discovery registry limits so a long-running node or gossip flood cannot
/// exhaust RAM (`W1-P2-1`).
const MAX_DISCOVERED_PEERS: usize = 2_048;
const MAX_REMOTE_CREATIONS: usize = 4_096;
const MAX_TRACKED_LIVE_STREAMS: usize = 256;
const MAX_SEGMENTS_PER_LIVE_STREAM: usize = 2_048;
const MAX_LIVE_SEGMENT_SEEDER_BLOBS: usize = 1_024;
const MAX_LIVE_STREAM_SEEDER_ENTRIES: usize = 256;
const MAX_SEEDERS_PER_LIVE_STREAM: usize = 256;

/// Deterministic global `iroh-gossip` topic shared by all public LocalPeer discovery nodes.
pub fn global_directory_topic_id() -> TopicId {
    let hash = blake3::hash(b"localpeer/discovery/global/v1\0");
    TopicId::from_bytes(*hash.as_bytes())
}

/// Normalize a hashtag or topic string into a canonical lowercase discovery shard key
/// (e.g., `"#Local-AI "` -> `"local-ai"`). Returns `None` if empty after normalization.
pub fn normalize_topic_tag(tag: &str) -> Option<String> {
    let cleaned: String = tag
        .trim()
        .trim_start_matches('#')
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(32)
        .collect();
    if cleaned.is_empty() || cleaned == "all" {
        None
    } else {
        Some(cleaned)
    }
}

/// Deterministic `iroh-gossip` topic for a normalized hashtag (e.g., `"local-ai"` -> `#local-ai`).
pub fn tag_topic_id(tag: &str) -> TopicId {
    let normalized = normalize_topic_tag(tag).unwrap_or_else(|| "general".to_string());
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"localpeer/discovery/topic/v1\0");
    hasher.update(normalized.as_bytes());
    TopicId::from_bytes(*hasher.finalize().as_bytes())
}

/// Signed metadata payload broadcast over the global LocalPeer discovery `iroh-gossip` mesh.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum DiscoveryGossipMessage {
    /// Creator's signed channel profile (handle, display name, bio).
    Profile(SignedEnvelope<ChannelProfile>),
    /// Creator's signed creation manifest (title, tags, description, BLAKE3 blob hash).
    Creation(SignedEnvelope<CreationManifest>),
    /// Creator's signed 2-second live segment announcement for real-time P2P live viewers.
    LiveSegment(SignedEnvelope<LiveSegmentAnnouncement>),
    /// Viewer peer-tree re-seeding advertisement: announces that `seeder` now caches and serves
    /// the BLAKE3-verified live segment `segment_blob` so downstream viewers can fetch from
    /// sibling viewers instead of saturating the broadcaster's home upload pipe.
    LiveSegmentSeeder {
        creator: ChannelId,
        stream_slug: String,
        segment_seq: u64,
        segment_blob: BlobHash,
        seeder: ChannelId,
    },
}

/// Live stream state tracked across local and P2P-discovered broadcasts.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LiveStreamSnapshot {
    /// Creator broadcasting this live stream.
    pub creator: ChannelId,
    /// Stable stream slug (also used for Live Chat comments & finalized VOD).
    pub stream_slug: String,
    /// Highest verified segment sequence number received so far.
    pub latest_seq: u64,
    /// Latest verified CMAF segment BLAKE3 hash.
    pub latest_blob: BlobHash,
    /// Number of verified segments received for this live stream.
    pub segment_count: usize,
    /// Whether the creator signaled `is_final: true`.
    pub ended: bool,
    /// Unix timestamp (seconds) of the most recent segment announcement.
    pub updated_at: u64,
}

/// Summary of an online or recently seen LocalPeer node discovered on LAN or the internet.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DiscoveredPeer {
    /// Permanent Ed25519 identity of the discovered peer.
    pub channel_id: ChannelId,
    /// Formatted deterministic `@slug#tag` handle if a signed profile was received.
    pub handle: Option<String>,
    /// Creator display name if a signed profile was received.
    pub display_name: Option<String>,
    /// Optional creator avatar blob hash from their signed `ChannelProfile`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar_blob: Option<BlobHash>,
    /// Discovery mechanism (`"lan-mdns"`, `"gossip"`, `"dht"`, `"bootstrap"`).
    pub source: String,
    /// Whether the peer is currently connected / active in the mesh.
    pub online: bool,
    /// Unix timestamp (seconds) when the peer was last seen.
    pub last_seen_unix: u64,
    /// Cached direct `EndpointAddr` when known (speeds up LAN/direct QUIC dialing).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub addr: Option<EndpointAddr>,
    /// Highest verified `ChannelProfile.seq` ingested for this peer (prevents profile rollback).
    #[serde(default)]
    pub profile_seq: u64,
}

/// Result returned when explicitly resolving and syncing metadata from a remote peer.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DiscoveredPeerSummary {
    /// Permanent Ed25519 identity of the resolved peer.
    pub channel_id: ChannelId,
    /// Formatted handle if the peer published a signed `ChannelProfile`.
    pub handle: Option<String>,
    /// Number of verified creation manifests discovered from the peer.
    pub creations_discovered: usize,
}

/// Live push notification emitted whenever discovery learns about a new peer or creation.
#[derive(Clone, Debug)]
pub enum DiscoveryNotification {
    /// A new or updated verified remote `CreationManifest` was discovered on the P2P network.
    CreationDiscovered(Box<SignedEnvelope<CreationManifest>>),
    /// A peer came online, updated its profile, or went offline.
    PeerUpdated(Box<DiscoveredPeer>),
    /// A verified live stream segment announcement arrived over `iroh-gossip`.
    LiveSegmentReceived(Box<SignedEnvelope<LiveSegmentAnnouncement>>),
}

struct TrackedLiveStream {
    creator: ChannelId,
    stream_slug: String,
    segments: BTreeMap<u64, BlobHash>,
    ended: bool,
    updated_at: u64,
}

/// Thread-safe registry of P2P-discovered peers and remote creation metadata.
pub(crate) struct NetworkDiscoveryState {
    local_channel: ChannelId,
    public_broadcast: AtomicBool,
    /// Explicitly subscribed or pinned channels protected from public gossip/DHT LRU eviction.
    protected_channels: RwLock<HashSet<ChannelId>>,
    peers: RwLock<HashMap<ChannelId, DiscoveredPeer>>,
    remote_creations: RwLock<HashMap<(ChannelId, String), SignedEnvelope<CreationManifest>>>,
    live_streams: RwLock<HashMap<(ChannelId, String), TrackedLiveStream>>,
    /// Peer-tree live segment re-seeders (`segment_blob -> sibling viewer ChannelIds`, capped at 32).
    live_segment_seeders: RwLock<HashMap<BlobHash, Vec<ChannelId>>>,
    /// Unique sibling peers actively re-seeding a live stream `(creator, stream_slug)`.
    live_stream_seeders: RwLock<HashMap<(ChannelId, String), HashSet<ChannelId>>>,
    gossip_sender: tokio::sync::RwLock<Option<GossipSender>>,
    /// Per-hashtag sharded `iroh-gossip` senders (`"local-ai"` -> `GossipSender`).
    /// Sharding discovery by `#topic` prevents a single global gossip room from becoming noisy
    /// as the network scales past tens of thousands of online nodes.
    topic_senders: tokio::sync::RwLock<HashMap<String, GossipSender>>,
    events_tx: broadcast::Sender<DiscoveryNotification>,
}

impl NetworkDiscoveryState {
    pub(crate) fn new(local_channel: ChannelId, public_discovery: bool) -> Arc<Self> {
        let (events_tx, _) = broadcast::channel(256);
        Arc::new(Self {
            local_channel,
            public_broadcast: AtomicBool::new(public_discovery),
            protected_channels: RwLock::new(HashSet::new()),
            peers: RwLock::new(HashMap::new()),
            remote_creations: RwLock::new(HashMap::new()),
            live_streams: RwLock::new(HashMap::new()),
            live_segment_seeders: RwLock::new(HashMap::new()),
            live_stream_seeders: RwLock::new(HashMap::new()),
            gossip_sender: tokio::sync::RwLock::new(None),
            topic_senders: tokio::sync::RwLock::new(HashMap::new()),
            events_tx,
        })
    }

    pub(crate) fn is_public_broadcast_enabled(&self) -> bool {
        self.public_broadcast.load(Ordering::Relaxed)
    }

    pub(crate) fn set_public_broadcast(&self, enabled: bool) {
        self.public_broadcast.store(enabled, Ordering::Relaxed);
    }

    pub(crate) async fn set_gossip_sender(&self, sender: GossipSender) {
        *self.gossip_sender.write().await = Some(sender);
    }

    pub(crate) async fn gossip_sender(&self) -> Option<GossipSender> {
        self.gossip_sender.read().await.clone()
    }

    pub(crate) async fn set_topic_sender(&self, tag: String, sender: GossipSender) {
        self.topic_senders.write().await.insert(tag, sender);
    }

    pub(crate) async fn topic_sender(&self, tag: &str) -> Option<GossipSender> {
        self.topic_senders.read().await.get(tag).cloned()
    }

    pub(crate) async fn subscribed_topics(&self) -> Vec<String> {
        let mut keys: Vec<String> = self.topic_senders.read().await.keys().cloned().collect();
        keys.sort();
        keys
    }

    pub(crate) fn subscribe_events(&self) -> broadcast::Receiver<DiscoveryNotification> {
        self.events_tx.subscribe()
    }

    /// Seed the full set of subscribed/protected channels so million-peer gossip floods cannot evict them.
    pub(crate) fn set_protected_channels(&self, channels: impl IntoIterator<Item = ChannelId>) {
        let mut guard = self
            .protected_channels
            .write()
            .unwrap_or_else(|e| e.into_inner());
        guard.clear();
        for ch in channels {
            if ch != self.local_channel {
                guard.insert(ch);
            }
        }
    }

    /// Add or remove a single channel from eviction protection (called on subscribe / unsubscribe).
    pub(crate) fn set_channel_protected(&self, channel: ChannelId, protected: bool) {
        if channel == self.local_channel {
            return;
        }
        let mut guard = self
            .protected_channels
            .write()
            .unwrap_or_else(|e| e.into_inner());
        if protected {
            guard.insert(channel);
        } else {
            guard.remove(&channel);
        }
    }

    fn is_protected(&self, channel: &ChannelId) -> bool {
        self.protected_channels
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .contains(channel)
    }

    /// Record or update a discovered peer (ignores self).
    ///
    /// Why trust-weighted eviction (`v0.7.3` million-peer scaling):
    /// In an open P2P network with millions of peers, unsolicited `"gossip"` and `"dht"` chatter
    /// must never evict subscribed creators, LAN (`"lan-mdns"`) teammates, or joined `#topic` peers,
    /// nor downgrade a peer's recorded discovery `source` to a lower-trust tier.
    pub(crate) fn upsert_peer(
        &self,
        channel_id: ChannelId,
        source: &str,
        online: bool,
        addr: Option<EndpointAddr>,
    ) {
        if channel_id == self.local_channel {
            return;
        }
        let now = unix_now();
        let incoming_protected = self.is_protected(&channel_id);
        let incoming_tier = discovery_source_tier(source);
        let protected_snapshot = self
            .protected_channels
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();

        let maybe_updated = {
            let mut guard = self.peers.write().unwrap_or_else(|e| e.into_inner());
            if !guard.contains_key(&channel_id) && guard.len() >= MAX_DISCOVERED_PEERS {
                // Evict lowest trust tier & offline/stalest peer first; drop incoming peer if
                // the table is already saturated purely by strictly higher-trust peers.
                let victim = guard
                    .iter()
                    .min_by_key(|(id, p)| {
                        (
                            protected_snapshot.contains(id),
                            discovery_source_tier(&p.source),
                            p.online,
                            p.last_seen_unix,
                        )
                    })
                    .map(|(k, p)| {
                        (
                            *k,
                            protected_snapshot.contains(k),
                            discovery_source_tier(&p.source),
                        )
                    });
                match victim {
                    Some((evict_id, vic_prot, vic_tier))
                        if (incoming_protected, incoming_tier) >= (vic_prot, vic_tier) =>
                    {
                        guard.remove(&evict_id);
                    }
                    _ => return,
                }
            }
            let entry = guard.entry(channel_id).or_insert_with(|| DiscoveredPeer {
                channel_id,
                handle: None,
                display_name: None,
                avatar_blob: None,
                source: source.to_string(),
                online,
                last_seen_unix: now,
                addr: addr.clone(),
                profile_seq: 0,
            });
            entry.online = online;
            entry.last_seen_unix = now;
            if incoming_tier >= discovery_source_tier(&entry.source) {
                entry.source = source.to_string();
            }
            if addr.is_some() {
                entry.addr = addr;
            }
            Some(entry.clone())
        };
        if let Some(updated) = maybe_updated {
            let _ = self
                .events_tx
                .send(DiscoveryNotification::PeerUpdated(Box::new(updated)));
        }
    }

    /// Mark a previously seen peer offline (e.g., on `NeighborDown` or mDNS expiry).
    pub(crate) fn mark_peer_offline(&self, channel_id: &ChannelId) {
        let maybe_updated = {
            let mut guard = self.peers.write().unwrap_or_else(|e| e.into_inner());
            guard.get_mut(channel_id).map(|p| {
                p.online = false;
                p.clone()
            })
        };
        if let Some(updated) = maybe_updated {
            let _ = self
                .events_tx
                .send(DiscoveryNotification::PeerUpdated(Box::new(updated)));
        }
    }

    /// Verify and ingest a remote `ChannelProfile`, enriching the peer directory entry.
    /// Rejects older/replayed profile revisions (`env.payload.seq <= existing.profile_seq`).
    pub(crate) fn ingest_profile(
        &self,
        env: SignedEnvelope<ChannelProfile>,
        source: &str,
    ) -> bool {
        if env.author == self.local_channel || env.verify().is_err() {
            return false;
        }
        let handle = format_handle(&env.payload.slug, &env.author).ok();
        let display_name = Some(env.payload.display_name.clone());
        let avatar_blob = env.payload.avatar_blob;
        let incoming_seq = env.payload.seq;
        let now = unix_now();
        let incoming_protected = self.is_protected(&env.author);
        let incoming_tier = discovery_source_tier(source);
        let protected_snapshot = self
            .protected_channels
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let maybe_updated = {
            let mut guard = self.peers.write().unwrap_or_else(|e| e.into_inner());
            if let Some(existing) = guard.get(&env.author)
                && existing.profile_seq > 0
                && incoming_seq <= existing.profile_seq
            {
                return false;
            }
            if !guard.contains_key(&env.author) && guard.len() >= MAX_DISCOVERED_PEERS {
                let victim = guard
                    .iter()
                    .min_by_key(|(id, p)| {
                        (
                            protected_snapshot.contains(id),
                            discovery_source_tier(&p.source),
                            p.online,
                            p.last_seen_unix,
                        )
                    })
                    .map(|(k, p)| {
                        (
                            *k,
                            protected_snapshot.contains(k),
                            discovery_source_tier(&p.source),
                        )
                    });
                match victim {
                    Some((evict_id, vic_prot, vic_tier))
                        if (incoming_protected, incoming_tier) >= (vic_prot, vic_tier) =>
                    {
                        guard.remove(&evict_id);
                    }
                    _ => return false,
                }
            }
            let entry = guard.entry(env.author).or_insert_with(|| DiscoveredPeer {
                channel_id: env.author,
                handle: handle.clone(),
                display_name: display_name.clone(),
                avatar_blob,
                source: source.to_string(),
                online: true,
                last_seen_unix: now,
                addr: None,
                profile_seq: incoming_seq,
            });
            entry.handle = handle;
            entry.display_name = display_name;
            if avatar_blob.is_some() {
                entry.avatar_blob = avatar_blob;
            }
            if incoming_tier >= discovery_source_tier(&entry.source) {
                entry.source = source.to_string();
            }
            entry.profile_seq = incoming_seq;
            entry.online = true;
            entry.last_seen_unix = now;
            Some(entry.clone())
        };
        if let Some(updated) = maybe_updated {
            let _ = self
                .events_tx
                .send(DiscoveryNotification::PeerUpdated(Box::new(updated)));
        }
        true
    }

    /// Verify and ingest a remote `CreationManifest` without downloading its media blobs yet.
    ///
    /// Returns `true` if the manifest was newly added or updated to a newer revision.
    pub(crate) fn ingest_creation(
        &self,
        env: SignedEnvelope<CreationManifest>,
        source: &str,
    ) -> bool {
        if env.author == self.local_channel || env.verify().is_err() {
            return false;
        }
        self.upsert_peer(env.author, source, true, None);
        let key = (env.author, env.payload.slug.clone());
        let incoming_protected = self.is_protected(&env.author);
        let incoming_tier = self
            .peer_source(&env.author)
            .map(|s| discovery_source_tier(&s))
            .unwrap_or_else(|| discovery_source_tier(source));
        let protected_snapshot = self
            .protected_channels
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let peer_tiers: HashMap<ChannelId, u8> = self
            .peers
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(id, p)| (*id, discovery_source_tier(&p.source)))
            .collect();

        let changed = {
            let mut guard = self
                .remote_creations
                .write()
                .unwrap_or_else(|e| e.into_inner());
            match guard.get(&key) {
                Some(existing) if existing.payload.updated_at >= env.payload.updated_at => false,
                _ => {
                    if !guard.contains_key(&key) && guard.len() >= MAX_REMOTE_CREATIONS {
                        let victim = guard
                            .iter()
                            .min_by_key(|((ch, _), c)| {
                                (
                                    protected_snapshot.contains(ch),
                                    peer_tiers.get(ch).copied().unwrap_or(1),
                                    c.payload.published_at,
                                )
                            })
                            .map(|(k, _)| {
                                let prot = protected_snapshot.contains(&k.0);
                                let tier = peer_tiers.get(&k.0).copied().unwrap_or(1);
                                (k.clone(), prot, tier)
                            });
                        match victim {
                            Some((evict_key, vic_prot, vic_tier))
                                if (incoming_protected, incoming_tier) >= (vic_prot, vic_tier) =>
                            {
                                guard.remove(&evict_key);
                            }
                            _ => return false,
                        }
                    }
                    guard.insert(key, env.clone());
                    true
                }
            }
        };
        if changed {
            let _ = self
                .events_tx
                .send(DiscoveryNotification::CreationDiscovered(Box::new(env)));
        }
        changed
    }

    pub(crate) fn list_peers(&self) -> Vec<DiscoveredPeer> {
        let protected_snapshot = self
            .protected_channels
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let mut list: Vec<DiscoveredPeer> = self
            .peers
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .cloned()
            .collect();
        list.sort_by(|a, b| {
            b.online
                .cmp(&a.online)
                .then_with(|| {
                    protected_snapshot
                        .contains(&b.channel_id)
                        .cmp(&protected_snapshot.contains(&a.channel_id))
                })
                .then_with(|| {
                    discovery_source_tier(&b.source).cmp(&discovery_source_tier(&a.source))
                })
                .then_with(|| b.last_seen_unix.cmp(&a.last_seen_unix))
        });
        list
    }

    pub(crate) fn list_creations(&self) -> Vec<SignedEnvelope<CreationManifest>> {
        let mut list: Vec<SignedEnvelope<CreationManifest>> = self
            .remote_creations
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .cloned()
            .collect();
        list.sort_by_key(|c| std::cmp::Reverse(c.payload.published_at));
        list
    }

    /// Verify and record a signed `LiveSegmentAnnouncement` (from local broadcast OR remote gossip).
    pub(crate) fn ingest_live_segment(
        &self,
        env: SignedEnvelope<LiveSegmentAnnouncement>,
        source: &str,
    ) -> bool {
        if env.verify().is_err() {
            return false;
        }
        if env.author != self.local_channel {
            self.upsert_peer(env.author, source, true, None);
        }
        let key = (env.author, env.payload.stream_slug.clone());
        let now = unix_now();
        {
            let mut guard = self
                .live_streams
                .write()
                .unwrap_or_else(|e| e.into_inner());
            if !guard.contains_key(&key) && guard.len() >= MAX_TRACKED_LIVE_STREAMS {
                // Evict ended streams first, then stalest `updated_at`.
                if let Some(evict_key) = guard
                    .iter()
                    .min_by_key(|(_, s)| (!s.ended, s.updated_at))
                    .map(|(k, _)| k.clone())
                {
                    guard.remove(&evict_key);
                }
            }
            let entry = guard.entry(key).or_insert_with(|| TrackedLiveStream {
                creator: env.author,
                stream_slug: env.payload.stream_slug.clone(),
                segments: BTreeMap::new(),
                ended: false,
                updated_at: now,
            });
            entry
                .segments
                .insert(env.payload.segment_seq, env.payload.segment_blob);
            while entry.segments.len() > MAX_SEGMENTS_PER_LIVE_STREAM {
                let _ = entry.segments.pop_first();
            }
            if env.payload.is_final {
                entry.ended = true;
            }
            entry.updated_at = now;
        }
        let _ = self
            .events_tx
            .send(DiscoveryNotification::LiveSegmentReceived(Box::new(env)));
        true
    }

    /// List currently tracked live streams (active first, then recently ended).
    pub(crate) fn list_live_streams(&self) -> Vec<LiveStreamSnapshot> {
        let guard = self
            .live_streams
            .read()
            .unwrap_or_else(|e| e.into_inner());
        let mut out: Vec<LiveStreamSnapshot> = guard
            .values()
            .filter_map(|s| {
                let (&latest_seq, &latest_blob) = s.segments.iter().next_back()?;
                Some(LiveStreamSnapshot {
                    creator: s.creator,
                    stream_slug: s.stream_slug.clone(),
                    latest_seq,
                    latest_blob,
                    segment_count: s.segments.len(),
                    ended: s.ended,
                    updated_at: s.updated_at,
                })
            })
            .collect();
        out.sort_by(|a, b| {
            a.ended
                .cmp(&b.ended)
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        });
        out
    }

    /// Return the ordered `(segment_seq, BlobHash)` list and `ended` flag for a tracked live stream.
    pub(crate) fn live_stream_segments(
        &self,
        creator: &ChannelId,
        stream_slug: &str,
    ) -> Option<(Vec<(u64, BlobHash)>, bool)> {
        let guard = self
            .live_streams
            .read()
            .unwrap_or_else(|e| e.into_inner());
        guard
            .get(&(*creator, stream_slug.to_string()))
            .map(|s| (s.segments.iter().map(|(&k, &v)| (k, v)).collect(), s.ended))
    }

    /// Record a sibling viewer node that now caches and re-seeds a verified live segment blob.
    pub(crate) fn record_live_segment_seeder(
        &self,
        creator: ChannelId,
        stream_slug: &str,
        segment_blob: BlobHash,
        seeder: ChannelId,
        seeder_addr: Option<EndpointAddr>,
    ) {
        if seeder != self.local_channel {
            self.upsert_peer(seeder, "live-mesh", true, seeder_addr);
        }
        {
            let mut guard = self
                .live_segment_seeders
                .write()
                .unwrap_or_else(|e| e.into_inner());
            if !guard.contains_key(&segment_blob)
                && guard.len() >= MAX_LIVE_SEGMENT_SEEDER_BLOBS
                && let Some(evict_blob) = guard.keys().next().copied()
            {
                guard.remove(&evict_blob);
            }
            let list = guard.entry(segment_blob).or_default();
            if !list.contains(&seeder) {
                if list.len() >= 32 {
                    list.remove(0);
                }
                list.push(seeder);
            }
        }
        {
            let mut guard = self
                .live_stream_seeders
                .write()
                .unwrap_or_else(|e| e.into_inner());
            let stream_key = (creator, stream_slug.to_string());
            if !guard.contains_key(&stream_key)
                && guard.len() >= MAX_LIVE_STREAM_SEEDER_ENTRIES
                && let Some(evict_key) = guard.keys().next().cloned()
            {
                guard.remove(&evict_key);
            }
            let set = guard.entry(stream_key).or_default();
            if set.len() < MAX_SEEDERS_PER_LIVE_STREAM {
                set.insert(seeder);
            }
        }
    }

    /// Return known sibling peer re-seeders for a live segment blob (excluding this node).
    pub(crate) fn live_segment_seeders(&self, segment_blob: &BlobHash) -> Vec<ChannelId> {
        let guard = self
            .live_segment_seeders
            .read()
            .unwrap_or_else(|e| e.into_inner());
        guard
            .get(segment_blob)
            .map(|list| {
                list.iter()
                    .copied()
                    .filter(|ch| *ch != self.local_channel)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Number of unique peers currently re-seeding segments for `(creator, stream_slug)`.
    pub(crate) fn live_stream_seeder_count(&self, creator: &ChannelId, stream_slug: &str) -> usize {
        let guard = self
            .live_stream_seeders
            .read()
            .unwrap_or_else(|e| e.into_inner());
        guard
            .get(&(*creator, stream_slug.to_string()))
            .map(HashSet::len)
            .unwrap_or(0)
    }

    pub(crate) fn known_peer_addr(&self, channel: &ChannelId) -> Option<EndpointAddr> {
        self.peers
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(channel)
            .and_then(|p| p.addr.clone())
    }

    /// Returns the discovery source recorded for `channel` (e.g. `"lan-mdns"`, `"gossip"`, `"dht"`).
    pub(crate) fn peer_source(&self, channel: &ChannelId) -> Option<String> {
        self.peers
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(channel)
            .map(|p| p.source.clone())
    }

    /// Scrub any in-memory remote creation manifests or live stream segment announcements
    /// referencing a refused `BlobHash` so purged content disappears from feeds immediately.
    pub(crate) fn purge_creations_referencing_blob(&self, blob: &BlobHash) -> usize {
        let mut removed = 0usize;
        {
            let mut guard = self
                .remote_creations
                .write()
                .unwrap_or_else(|e| e.into_inner());
            let before = guard.len();
            guard.retain(|_, env| {
                let m = &env.payload;
                let matches = m.thumbnail_blob.as_ref() == Some(blob)
                    || m.renditions.iter().any(|r| &r.blob == blob)
                    || m.captions.iter().any(|c| &c.vtt_blob == blob);
                !matches
            });
            removed += before.saturating_sub(guard.len());
        }
        {
            let mut guard = self
                .live_segment_seeders
                .write()
                .unwrap_or_else(|e| e.into_inner());
            guard.remove(blob);
        }
        {
            let mut guard = self
                .live_streams
                .write()
                .unwrap_or_else(|e| e.into_inner());
            for stream in guard.values_mut() {
                stream.segments.retain(|_, seg_blob| seg_blob != blob);
            }
            guard.retain(|_, stream| !stream.segments.is_empty());
        }
        removed
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Lightweight read-only handle over `NetworkDiscoveryState` for observing active live streams
/// and real-time `LiveSegmentReceived` events without holding ownership of `LocalPeerNode`.
#[derive(Clone)]
pub struct LiveStreamReader {
    discovery: Arc<NetworkDiscoveryState>,
}

impl LiveStreamReader {
    pub(crate) fn new(discovery: Arc<NetworkDiscoveryState>) -> Self {
        Self { discovery }
    }

    /// Snapshot all currently tracked live streams (local and P2P-discovered).
    pub fn list_live_streams(&self) -> Vec<LiveStreamSnapshot> {
        self.discovery.list_live_streams()
    }

    /// Return ordered `(segment_seq, BlobHash)` pairs and `ended` flag for `(creator, stream_slug)`.
    pub fn live_stream_segments(
        &self,
        creator: &ChannelId,
        stream_slug: &str,
    ) -> Option<(Vec<(u64, BlobHash)>, bool)> {
        self.discovery.live_stream_segments(creator, stream_slug)
    }

    /// Subscribe to real-time `DiscoveryNotification` events (including `LiveSegmentReceived`).
    pub fn subscribe_events(&self) -> broadcast::Receiver<DiscoveryNotification> {
        self.discovery.events_tx.subscribe()
    }
}

/// Monotonic trust/locality tier for peer discovery mechanisms (`v0.7.3` million-peer scaling).
///
/// Higher tiers (`4` = subscribed / bootstrap / direct; `3` = LAN mDNS; `2` = joined `#topic` shard)
/// are protected from being overwritten or evicted by Tier `1` unsolicited global `"gossip"`/`"dht"` floods.
pub fn discovery_source_tier(source: &str) -> u8 {
    match source {
        "subscribe" | "subscription" | "bootstrap" | "direct" => 4,
        "lan-mdns" => 3,
        s if s == "topic" || s.starts_with("topic:") => 2,
        _ => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use localpeer_proto::{LicenseKind, MediaKind, SigningIdentity};

    fn dummy_manifest(slug: &str, published_at: u64) -> CreationManifest {
        CreationManifest {
            slug: slug.to_string(),
            kind: MediaKind::Video,
            title: format!("Video {slug}"),
            description_md: String::new(),
            published_at,
            updated_at: published_at,
            duration_ms: Some(10_000),
            renditions: vec![],
            thumbnail_blob: None,
            captions: vec![],
            chapters: vec![],
            tags: vec!["rust".to_string()],
            license: LicenseKind::AllRightsReserved,
            provenance_phash: None,
            frame_phashes: vec![],
            remixed_from: vec![],
            member_tier_key_id: None,
            youtube_mirror_video_id: None,
        }
    }

    #[test]
    fn trust_weighted_eviction_protects_subscribed_lan_and_topic_peers_from_gossip_flood() {
        let self_id = SigningIdentity::from_seed([1u8; 32]).channel_id();
        let state = NetworkDiscoveryState::new(self_id, true);

        let sub_peer = SigningIdentity::from_seed([2u8; 32]).channel_id();
        let lan_peer = SigningIdentity::from_seed([3u8; 32]).channel_id();
        let topic_peer = SigningIdentity::from_seed([4u8; 32]).channel_id();

        state.set_channel_protected(sub_peer, true);
        state.upsert_peer(sub_peer, "subscribe", false, None);
        state.upsert_peer(lan_peer, "lan-mdns", false, None);
        state.upsert_peer(topic_peer, "topic:rust", false, None);

        // Subsequent public gossip/DHT messages must NEVER downgrade a higher-trust discovery source.
        state.upsert_peer(sub_peer, "gossip", true, None);
        state.upsert_peer(lan_peer, "dht", true, None);
        assert_eq!(state.peer_source(&sub_peer).as_deref(), Some("subscribe"));
        assert_eq!(state.peer_source(&lan_peer).as_deref(), Some("lan-mdns"));

        // Mark trusted peers offline and flood 3,000 online global-gossip strangers (exceeding MAX_DISCOVERED_PEERS = 2,048).
        state.mark_peer_offline(&sub_peer);
        state.mark_peer_offline(&lan_peer);
        state.mark_peer_offline(&topic_peer);

        for i in 0..3_000u32 {
            let mut seed = [0u8; 32];
            seed[0..4].copy_from_slice(&(i + 100).to_le_bytes());
            let stranger = SigningIdentity::from_seed(seed).channel_id();
            state.upsert_peer(stranger, "gossip", true, None);
        }

        let peers = state.list_peers();
        assert_eq!(peers.len(), MAX_DISCOVERED_PEERS);
        assert!(peers.iter().any(|p| p.channel_id == sub_peer));
        assert!(peers.iter().any(|p| p.channel_id == lan_peer));
        assert!(peers.iter().any(|p| p.channel_id == topic_peer));
    }

    #[test]
    fn creation_eviction_protects_subscribed_and_lan_catalogs_against_newer_gossip_spam() {
        let self_id = SigningIdentity::from_seed([9u8; 32]).channel_id();
        let state = NetworkDiscoveryState::new(self_id, true);

        let sub_author = SigningIdentity::from_seed([10u8; 32]);
        let lan_author = SigningIdentity::from_seed([11u8; 32]);
        state.set_channel_protected(sub_author.channel_id(), true);
        state.upsert_peer(sub_author.channel_id(), "subscribe", true, None);
        state.upsert_peer(lan_author.channel_id(), "lan-mdns", true, None);

        let old_sub_video =
            SignedEnvelope::sign(&sub_author, 1_000, dummy_manifest("sub-ep1", 1_000)).unwrap();
        let old_lan_video =
            SignedEnvelope::sign(&lan_author, 1_001, dummy_manifest("lan-ep1", 1_001)).unwrap();
        assert!(state.ingest_creation(old_sub_video, "gossip"));
        assert!(state.ingest_creation(old_lan_video, "gossip"));

        // Flood MAX_REMOTE_CREATIONS + 400 brand-new creations from an unsubscribed gossip burner key.
        let spam_author = SigningIdentity::from_seed([99u8; 32]);
        for i in 0..(MAX_REMOTE_CREATIONS + 400) {
            let ts = 2_000_000 + i as u64;
            let env = SignedEnvelope::sign(
                &spam_author,
                ts,
                dummy_manifest(&format!("spam-{i}"), ts),
            )
            .unwrap();
            state.ingest_creation(env, "gossip");
        }

        let creations = state.list_creations();
        assert_eq!(creations.len(), MAX_REMOTE_CREATIONS);
        assert!(
            creations
                .iter()
                .any(|c| c.author == sub_author.channel_id() && c.payload.slug == "sub-ep1")
        );
        assert!(
            creations
                .iter()
                .any(|c| c.author == lan_author.channel_id() && c.payload.slug == "lan-ep1")
        );
    }
}
