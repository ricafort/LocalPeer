//! Persistence & Web-of-Trust graph helpers for signed `CuratedLinkEntry` endorsements and
//! swarm-seeded `SearchPackManifest` offline `tantivy` Knowledge Packs (`v0.6.0`).
//!
//! Why stored locally as verified Ed25519 envelopes:
//! Every link endorsement and Knowledge Pack manifest is cryptographically verified on write
//! AND on load. No central search index server or residential web crawler ever exists.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use localpeer_proto::{
    ChannelId, CuratedLinkEntry, SearchPackManifest, SignedEnvelope, WotTrustTier,
    canonicalize_curated_url, curated_link_id,
};

use crate::NodeError;

/// Filename inside `<data_dir>` storing verified `SignedEnvelope<CuratedLinkEntry>` records.
pub const CURATED_LINKS_FILENAME: &str = "curated_links.json";

/// Filename inside `<data_dir>` storing verified `SignedEnvelope<SearchPackManifest>` records.
pub const SEARCH_PACKS_FILENAME: &str = "search_packs.json";

/// Subdirectory inside `<data_dir>` holding verified Knowledge Pack `.zip` archives & read-only mounts.
pub const SEARCH_PACKS_DIR: &str = "search_packs";

/// Loads all signature-verified `CuratedLinkEntry` envelopes from `<data_dir>/curated_links.json`,
/// re-validating URL canonicalization and `link_id` integrity on load.
pub fn load_curated_links(data_dir: &Path) -> Vec<SignedEnvelope<CuratedLinkEntry>> {
    let path = data_dir.join(CURATED_LINKS_FILENAME);
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut links: Vec<SignedEnvelope<CuratedLinkEntry>> =
        serde_json::from_str(&raw).unwrap_or_default();
    links.retain(|env| {
        env.verify().is_ok()
            && canonicalize_curated_url(&env.payload.url)
                .is_ok_and(|canonical| env.payload.link_id == curated_link_id(&canonical))
    });
    links
}

/// Atomically persists `CuratedLinkEntry` envelopes into `<data_dir>/curated_links.json`.
pub fn save_curated_links(
    data_dir: &Path,
    links: &[SignedEnvelope<CuratedLinkEntry>],
) -> Result<(), NodeError> {
    let path = data_dir.join(CURATED_LINKS_FILENAME);
    let raw = serde_json::to_string_pretty(links)
        .map_err(|e| NodeError::Storage(format!("serialize curated_links.json: {e}")))?;
    crate::atomic_write_file(&path, raw.as_bytes(), false)
}

/// Merges a verified `CuratedLinkEntry` by `(author, link_id)` keeping the highest `seq`.
///
/// Why we re-check `canonicalize_curated_url` and `curated_link_id`:
/// Untrusted remote peers could sign a `CuratedLinkEntry` carrying a `javascript:` URL or a
/// spoofed `link_id` that collides with a legitimate URL's endorsement slot.
pub fn upsert_curated_link(
    links: &mut Vec<SignedEnvelope<CuratedLinkEntry>>,
    incoming: SignedEnvelope<CuratedLinkEntry>,
) -> Result<bool, NodeError> {
    incoming.verify()?;
    let canonical = canonicalize_curated_url(&incoming.payload.url)?;
    if incoming.payload.link_id != curated_link_id(&canonical) {
        return Err(NodeError::Storage(
            "CuratedLinkEntry link_id does not match canonical URL hash".into(),
        ));
    }
    if let Some(pos) = links.iter().position(|e| {
        e.author == incoming.author && e.payload.link_id == incoming.payload.link_id
    }) {
        if incoming.payload.seq > links[pos].payload.seq {
            links[pos] = incoming;
            return Ok(true);
        }
        return Ok(false);
    }
    links.push(incoming);
    Ok(true)
}

/// Loads all signature-verified `SearchPackManifest` envelopes from `<data_dir>/search_packs.json`.
pub fn load_search_packs(data_dir: &Path) -> Vec<SignedEnvelope<SearchPackManifest>> {
    let path = data_dir.join(SEARCH_PACKS_FILENAME);
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut packs: Vec<SignedEnvelope<SearchPackManifest>> =
        serde_json::from_str(&raw).unwrap_or_default();
    packs.retain(|env| env.verify().is_ok());
    packs
}

/// Atomically persists `SearchPackManifest` envelopes into `<data_dir>/search_packs.json`.
pub fn save_search_packs(
    data_dir: &Path,
    packs: &[SignedEnvelope<SearchPackManifest>],
) -> Result<(), NodeError> {
    let path = data_dir.join(SEARCH_PACKS_FILENAME);
    let raw = serde_json::to_string_pretty(packs)
        .map_err(|e| NodeError::Storage(format!("serialize search_packs.json: {e}")))?;
    crate::atomic_write_file(&path, raw.as_bytes(), false)
}

/// Merges a verified `SearchPackManifest` by `(author, pack_slug)` keeping the newest `published_at`.
pub fn upsert_search_pack(
    packs: &mut Vec<SignedEnvelope<SearchPackManifest>>,
    incoming: SignedEnvelope<SearchPackManifest>,
) -> Result<bool, NodeError> {
    incoming.verify()?;
    if let Some(pos) = packs.iter().position(|p| {
        p.author == incoming.author && p.payload.pack_slug == incoming.payload.pack_slug
    }) {
        if incoming.payload.published_at >= packs[pos].payload.published_at {
            packs[pos] = incoming;
            return Ok(true);
        }
        return Ok(false);
    }
    packs.push(incoming);
    Ok(true)
}

/// Returns the local `.zip` cache path for a Knowledge Pack's `archive_blob`.
pub fn search_pack_zip_path(data_dir: &Path, pack: &SearchPackManifest) -> PathBuf {
    data_dir
        .join(SEARCH_PACKS_DIR)
        .join(format!("{}.zip", pack.archive_blob.to_hex()))
}

/// Returns the local read-only extracted `tantivy` mount directory for a Knowledge Pack.
pub fn search_pack_mount_dir(data_dir: &Path, pack: &SearchPackManifest) -> PathBuf {
    data_dir
        .join(SEARCH_PACKS_DIR)
        .join("mounted")
        .join(pack.archive_blob.to_hex())
}

/// Resolves an author's `WotTrustTier` given the viewer's `self_ch`, direct 1-hop subscriptions,
/// and a map of verified 2-hop endorsement counts (`author -> count of 1-hop subs following author`).
pub fn resolve_wot_tier(
    self_ch: &ChannelId,
    direct_subs: &HashSet<ChannelId>,
    two_hop_counts: &std::collections::HashMap<ChannelId, u32>,
    author: &ChannelId,
) -> WotTrustTier {
    if author == self_ch {
        WotTrustTier::SelfAuthor
    } else if direct_subs.contains(author) {
        WotTrustTier::DirectSubscription
    } else if let Some(&count) = two_hop_counts.get(author)
        && count >= 2
    {
        WotTrustTier::TwoHopEndorsed {
            endorser_count: count,
        }
    } else {
        WotTrustTier::Unknown
    }
}
