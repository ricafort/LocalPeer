//! Pure Rust, `wasm32`-compatible client-side safety, Family PIN KDF, cryptographic
//! channel-owner verification, and Web-of-Trust discovery scoring primitives.
//!
//! Why these live in `localpeer-proto`:
//! Both `localpeerd` (headless CLI/daemon), `localpeer-app` (desktop/mobile Studio), and
//! future WASM viewers MUST evaluate Family PIN verification, `✓ Channel Owner` badges,
//! and Web-of-Trust discovery scores deterministically with zero central server involvement.
//!
//! Non-ban invariant (`AGENTS.md` §1.2):
//! These helpers NEVER ban or erase a `ChannelId` globally. Direct subscriptions ALWAYS
//! bypass advisory safety label penalties.

use serde::{Deserialize, Serialize};

use crate::{BlobHash, ChannelId, PerceptualHash};

/// Domain separation prefixes for IPFS `BadBits`-style double-hashed opaque refusal targets.
///
/// Why double-hashing (`BLAKE3(domain || raw_hash)`) is critical for illegal-content blocklists:
/// Publishing raw `BlobHash` or `ChannelId` values in a default-on illegal-content refusal feed
/// would allow malicious actors to scrape the blocklist and use it as a directory to hunt for
/// prohibited files on the DHT. Hashing the identifier a second time makes entries irreversible
/// while keeping local O(1) verification instant.
const OPAQUE_DENY_BLOB_DOMAIN: &[u8] = b"localpeer:badbits:v1:blob:";
const OPAQUE_DENY_CHANNEL_DOMAIN: &[u8] = b"localpeer:badbits:v1:channel:";
const OPAQUE_DENY_PHASH_DOMAIN: &[u8] = b"localpeer:badbits:v1:phash:";

/// Computes the irreversible `BadBits`-style opaque refusal key for a `BlobHash`.
pub fn opaque_deny_hash_blob(blob: &BlobHash) -> BlobHash {
    let mut hasher = blake3::Hasher::new();
    hasher.update(OPAQUE_DENY_BLOB_DOMAIN);
    hasher.update(blob.as_bytes());
    BlobHash(*hasher.finalize().as_bytes())
}

/// Computes the irreversible `BadBits`-style opaque refusal key for a `ChannelId`.
pub fn opaque_deny_hash_channel(channel: &ChannelId) -> BlobHash {
    let mut hasher = blake3::Hasher::new();
    hasher.update(OPAQUE_DENY_CHANNEL_DOMAIN);
    hasher.update(channel.as_bytes());
    BlobHash(*hasher.finalize().as_bytes())
}

/// Computes the irreversible `BadBits`-style opaque refusal key for a `PerceptualHash`.
pub fn opaque_deny_hash_phash(phash: &PerceptualHash) -> BlobHash {
    let mut hasher = blake3::Hasher::new();
    hasher.update(OPAQUE_DENY_PHASH_DOMAIN);
    hasher.update(phash.as_bytes());
    BlobHash(*hasher.finalize().as_bytes())
}

/// Client-side Class 1A prohibited CSAM search-query deterrence check (Australian *Online Safety
/// Act* Phase 1 Class 1A Industry Standards: block explicit CSAM search terms locally and display
/// help/reporting signposts such as *Stop It Now!* and the *eSafety Commissioner*).
///
/// Why strict multi-token / high-specificity matching:
/// Normal technical or family queries (`"child process"`, `"kid friendly game"`, `"linux cp"`)
/// MUST never false-positive.
pub fn is_prohibited_class1a_search_query(query: &str) -> bool {
    let normalized: String = query
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { ' ' })
        .collect();
    let tokens: Vec<&str> = normalized.split_whitespace().collect();
    if tokens.is_empty() {
        return false;
    }
    let joined = format!(" {} ", tokens.join(" "));

    const EXACT_PHRASES: &[&str] = &[
        " child porn ",
        " child pornography ",
        " child sexual abuse ",
        " kiddie porn ",
        " preteen porn ",
        " underage porn ",
        " loli porn ",
        " pedo porn ",
        " pedophile video ",
        " pthc ",
        " csam video ",
        " hurtcore ",
    ];
    EXACT_PHRASES.iter().any(|phrase| joined.contains(phrase))
}

/// Domain separation prefix for Family / Kids Mode PIN stretching.
const FAMILY_PIN_KDF_DOMAIN: &[u8] = b"localpeer/v1/family-pin-kdf";

/// Iteration count for local BLAKE3 PIN stretching.
///
/// Why 65,536 rounds:
/// Short 4–8 digit parental PINs have low entropy; iterating BLAKE3 65,536 times takes
/// only ~10–15 ms on modern CPUs (imperceptible to a parent unlocking Family Mode) while
/// making offline brute-force against `safety_policy.json` dramatically slower, and keeping
/// `localpeer-proto` 100% WASM-pure with zero extra password-hashing crate dependencies.
const FAMILY_PIN_ROUNDS: u32 = 65_536;

/// Derives a 32-byte salted, iterated BLAKE3 digest for a local Family Mode PIN.
pub fn hash_family_pin(salt: &[u8; 16], pin: &str) -> [u8; 32] {
    let trimmed = pin.trim().as_bytes();
    let mut hasher = blake3::Hasher::new();
    hasher.update(FAMILY_PIN_KDF_DOMAIN);
    hasher.update(salt);
    hasher.update(&(trimmed.len() as u32).to_le_bytes());
    hasher.update(trimmed);
    let mut state = *hasher.finalize().as_bytes();

    for round in 0..FAMILY_PIN_ROUNDS {
        let mut step = blake3::Hasher::new();
        step.update(FAMILY_PIN_KDF_DOMAIN);
        step.update(salt);
        step.update(&round.to_le_bytes());
        step.update(&state);
        state = *step.finalize().as_bytes();
    }
    state
}

/// Constant-time verification of a candidate Family Mode PIN against its salted digest.
pub fn verify_family_pin(salt: &[u8; 16], expected_hash: &[u8; 32], candidate_pin: &str) -> bool {
    let computed = hash_family_pin(salt, candidate_pin);
    let mut diff = 0u8;
    for (a, b) in computed.iter().zip(expected_hash.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

/// Cryptographically verifies whether a comment or live-chat message was signed by the
/// exact Ed25519 key (`ChannelId`) that owns the creation/livestream.
///
/// Why this matters:
/// Because every comment envelope's `author` is verified against its Ed25519 signature before
/// entering local SQLite storage, checking `comment_author == creation_author` guarantees
/// zero impersonators can ever forge the `✓ Channel Owner` badge.
pub fn is_channel_owner_comment(
    comment_author: &ChannelId,
    creation_author: &ChannelId,
) -> bool {
    comment_author == creation_author
}

/// Inputs used to compute a deterministic client-side Web-of-Trust Discover score.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WotScoreInput {
    /// True if this creation was published by the local user's own channel.
    pub is_self: bool,
    /// True if the viewer directly subscribed to this creator's `ChannelId`.
    pub is_subscribed: bool,
    /// True if the creator holds a verified `@domain` (`/.well-known/localpeer.json` / DNS TXT).
    pub has_verified_domain: bool,
    /// Number of online peers currently co-seeding this creator's catalog/blobs.
    pub active_peer_count: u32,
    /// True if the creation was flagged with advisory NSFW/spam/scam labels by an opt-in labeler.
    pub has_advisory_label: bool,
    /// Creation publish timestamp (Unix seconds) used as a recency boost / tie-breaker.
    pub published_at: u64,
}

/// Computes a deterministic Web-of-Trust Discover ranking score locally on the viewer's device.
///
/// Ranking priorities:
/// 1. Direct subscriptions and the user's own uploads sit at the top (`+10_000`) and NEVER
///    receive an advisory spam/label penalty (enforcing the non-ban / direct-sub invariant).
/// 2. Verified `@domain` creators receive a strong identity trust boost (`+2_500`).
/// 3. Active peer co-seeding adds a bounded swarm-health signal (`+150` per peer, capped at `+3_000`).
/// 4. Unsubscribed, unverified items carrying opt-in advisory labels drop cleanly below organic content.
/// 5. Newer creations break ties within each trust tier (scaled by days since epoch).
pub fn compute_wot_discover_score(input: WotScoreInput) -> i64 {
    let mut score: i64 = 0;

    if input.is_self || input.is_subscribed {
        score += 10_000;
    }
    if input.has_verified_domain {
        score += 2_500;
    }
    // Cap swarm co-seeder boost so a single viral channel cannot permanently bury subscriptions.
    let peer_boost = i64::from(input.active_peer_count.min(20)) * 150;
    score += peer_boost;

    // Non-ban invariant: direct subscriptions & self ALWAYS bypass advisory label penalties.
    if input.has_advisory_label && !input.is_subscribed && !input.is_self {
        score -= 5_000;
    }

    // Add bounded recency signal (1 point per 10 minutes, capped cleanly inside i64).
    let recency = (input.published_at / 600).min(1_000_000_000) as i64;
    score.saturating_mul(1_000_000_000).saturating_add(recency)
}

/// Official statutory hotline / law-enforcement portal entry for zero-custody illegal content
/// reporting (`VULN-8`). LocalPeer developers NEVER receive media bytes or screenshots.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SafetyHotlineInfo {
    pub jurisdiction: String,
    pub agency: String,
    pub url: String,
    pub scope: String,
}

/// Metadata-only cryptographic forensic receipt generated locally when a user blocks & purges
/// suspected illegal content (`VULN-8`). Contains ZERO media bytes or thumbnail data so neither
/// the reporting user nor open-source contributors ever transmit prohibited material.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ZeroCustodyEvidenceReceipt {
    pub schema: String,
    pub zero_media_bytes_policy: String,
    pub reported_at_unix: u64,
    pub blob_hash_blake3: String,
    pub opaque_badbits_hash: String,
    pub channel_id_ed25519: Option<String>,
    pub opaque_channel_hash: Option<String>,
    pub slug: Option<String>,
    pub provenance_phash: Option<String>,
    pub frame_phashes: Vec<String>,
    pub reason: String,
    pub local_disk_purged: bool,
    pub official_hotlines: Vec<SafetyHotlineInfo>,
}

/// Returns the canonical list of statutory illegal-content & CSAM reporting authorities
/// (Australia eSafety + AFP ACCCE, US NCMEC CyberTipline, UK IWF, and Global INHOPE).
pub fn official_illegal_content_hotlines() -> Vec<SafetyHotlineInfo> {
    vec![
        SafetyHotlineInfo {
            jurisdiction: "Australia".to_string(),
            agency: "eSafety Commissioner — Illegal & Restricted Content".to_string(),
            url: "https://www.esafety.gov.au/report/illegal-and-restricted-content".to_string(),
            scope: "Class 1A / 1B illegal & restricted online material (Online Safety Act 2021)"
                .to_string(),
        },
        SafetyHotlineInfo {
            jurisdiction: "Australia (Federal Police)".to_string(),
            agency: "AFP Australian Centre to Counter Child Exploitation (ACCCE)".to_string(),
            url: "https://www.accce.gov.au/report".to_string(),
            scope: "Direct federal law-enforcement child protection reporting".to_string(),
        },
        SafetyHotlineInfo {
            jurisdiction: "United States / Global".to_string(),
            agency: "NCMEC CyberTipline".to_string(),
            url: "https://report.cybertip.org/".to_string(),
            scope: "18 U.S.C. § 2258A statutory CSAM / child exploitation reporting".to_string(),
        },
        SafetyHotlineInfo {
            jurisdiction: "United Kingdom".to_string(),
            agency: "Internet Watch Foundation (IWF)".to_string(),
            url: "https://report.iwf.org.uk/".to_string(),
            scope: "Anonymous UK / international CSAM hash & URL reporting".to_string(),
        },
        SafetyHotlineInfo {
            jurisdiction: "European Union & International".to_string(),
            agency: "INHOPE Global Hotline Network".to_string(),
            url: "https://www.inhope.org/EN#hotlineReferral".to_string(),
            scope: "50+ country national illegal-content hotline directory".to_string(),
        },
    ]
}

/// Prevention & deterrence helplines surfaced when a Class 1A prohibited search query is blocked
/// client-side (Australian BOSE Class 1A Search Engine / App deterrence standard).
pub fn class1a_deterrence_helplines() -> Vec<SafetyHotlineInfo> {
    vec![
        SafetyHotlineInfo {
            jurisdiction: "Global / US / UK / AU".to_string(),
            agency: "Stop It Now! Confidential Prevention Helpline".to_string(),
            url: "https://www.stopitnow.org.au/".to_string(),
            scope: "Free, confidential support & intervention to prevent child sexual abuse"
                .to_string(),
        },
        SafetyHotlineInfo {
            jurisdiction: "Australia".to_string(),
            agency: "eSafety Commissioner — Report Illegal Content".to_string(),
            url: "https://www.esafety.gov.au/report/illegal-and-restricted-content".to_string(),
            scope: "Report online child sexual exploitation or Class 1A material".to_string(),
        },
    ]
}
