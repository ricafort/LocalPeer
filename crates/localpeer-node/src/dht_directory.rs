//! Zero-server internet-wide creator & keyword directory on BitTorrent Mainline DHT (`BEP-44`).
//!
//! Why this module exists:
//! Users should never have to copy-paste 64-character hex `ChannelId`s to find creators or
//! videos across the internet. Using `pkarr 9.0` (BitTorrent Mainline DHT `BEP-44` + public
//! Pkarr relays), every public node deterministically maps human-friendly discovery slots
//! (`"global"`, `"handle:alice"`, `"topic:local-ai"`, `"word:5090"`) to a compact <=1,000-byte
//! signed pointer list holding up to 12 recently active `ChannelId`s.
//!
//! Security model:
//! Directory slots ONLY store 32-byte `ChannelId` pointers—never trusted content. Every viewer
//! dials each discovered `ChannelId` directly over `iroh 1.5` QUIC and verifies the creator's
//! own Ed25519 signature on `ChannelProfile` and `CreationManifest` before displaying anything.

use std::collections::HashSet;
use std::time::Duration;

use futures_util::future::join_all;
use localpeer_proto::ChannelId;
use pkarr::dns::Name;
use pkarr::dns::rdata::{RData, TXT};
use pkarr::{Client, Keypair, ResolvePolicy, SignedPacket, Timestamp};
use tracing::debug;

use crate::NodeError;
use crate::pkarr_dht::MAX_PKARR_BEP44_BYTES;

/// Maximum recently active `ChannelId`s packed into a single 1,000-byte BEP-44 slot packet.
/// 12 * 64 hex chars + commas + header = ~790 bytes, safely under the 1,000-byte DHT ceiling.
pub const MAX_SLOT_CHANNELS: usize = 12;

/// Maximum significant title keywords announced per published creation to keep DHT traffic light.
pub const MAX_TITLE_KEYWORDS: usize = 8;

const STOPWORDS: &[&str] = &[
    "to", "on", "in", "of", "at", "by", "an", "as", "is", "it", "or", "so", "my", "we", "be",
    "do", "go", "up", "no", "the", "and", "for", "with", "from", "this", "that", "your", "you",
    "are", "was", "were", "have", "has", "had", "not", "but", "all", "can", "how", "why", "what",
    "when", "where", "who", "into", "out", "new", "video", "part", "episode", "live", "full",
    "official",
];

/// Derives the deterministic Ed25519 bulletin keypair for a public discovery slot.
pub fn slot_keypair(slot: &str) -> Keypair {
    let normalized = slot.trim().to_ascii_lowercase();
    let hash = blake3::hash(format!("localpeer:v1:dht-slot:{normalized}").as_bytes());
    Keypair::from_secret_key(hash.as_bytes())
}

/// Extracts normalized, deduplicated search keywords (`>= 2` chars) from a title or search query.
pub fn extract_search_keywords(text: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw in text.split(|c: char| !c.is_ascii_alphanumeric()) {
        let tok = raw.to_ascii_lowercase();
        if tok.len() < 2 || STOPWORDS.contains(&tok.as_str()) {
            continue;
        }
        if seen.insert(tok.clone()) {
            out.push(tok);
            if out.len() >= MAX_TITLE_KEYWORDS {
                break;
            }
        }
    }
    out
}

/// Builds a compact `<= 1,000`-byte `pkarr::SignedPacket` listing up to `MAX_SLOT_CHANNELS`
/// deduplicated `ChannelId`s for `slot`.
pub fn encode_directory_packet(
    slot: &str,
    channels: &[ChannelId],
    min_timestamp: Option<Timestamp>,
) -> Result<SignedPacket, NodeError> {
    let keypair = slot_keypair(slot);
    let mut unique: Vec<String> = Vec::new();
    for ch in channels {
        let hex = ch.to_hex();
        if !unique.contains(&hex) {
            unique.push(hex);
            if unique.len() >= MAX_SLOT_CHANNELS {
                break;
            }
        }
    }

    let payload_str = format!("v=lpdir1;ids={}", unique.join(","));
    let mut txt = TXT::new();
    for chunk in payload_str.as_bytes().chunks(250) {
        let s = std::str::from_utf8(chunk)
            .map_err(|e| NodeError::Storage(format!("utf8 directory chunk: {e}")))?;
        txt.add_string(s)
            .map_err(|e| NodeError::Storage(format!("encode directory txt: {e}")))?;
    }

    let name = Name::new("_lp")
        .map_err(|e| NodeError::Storage(format!("directory dns name: {e}")))?;
    let mut ts = Timestamp::now();
    if let Some(floor) = min_timestamp
        && ts <= floor
    {
        ts = floor + 1;
    }

    let packet = SignedPacket::builder()
        .txt(name, txt, 300)
        .timestamp(ts)
        .sign(&keypair)
        .map_err(|e| NodeError::Storage(format!("sign directory packet: {e}")))?;

    let encoded_len = packet.encoded_packet().len();
    if encoded_len > MAX_PKARR_BEP44_BYTES {
        return Err(NodeError::Storage(format!(
            "directory packet exceeds BEP-44 1000-byte limit ({encoded_len} bytes)"
        )));
    }
    Ok(packet)
}

/// Parses `ChannelId`s out of a verified `pkarr::SignedPacket` directory slot.
pub fn parse_directory_packet(packet: &SignedPacket) -> Vec<ChannelId> {
    let mut out = Vec::new();
    for rr in packet.all_resource_records() {
        if let RData::TXT(txt) = &rr.rdata {
            let joined: String = txt.clone().try_into().unwrap_or_default();
            for part in joined.split(';') {
                if let Some(("ids", raw_ids)) = part.trim().split_once('=') {
                    for hex in raw_ids.split(',') {
                        if let Ok(ch) = ChannelId::from_hex(hex.trim())
                            && !out.contains(&ch)
                        {
                            out.push(ch);
                        }
                    }
                }
            }
        }
    }
    out
}

/// Computes a rotating 7-day sharded BEP-44 DHT slot for a `#topic` (`topic:<tag>:d<0..6>`).
///
/// Why daily-sharded topic slots:
/// A single BEP-44 packet holds at most 12 `ChannelId`s (1,000-byte DHT limit). Rotating
/// announcements across 7 daily shards increases active topic capacity 7x while keeping each
/// slot strictly under 1,000 bytes.
pub fn sharded_topic_slot(tag: &str, unix_secs: u64) -> String {
    let clean = tag.trim().trim_start_matches('#').to_ascii_lowercase();
    let day_bucket = (unix_secs / 86_400) % 7;
    format!("topic:{clean}:d{day_bucket}")
}

/// Computes the deterministic DHT lookup slots for a human-friendly search query and/or topic.
pub fn query_to_dht_slots(query: &str, topic: Option<&str>) -> Vec<String> {
    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let mut slots = Vec::new();
    let q = query.trim();

    if !q.is_empty() {
        if let Some(stripped) = q.strip_prefix('@') {
            // "@alice#vpd4" or "@alice" -> look up "handle:alice" directly.
            let slug = stripped
                .split('#')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            if slug.len() >= 2 {
                slots.push(format!("handle:{slug}"));
            }
        } else if let Some(stripped) = q.strip_prefix('#') {
            let tag = stripped.trim().to_ascii_lowercase();
            if !tag.is_empty() {
                slots.push(sharded_topic_slot(&tag, now_secs));
                slots.push(format!("topic:{tag}"));
            }
        } else {
            let words = extract_search_keywords(q);
            // Single-word queries like "alice" could be a creator handle OR a topic OR a video word.
            if words.len() == 1 {
                slots.push(format!("handle:{}", words[0]));
                slots.push(sharded_topic_slot(&words[0], now_secs));
                slots.push(format!("topic:{}", words[0]));
            }
            for w in words.into_iter().take(4) {
                slots.push(format!("word:{w}"));
            }
        }
    }

    if let Some(t) = topic {
        let clean = t.trim().trim_start_matches('#').to_ascii_lowercase();
        if !clean.is_empty() && clean != "all" {
            for slot in [sharded_topic_slot(&clean, now_secs), format!("topic:{clean}")] {
                if !slots.contains(&slot) {
                    slots.push(slot);
                }
            }
        }
    }

    if slots.is_empty() {
        slots.push("global".to_string());
    }
    slots
}

/// Live `pkarr 9.0` BitTorrent Mainline DHT directory client for zero-server global search.
pub struct DhtDirectory {
    client: Client,
}

impl DhtDirectory {
    /// Create a live DHT directory client backed by BitTorrent Mainline DHT + Pkarr relays.
    pub fn new() -> Result<Self, NodeError> {
        let client = Client::builder()
            .dht_request_timeout(Duration::from_secs(6))
            .relay_request_timeout(Duration::from_secs(6))
            .build()
            .map_err(|e| NodeError::Transport(format!("init pkarr DHT directory: {e}")))?;
        Ok(Self { client })
    }

    /// Read-merge-write `channel` into the top of `slot` on the public DHT.
    pub async fn announce_slot(&self, slot: &str, channel: ChannelId) -> Result<usize, NodeError> {
        let keypair = slot_keypair(slot);
        let pk = keypair.public_key();

        let (mut existing, min_ts) = match self
            .client
            .resolve(&pk, ResolvePolicy::NetworkOnly)
            .await
        {
            Ok(pkt) => (parse_directory_packet(&pkt), Some(pkt.timestamp())),
            Err(_) => (Vec::new(), None),
        };

        // Prepend our ChannelId so active online nodes stay at the front of the LRU list.
        existing.retain(|c| c != &channel);
        existing.insert(0, channel);
        existing.truncate(MAX_SLOT_CHANNELS);

        let packet = encode_directory_packet(slot, &existing, min_ts)?;
        self.client
            .publish(&packet)
            .await
            .map_err(|e| NodeError::Transport(format!("publish DHT slot '{slot}': {e}")))?;
        debug!(slot, count = existing.len(), "announced channel to DHT directory slot");
        Ok(existing.len())
    }

    /// Concurrently announce `channel` into multiple discovery slots (`global`, handle, topics, keywords).
    pub async fn announce_slots(&self, slots: Vec<String>, channel: ChannelId) {
        let mut unique = Vec::new();
        for s in slots {
            let norm = s.trim().to_ascii_lowercase();
            if !norm.is_empty() && !unique.contains(&norm) {
                unique.push(norm);
            }
        }
        let futs = unique
            .into_iter()
            .map(|slot| async move {
                let _ = self.announce_slot(&slot, channel).await;
            });
        join_all(futs).await;
    }

    /// Resolve a single discovery slot from the public DHT and return all listed `ChannelId`s.
    pub async fn lookup_slot(&self, slot: &str) -> Vec<ChannelId> {
        let pk = slot_keypair(slot).public_key();
        match self
            .client
            .resolve(&pk, ResolvePolicy::NetworkOnly)
            .await
        {
            Ok(pkt) => parse_directory_packet(&pkt),
            Err(_) => Vec::new(),
        }
    }

    /// Search human-friendly query/topic across the public DHT and return deduplicated `ChannelId`s.
    pub async fn search_channels(&self, query: &str, topic: Option<&str>) -> Vec<ChannelId> {
        let slots = query_to_dht_slots(query, topic);
        let results = join_all(slots.iter().map(|s| self.lookup_slot(s))).await;
        let mut merged = Vec::new();
        for batch in results {
            for ch in batch {
                if !merged.contains(&ch) {
                    merged.push(ch);
                }
            }
        }
        merged
    }
}
