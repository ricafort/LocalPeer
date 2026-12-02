//! Pure Rust, `wasm32`-compatible primitives for Zero-Server Encrypted Multi-Device Sync:
//! - Salted, 65,536-round BLAKE3 KDF for `.lpsync` encrypted library bundles
//! - Deterministic 4-digit visual SAS (Short Authentication String) for 60s P2P pairing
//! - Revocable `DeviceSubKeyGrant` verification helpers
//!
//! Why this stays 100% serverless:
//! Syncing subscriptions, playlists, supporter unlock passes, watch history, and safety
//! policies across a user's desktop, laptop, and seedbox NEVER requires a central login
//! database or copies the user's root `LP1-...` Ed25519 private seed onto untrusted devices.

use crate::{ChannelId, DeviceSubKeyGrant, SignedEnvelope};

/// Domain separation prefix for `.lpsync` bundle key derivation.
const SYNC_BUNDLE_KDF_DOMAIN: &[u8] = b"localpeer/v1/lpsync-bundle-kdf";

/// Domain separation prefix for 4-digit visual pairing SAS derivation.
const PAIRING_SAS_DOMAIN: &[u8] = b"localpeer/v1/device-pair-sas";

/// Iteration count for `.lpsync` passphrase stretching (~12 ms on modern CPUs, WASM-pure).
const SYNC_KDF_ROUNDS: u32 = 65_536;

/// Derives a 32-byte `XChaCha20-Poly1305` symmetric key from a user passphrase and 16-byte salt.
pub fn derive_sync_bundle_key(salt: &[u8; 16], passphrase: &str) -> [u8; 32] {
    let secret = passphrase.as_bytes();
    let mut hasher = blake3::Hasher::new();
    hasher.update(SYNC_BUNDLE_KDF_DOMAIN);
    hasher.update(salt);
    hasher.update(&(secret.len() as u32).to_le_bytes());
    hasher.update(secret);
    let mut state = *hasher.finalize().as_bytes();

    for round in 0..SYNC_KDF_ROUNDS {
        let mut step = blake3::Hasher::new();
        step.update(SYNC_BUNDLE_KDF_DOMAIN);
        step.update(salt);
        step.update(&round.to_le_bytes());
        step.update(&state);
        state = *step.finalize().as_bytes();
    }
    state
}

/// Computes a deterministic 4-digit visual verification code (`"0000"`..`"9999"`) shared by
/// both devices during an ephemeral 60-second P2P pairing handshake.
///
/// Why human-verified SAS matters:
/// Both the host and the joining device independently compute this 4-digit code from the
/// host's Ed25519 `ChannelId`, the pairing bundle hash, and the ephemeral secret so a user
/// can visually confirm they are pairing with their own machine before importing state.
pub fn compute_pairing_sas_digits(
    host_channel: &ChannelId,
    bundle_blob_bytes: &[u8; 32],
    ephemeral_secret: &[u8; 32],
) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(PAIRING_SAS_DOMAIN);
    hasher.update(host_channel.as_bytes());
    hasher.update(bundle_blob_bytes);
    hasher.update(ephemeral_secret);
    let digest = hasher.finalize();
    let b = digest.as_bytes();
    let val = u32::from_le_bytes([b[0], b[1], b[2], b[3]]) % 10_000;
    format!("{val:04}")
}

/// Verifies a `DeviceSubKeyGrant` envelope and returns `true` only if:
/// 1. The Ed25519 signature is valid,
/// 2. The signer matches `payload.root_channel`,
/// 3. The grant is not revoked, and
/// 4. `now_unix < payload.expires_at`.
pub fn is_device_grant_active(
    grant: &SignedEnvelope<DeviceSubKeyGrant>,
    now_unix: u64,
) -> bool {
    if grant.verify().is_err() {
        return false;
    }
    let p = &grant.payload;
    grant.author == p.root_channel && !p.revoked && now_unix < p.expires_at
}
