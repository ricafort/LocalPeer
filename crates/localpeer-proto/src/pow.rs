//! BLAKE3 micro Proof-of-Work anti-bot stamp (`SPEC.md` §2.5).
//!
//! Why micro-PoW instead of central CAPTCHAs or AI account bans:
//! Because creating throwaway Ed25519 keypairs is free, an attacker could otherwise flood
//! threads or spoof 50,000 fake likes. Requiring ~100ms of local CPU hashing (`18-20`
//! leading zero bits) from keys outside a viewer's Web-of-Trust is imperceptible to a real
//! human clicking Like or posting a comment, while placing an immediate compute wall in
//! front of automated bot farms — with zero central servers and zero false account bans.

use serde::{Deserialize, Serialize};

use crate::ProtoError;

/// Domain prefix separating PoW hashes from regular blob content hashes.
const POW_DOMAIN: &[u8] = b"localpeer/pow/v1\0";

/// Maximum difficulty accepted by `compute_pow` to guard against accidental infinite loops.
const MAX_COMPUTE_DIFFICULTY: u8 = 32;

/// Proof-of-work stamp attached to `CommentEntry` or `ReactionEntry` by unknown keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PowStamp {
    /// Little-endian counter searched until `pow_digest` has at least `difficulty_bits` leading zeros.
    pub nonce: u64,
    /// Declared difficulty bits satisfied by `nonce`.
    pub difficulty_bits: u8,
}

/// Computes the domain-separated BLAKE3 digest for a canonical payload and candidate `nonce`.
pub fn pow_digest(canonical_payload: &[u8], nonce: u64) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new();
    hasher.update(POW_DOMAIN);
    hasher.update(canonical_payload);
    hasher.update(&nonce.to_le_bytes());
    *hasher.finalize().as_bytes()
}

/// Counts leading zero bits (`0..=255`, clamped at 255 for u8) in a 32-byte digest.
pub fn leading_zero_bits(digest: &[u8; 32]) -> u8 {
    let mut total: u32 = 0;
    for &byte in digest {
        if byte == 0 {
            total += 8;
        } else {
            total += byte.leading_zeros();
            break;
        }
    }
    total.min(u8::MAX as u32) as u8
}

/// Mines a `PowStamp` satisfying at least `difficulty_bits` leading zeros for `canonical_payload`.
///
/// Tricky detail:
/// `difficulty_bits == 0` returns immediately with `nonce = 0` (used for Web-of-Trust peers
/// or unit tests that bypass CPU work).
pub fn compute_pow(canonical_payload: &[u8], difficulty_bits: u8) -> Result<PowStamp, ProtoError> {
    if difficulty_bits > MAX_COMPUTE_DIFFICULTY {
        return Err(ProtoError::InvalidPowDifficulty(difficulty_bits));
    }
    if difficulty_bits == 0 {
        return Ok(PowStamp {
            nonce: 0,
            difficulty_bits: 0,
        });
    }

    for nonce in 0..u64::MAX {
        let digest = pow_digest(canonical_payload, nonce);
        if leading_zero_bits(&digest) >= difficulty_bits {
            return Ok(PowStamp {
                nonce,
                difficulty_bits,
            });
        }
    }

    Err(ProtoError::InvalidPowDifficulty(difficulty_bits))
}

/// Verifies that `stamp` achieves at least `min_difficulty_bits` leading zeros on `canonical_payload`.
pub fn verify_pow(
    canonical_payload: &[u8],
    stamp: &PowStamp,
    min_difficulty_bits: u8,
) -> Result<(), ProtoError> {
    let digest = pow_digest(canonical_payload, stamp.nonce);
    let actual = leading_zero_bits(&digest);
    let required = min_difficulty_bits.max(stamp.difficulty_bits);
    if actual < required {
        return Err(ProtoError::InvalidPow { required, actual });
    }
    Ok(())
}
