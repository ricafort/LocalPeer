//! Lossless, checksummed `LP1-...` recovery key encoding and deterministic passphrase KDF.
//!
//! Why this module lives in `localpeer-proto` (100% `wasm32`-pure):
//! Lets desktop, headless daemon, and browser/WASM clients export and restore a creator's
//! permanent 32-byte Ed25519 `SigningIdentity` with typo-detecting BLAKE3 checksums and
//! zero external dependencies.

use crate::{ProtoError, SigningIdentity};

/// Crockford Base32 alphabet (omits visually ambiguous `I`, `L`, `O`, `U`).
const CROCKFORD: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

const RECOVERY_PREFIX: &str = "LP1";
const PAYLOAD_BYTES: usize = 34; // 32-byte Ed25519 seed + 2-byte BLAKE3 checksum

/// Encodes a 32-byte Ed25519 `SigningIdentity` into a typo-resistant, BLAKE3-checksummed
/// Crockford Base32 recovery key (`LP1-XXXXX-XXXXX-...`, 11 groups of 5 characters).
pub fn encode_recovery_key(identity: &SigningIdentity) -> String {
    let seed = identity.to_seed_bytes();
    let checksum = seed_checksum(&seed);

    let mut raw = [0u8; PAYLOAD_BYTES];
    raw[..32].copy_from_slice(&seed);
    raw[32..34].copy_from_slice(&checksum);

    // 34 bytes = 272 bits -> 55 Base32 characters (275 bits, 3 trailing zero bits).
    let mut chars = String::with_capacity(55);
    let mut bit_buf: u32 = 0;
    let mut bits_in_buf: u8 = 0;
    for byte in raw {
        bit_buf = (bit_buf << 8) | u32::from(byte);
        bits_in_buf += 8;
        while bits_in_buf >= 5 {
            bits_in_buf -= 5;
            let idx = ((bit_buf >> bits_in_buf) & 0x1F) as usize;
            chars.push(CROCKFORD[idx] as char);
        }
    }
    if bits_in_buf > 0 {
        let idx = ((bit_buf << (5 - bits_in_buf)) & 0x1F) as usize;
        chars.push(CROCKFORD[idx] as char);
    }

    let mut formatted = String::from(RECOVERY_PREFIX);
    for chunk in chars.as_bytes().chunks(5) {
        formatted.push('-');
        formatted.push_str(std::str::from_utf8(chunk).expect("ascii crockford"));
    }
    formatted
}

/// Decodes and verifies a checksummed `LP1-...` recovery key back into `SigningIdentity`.
///
/// Tolerates lowercase input, spaces/hyphens, and common Crockford typos (`O`->`0`, `I`/`L`->`1`),
/// while strictly rejecting any corrupted key whose 16-bit BLAKE3 checksum mismatches.
pub fn decode_recovery_key(encoded: &str) -> Result<SigningIdentity, ProtoError> {
    let trimmed = encoded.trim().to_ascii_uppercase();
    let body = trimmed
        .strip_prefix("LP1-")
        .or_else(|| trimmed.strip_prefix("LP1"))
        .ok_or_else(|| ProtoError::InvalidHandle("recovery key must start with LP1-".to_string()))?;

    let mut vals = Vec::with_capacity(55);
    for ch in body.chars() {
        if ch == '-' || ch.is_ascii_whitespace() {
            continue;
        }
        let norm = match ch {
            'O' => '0',
            'I' | 'L' => '1',
            other => other,
        };
        let pos = CROCKFORD
            .iter()
            .position(|&b| b as char == norm)
            .ok_or_else(|| {
                ProtoError::InvalidHandle(format!("invalid character '{ch}' in recovery key"))
            })?;
        vals.push(pos as u8);
    }

    if vals.len() != 55 {
        return Err(ProtoError::InvalidHandle(format!(
            "recovery key must contain 55 Crockford characters (got {})",
            vals.len()
        )));
    }

    let mut out = [0u8; PAYLOAD_BYTES];
    let mut out_idx = 0usize;
    let mut bit_buf: u32 = 0;
    let mut bits_in_buf: u8 = 0;
    for v in vals {
        bit_buf = (bit_buf << 5) | u32::from(v);
        bits_in_buf += 5;
        while bits_in_buf >= 8 && out_idx < PAYLOAD_BYTES {
            bits_in_buf -= 8;
            out[out_idx] = ((bit_buf >> bits_in_buf) & 0xFF) as u8;
            out_idx += 1;
        }
    }

    // 55 * 5 = 275 bits = 34 * 8 + 3 padding bits; reject non-zero trailing padding bits for strictness.
    if bits_in_buf > 0 && (bit_buf & ((1u32 << bits_in_buf) - 1)) != 0 {
        return Err(ProtoError::InvalidHandle(
            "recovery key has invalid trailing padding bits".to_string(),
        ));
    }

    let mut seed = [0u8; 32];
    seed.copy_from_slice(&out[..32]);
    let expected = seed_checksum(&seed);
    let checksum_ok = out[32..34] == expected;
    let result = if checksum_ok {
        Ok(SigningIdentity::from_seed(seed))
    } else {
        Err(ProtoError::InvalidHandle(
            "recovery key checksum mismatch (check for typos)".to_string(),
        ))
    };
    wipe_bytes(&mut out);
    wipe_bytes(&mut seed);
    result
}

/// Number of sequential BLAKE3 key-stretching rounds for passphrase-derived identities.
const PASSPHRASE_KDF_ROUNDS: u32 = 65_536;

/// Derives a deterministic `SigningIdentity` from a user-chosen multi-word recovery passphrase
/// (requires at least 12 whitespace-separated words and applies 65,536 rounds of BLAKE3
/// key stretching to resist offline brute-force attacks).
pub fn derive_identity_from_passphrase(phrase: &str) -> Result<SigningIdentity, ProtoError> {
    let words: Vec<String> = phrase
        .split_whitespace()
        .map(|w| w.to_ascii_lowercase())
        .collect();
    if words.len() < 12 {
        return Err(ProtoError::InvalidHandle(
            "recovery passphrase must contain at least 12 words".to_string(),
        ));
    }
    let normalized = words.join(" ");
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"localpeer/v2/recovery-passphrase\0");
    hasher.update(normalized.as_bytes());
    let mut state = *hasher.finalize().as_bytes();
    for round in 0..PASSPHRASE_KDF_ROUNDS {
        let mut h = blake3::Hasher::new();
        h.update(b"localpeer/v2/recovery-passphrase-round\0");
        h.update(&round.to_le_bytes());
        h.update(&state);
        state = *h.finalize().as_bytes();
    }
    let identity = SigningIdentity::from_seed(state);
    wipe_bytes(&mut state);
    Ok(identity)
}

/// Volatile zero-wipe helper preventing dead-store elimination of secret key material on the stack.
fn wipe_bytes(buf: &mut [u8]) {
    for byte in buf.iter_mut() {
        // SAFETY: `byte` is a valid, aligned, uniquely borrowed `&mut u8`.
        unsafe { std::ptr::write_volatile(byte, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

fn seed_checksum(seed: &[u8; 32]) -> [u8; 2] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"localpeer/v1/recovery-checksum\0");
    hasher.update(seed);
    let digest = hasher.finalize();
    [digest.as_bytes()[0], digest.as_bytes()[1]]
}
