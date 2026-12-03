//! 3-Layer Unique Channel Handle System (`SPEC.md` §2.3).
//!
//! Why three layers:
//! Solves Zooko's Triangle with $0 cost, zero central username registry, and zero
//! paid blockchains:
//! - Layer 1 (`@slug#tag`): 20-bit Crockford Base32 suffix derived deterministically from
//!   `ChannelId`, preventing handle collisions without a server.
//! - Layer 2 (`@domain`): Client-side verification via DNS TXT (`_localpeer.<domain>`) or
//!   signed `.well-known/localpeer.json` on a domain or free GitHub/Codeberg Pages host.
//! - Layer 3 (`LookalikeAssessment`): Advisory local anti-impersonation warning when an
//!   unfollowed key mimics an established channel's slug or avatar `PerceptualHash`.

use serde::{Deserialize, Serialize};

use crate::{ChannelId, PerceptualHash, ProtoError, SignablePayload};

/// Crockford Base32 lowercase alphabet (omits `i`, `l`, `o`, `u` to avoid human typos).
const CROCKFORD_ALPHABET: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";

/// Parsed representation of a Layer-1 `@slug#tag` handle.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedHandle {
    /// Normalized lowercase slug (`[a-z0-9_-]{3,32}`).
    pub slug: String,
    /// 4-character Crockford Base32 tag encoding the first 20 bits of `ChannelId`.
    pub tag: String,
}

/// Layer-2 vanity handle claim signed inside `https://<domain>/.well-known/localpeer.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct VanityDomainProof {
    /// Normalized lowercase domain (e.g., `"ricafortlabs.com"` or `"ricafort.github.io"`).
    pub domain: String,
    /// Monotonic sequence number for updates.
    pub seq: u64,
}

impl SignablePayload for VanityDomainProof {
    const TYPE_TAG: &'static str = "vanity_domain_proof";
}

/// Normalizes and validates a channel slug (`[a-z0-9_-]{3,32}`).
pub fn normalize_slug(raw: &str) -> Result<String, ProtoError> {
    let trimmed = raw.trim().trim_start_matches('@').to_ascii_lowercase();
    if trimmed.len() < 3 || trimmed.len() > 32 {
        return Err(ProtoError::InvalidHandle(format!(
            "slug length must be 3..=32 characters, got {}",
            trimmed.len()
        )));
    }
    if !trimmed
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
    {
        return Err(ProtoError::InvalidHandle(format!(
            "slug contains invalid characters: '{trimmed}'"
        )));
    }
    Ok(trimmed)
}

/// Deterministically derives the 4-character Crockford Base32 tag from the first 20 bits of `ChannelId`.
///
/// Tricky bit-packing logic:
/// Reads the top 20 bits of `channel.0[0..3]` big-endian:
/// `bits20 = ((b0 as u32) << 12) | ((b1 as u32) << 4) | ((b2 as u32) >> 4)`
/// and splits them into four 5-bit indices (`[15..19]`, `[10..14]`, `[5..9]`, `[0..4]`).
pub fn derive_tag(channel: &ChannelId) -> String {
    let b = channel.as_bytes();
    let bits20: u32 = ((b[0] as u32) << 12) | ((b[1] as u32) << 4) | ((b[2] as u32) >> 4);
    let mut out = String::with_capacity(4);
    for shift in [15u32, 10, 5, 0] {
        let idx = ((bits20 >> shift) & 0x1f) as usize;
        out.push(CROCKFORD_ALPHABET[idx] as char);
    }
    out
}

/// Formats a canonical Layer-1 `@slug#tag` handle for `channel`.
pub fn format_handle(slug: &str, channel: &ChannelId) -> Result<String, ProtoError> {
    let clean = normalize_slug(slug)?;
    let tag = derive_tag(channel);
    Ok(format!("@{clean}#{tag}"))
}

/// Parses and validates a Layer-1 `@slug#tag` handle string.
pub fn parse_handle(input: &str) -> Result<ParsedHandle, ProtoError> {
    let trimmed = input.trim();
    let without_at = trimmed
        .strip_prefix('@')
        .ok_or_else(|| ProtoError::InvalidHandle("handle must start with '@'".to_string()))?;
    let (raw_slug, raw_tag) = without_at
        .split_once('#')
        .ok_or_else(|| ProtoError::InvalidHandle("handle must contain '#<4-char-tag>'".to_string()))?;
    let slug = normalize_slug(raw_slug)?;
    let tag = normalize_crockford_tag(raw_tag)?;
    Ok(ParsedHandle { slug, tag })
}

/// Verifies whether `handle`'s 20-bit Crockford tag matches `channel`.
pub fn verify_handle_matches(handle: &ParsedHandle, channel: &ChannelId) -> bool {
    handle.tag == derive_tag(channel)
}

/// Normalizes a 4-character Crockford Base32 tag (accepting standard Crockford confusion aliases).
fn normalize_crockford_tag(raw: &str) -> Result<String, ProtoError> {
    let s = raw.trim().to_ascii_lowercase();
    // Enforce strict ASCII + 4-char length so multi-byte UTF-8 code points cannot alias ASCII bytes.
    if !s.is_ascii() || s.len() != 4 {
        return Err(ProtoError::InvalidHandle(format!(
            "handle tag must be exactly 4 ASCII Crockford Base32 chars, got '{}'",
            raw.trim()
        )));
    }
    let mut normalized = String::with_capacity(4);
    for byte in s.bytes() {
        let mapped = match byte {
            b'i' | b'l' => b'1',
            b'o' => b'0',
            other => other,
        };
        if !CROCKFORD_ALPHABET.contains(&mapped) {
            return Err(ProtoError::InvalidHandle(format!(
                "invalid Crockford Base32 character '{}' in tag",
                byte as char
            )));
        }
        normalized.push(mapped as char);
    }
    Ok(normalized)
}

/// Formats the canonical DNS TXT record value placed at `_localpeer.<domain>`.
pub fn format_dns_txt_record(channel: &ChannelId) -> String {
    format!("v=lp1; id={}", channel.to_hex())
}

/// Parses a DNS TXT record value (`v=lp1; id=<64-hex-channel-id>`) into a `ChannelId`.
pub fn parse_dns_txt_record(txt: &str) -> Result<ChannelId, ProtoError> {
    let mut version_ok = false;
    let mut parsed_id: Option<ChannelId> = None;

    for part in txt.split(';') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some((k, v)) = trimmed.split_once('=') else {
            continue;
        };
        match k.trim().to_ascii_lowercase().as_str() {
            "v" if v.trim() == "lp1" => version_ok = true,
            "id" | "pubkey" => {
                parsed_id = Some(ChannelId::from_hex(v.trim())?);
            }
            _ => {}
        }
    }

    if !version_ok {
        return Err(ProtoError::InvalidVanityRecord(
            "missing required 'v=lp1' version token".to_string(),
        ));
    }
    parsed_id.ok_or_else(|| {
        ProtoError::InvalidVanityRecord("missing required 'id=<hex>' channel key".to_string())
    })
}

/// Inputs evaluated locally by Layer 3 to warn viewers about potential impersonators.
#[derive(Clone, Debug)]
pub struct LookalikeInput {
    /// Candidate channel being evaluated.
    pub candidate_id: ChannelId,
    /// Candidate's claimed slug.
    pub candidate_slug: String,
    /// Candidate's avatar perceptual hash, if present.
    pub candidate_avatar: Option<PerceptualHash>,
    /// Whether the viewer follows the candidate directly or within their Web-of-Trust.
    pub candidate_in_wot: bool,
    /// Number of co-seeders currently pinning the candidate.
    pub candidate_seeders: u64,
    /// Earliest DHT first-seen Unix timestamp for the candidate.
    pub candidate_first_seen: u64,
    /// Established reference channel already known to the viewer.
    pub established_id: ChannelId,
    /// Established channel's slug.
    pub established_slug: String,
    /// Established channel's avatar perceptual hash, if present.
    pub established_avatar: Option<PerceptualHash>,
    /// Established channel's co-seeder count.
    pub established_seeders: u64,
    /// Established channel's earliest DHT first-seen Unix timestamp.
    pub established_first_seen: u64,
}

/// Client-side advisory anti-impersonation result (never bans or deletes any channel).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LookalikeAssessment {
    /// Same channel or no impersonation signals triggered.
    Clear,
    /// Advisory UI warning explaining why the candidate resembles an established channel.
    UnverifiedLookalike {
        /// Human-readable reasons displayed in the viewer's warning banner.
        reasons: Vec<String>,
    },
}

/// Maximum perceptual Hamming distance (out of 128 bits) treated as a near-identical avatar.
const AVATAR_LOOKALIKE_HAMMING_THRESHOLD: u32 = 12;

/// Evaluates whether an unfollowed candidate looks like an impersonation of an established channel.
///
/// Why this is strictly advisory:
/// Upholds LocalPeer's non-ban invariant — viewers see a warning banner and can still inspect
/// or subscribe to the candidate if they know it is legitimate.
pub fn assess_lookalike(input: &LookalikeInput) -> LookalikeAssessment {
    if input.candidate_id == input.established_id || input.candidate_in_wot {
        return LookalikeAssessment::Clear;
    }

    let mut reasons = Vec::new();
    let slug_matches = input
        .candidate_slug
        .eq_ignore_ascii_case(&input.established_slug);
    if slug_matches {
        reasons.push("matches slug of an established channel".to_string());
    }

    if let (Some(cand_av), Some(est_av)) = (input.candidate_avatar, input.established_avatar) {
        let dist = cand_av.hamming_distance(&est_av);
        if dist <= AVATAR_LOOKALIKE_HAMMING_THRESHOLD {
            reasons.push(format!(
                "avatar perceptual hash within {dist} bits of established channel"
            ));
        }
    }

    if reasons.is_empty() {
        return LookalikeAssessment::Clear;
    }

    // Only flag as a lookalike when the candidate is newer and significantly less seeded.
    let newer_than_established = input.candidate_first_seen > input.established_first_seen;
    let much_fewer_seeders = input.candidate_seeders.saturating_mul(4) < input.established_seeders;
    if newer_than_established && much_fewer_seeders {
        reasons.push("newer DHT identity with far fewer subscriber seeders".to_string());
        LookalikeAssessment::UnverifiedLookalike { reasons }
    } else {
        LookalikeAssessment::Clear
    }
}
