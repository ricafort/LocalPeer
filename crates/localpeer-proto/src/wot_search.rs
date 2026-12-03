//! Pure Rust, `wasm32`-compatible primitives for Web-of-Trust Curated Link Search and
//! Swarm-Seeded Offline `tantivy` Knowledge Packs (`v0.6.0`).
//!
//! Why LocalPeer uses Web-of-Trust curation + signed offline Knowledge Packs instead of a
//! YaCy-style residential web crawler:
//! 1. **Zero Home IP Burn:** Never runs background web scrapers from residential connections
//!    that trigger Cloudflare WAF CAPTCHAs, HTTP 402 pay-per-crawl gates, or AI honeypots.
//! 2. **Zero Permissionless SEO Spam:** Unknown keys with zero edges from your Ed25519 follow
//!    graph receive `trust_weight = 0.0` by default, blocking SEO slop farms mathematically.
//! 3. **Sub-10 ms Local Queries:** Both signed human link endorsements and read-only BLAKE3
//!    `tantivy` shards execute 100% locally with zero multi-hop DHT latency.

use crate::{BlobHash, ProtoError};

/// Maximum allowed URL length for a `CuratedLinkEntry`.
pub const MAX_CURATED_URL_CHARS: usize = 2048;

/// Maximum allowed title length for a `CuratedLinkEntry`.
pub const MAX_CURATED_TITLE_CHARS: usize = 200;

/// Maximum allowed human note/snippet length for a `CuratedLinkEntry`.
pub const MAX_CURATED_SNIPPET_CHARS: usize = 500;

/// Trust tier of an endorser relative to the viewer's own Ed25519 Web-of-Trust graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WotTrustTier {
    /// Endorsed by the viewer's own Ed25519 channel key.
    SelfAuthor,
    /// Endorsed by a channel the viewer directly subscribes to (1-hop).
    DirectSubscription,
    /// Endorsed by a channel followed by `endorser_count` (`>= 2`) of the viewer's subscriptions (2-hop).
    TwoHopEndorsed {
        /// Number of distinct 1-hop subscriptions that follow this author.
        endorser_count: u32,
    },
    /// Unconnected key with no 1-hop or 2-hop trust path from the viewer.
    Unknown,
}

impl WotTrustTier {
    /// Human-readable label for UI trust badges.
    pub const fn label(self) -> &'static str {
        match self {
            Self::SelfAuthor => "Yours",
            Self::DirectSubscription => "Subscribed (1-Hop)",
            Self::TwoHopEndorsed { .. } => "2-Hop Web-of-Trust",
            Self::Unknown => "Unverified Global",
        }
    }
}

/// Validates and canonicalizes an `https://` or `http://` URL for a `CuratedLinkEntry`.
///
/// Rejects dangerous schemes (`javascript:`, `data:`, `file:`) and strips trailing `#fragment`
/// anchors so two curators endorsing the same page converge on the exact same `link_id`.
pub fn canonicalize_curated_url(raw: &str) -> Result<String, ProtoError> {
    let trimmed = raw.trim();
    if trimmed.chars().count() > MAX_CURATED_URL_CHARS {
        return Err(ProtoError::InvalidHandle(format!(
            "curated link URL exceeds {MAX_CURATED_URL_CHARS} characters"
        )));
    }
    // Reject whitespace, quotes, angle brackets, and control chars so curated URLs can never
    // break out of HTML attributes or smuggle malformed hosts.
    if trimmed
        .chars()
        .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '"' | '\'' | '<' | '>' | '\\'))
    {
        return Err(ProtoError::InvalidHandle(
            "curated link URL contains disallowed characters".into(),
        ));
    }

    let (scheme, rest) = if trimmed.len() >= 8 && trimmed[..8].eq_ignore_ascii_case("https://") {
        ("https://", &trimmed[8..])
    } else if trimmed.len() >= 7 && trimmed[..7].eq_ignore_ascii_case("http://") {
        ("http://", &trimmed[7..])
    } else {
        return Err(ProtoError::InvalidHandle(
            "curated link URL must start with https:// or http://".into(),
        ));
    };

    // Strip URL fragment (`#...`), lowercase authority/host for deterministic `link_id`, and trim trailing `/`.
    let no_frag = rest.split('#').next().unwrap_or(rest);
    let (authority, suffix) = match no_frag.find(['/', '?']) {
        Some(idx) => (&no_frag[..idx], &no_frag[idx..]),
        None => (no_frag, ""),
    };
    let host_lower = authority.to_ascii_lowercase();
    if host_lower.is_empty() || host_lower.contains('@') {
        return Err(ProtoError::InvalidHandle(
            "curated link URL is missing a valid host".into(),
        ));
    }
    let clean_suffix = suffix.trim_end_matches('/');
    Ok(format!("{scheme}{host_lower}{clean_suffix}"))
}

/// Computes the deterministic `BLAKE3` identifier for a canonicalized curated URL.
pub fn curated_link_id(canonical_url: &str) -> BlobHash {
    BlobHash::of_bytes(canonical_url.as_bytes())
}

/// Maps a Web-of-Trust tier to its deterministic ranking multiplier (`artifacts/fediverse_and_wot_search_plan.md`).
pub fn wot_trust_weight(tier: WotTrustTier) -> f32 {
    match tier {
        WotTrustTier::SelfAuthor => 1.15,
        WotTrustTier::DirectSubscription => 1.0,
        WotTrustTier::TwoHopEndorsed { endorser_count } => {
            if endorser_count < 2 {
                0.0
            } else {
                // Base 0.45 at 2 mutual endorsers, gently scaling up to 0.65 cap.
                let extra = ((endorser_count.saturating_sub(2)).min(4) as f32) * 0.05;
                0.45 + extra
            }
        }
        WotTrustTier::Unknown => 0.0,
    }
}

/// Computes the final Web-of-Trust ranking score for a curated link hit.
///
/// Returns `None` for untrusted (`weight == 0.0`) authors unless the viewer explicitly opts into
/// `include_unverified`, preventing permissionless SEO spam from entering default results.
pub fn score_curated_link(
    bm25_score: f32,
    tier: WotTrustTier,
    include_unverified: bool,
) -> Option<f32> {
    let weight = wot_trust_weight(tier);
    if weight > 0.0 {
        Some(bm25_score.max(0.01) * weight)
    } else if include_unverified {
        Some(bm25_score.max(0.01) * 0.10)
    } else {
        None
    }
}
