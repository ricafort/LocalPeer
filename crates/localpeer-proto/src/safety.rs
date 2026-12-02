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

use crate::ChannelId;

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
