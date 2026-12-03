//! `XChaCha20-Poly1305` member-only content encryption & `MembershipPass` sealing (`SPEC.md` §2.6).
//!
//! Cryptographic design:
//! - Creator encrypts member-only or early-access media blobs using a 32-byte tier content key
//!   with `XChaCha20-Poly1305` (`nonce || ciphertext || tag`).
//! - To grant access to a specific paying supporter (`member: ChannelId`), the creator's node
//!   performs X25519 Diffie-Hellman by converting both Ed25519 keys to Curve25519 Montgomery
//!   form (`SigningKey::to_scalar_bytes()` + `VerifyingKey::to_montgomery()`), derives a
//!   domain-separated 32-byte key-encryption key with `BLAKE3`, seals the tier key inside
//!   `MembershipPass.encrypted_tier_key`, and signs the pass in a `SignedEnvelope<MembershipPass>`.
//! - Only the intended `member` holding their private Ed25519 seed can unseal the tier key.

use chacha20poly1305::aead::Aead;
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use ed25519_dalek::{SigningKey, VerifyingKey};
use localpeer_proto::{ChannelId, MembershipPass, SignedEnvelope, SigningIdentity};

use crate::NodeError;

/// Nonce width for `XChaCha20-Poly1305` (192 bits = 24 bytes).
const XNONCE_LEN: usize = 24;

/// Encrypts a member-only blob payload under a 32-byte `tier_key` using `XChaCha20-Poly1305`.
///
/// Wire format: `[24-byte nonce][ciphertext + 16-byte Poly1305 tag]`.
pub fn encrypt_member_blob(
    tier_key: &[u8; 32],
    nonce_bytes: [u8; XNONCE_LEN],
    plaintext: &[u8],
) -> Result<Vec<u8>, NodeError> {
    let cipher = XChaCha20Poly1305::new(tier_key.into());
    let nonce = XNonce::from_slice(&nonce_bytes);
    let mut ct = cipher
        .encrypt(nonce, plaintext)
        .map_err(|_| NodeError::Storage("xchacha20poly1305 encrypt failed".to_string()))?;
    let mut out = Vec::with_capacity(XNONCE_LEN + ct.len());
    out.extend_from_slice(&nonce_bytes);
    out.append(&mut ct);
    Ok(out)
}

/// Decrypts a member-only blob encrypted by `encrypt_member_blob`.
pub fn decrypt_member_blob(tier_key: &[u8; 32], sealed: &[u8]) -> Result<Vec<u8>, NodeError> {
    if sealed.len() <= XNONCE_LEN {
        return Err(NodeError::Storage(
            "encrypted member blob is truncated".to_string(),
        ));
    }
    let (nonce_slice, ciphertext) = sealed.split_at(XNONCE_LEN);
    let cipher = XChaCha20Poly1305::new(tier_key.into());
    let nonce = XNonce::from_slice(nonce_slice);
    cipher
        .decrypt(nonce, ciphertext)
        .map_err(|_| NodeError::Storage("xchacha20poly1305 decrypt failed (bad key or tampered)".to_string()))
}

/// Issues a signed `MembershipPass` sealing `tier_key` strictly to `member`'s public key.
pub fn issue_membership_pass(
    creator: &SigningIdentity,
    member: ChannelId,
    tier_id: String,
    valid_until: u64,
    tier_key: &[u8; 32],
    seal_nonce: [u8; XNONCE_LEN],
    issued_at: u64,
) -> Result<SignedEnvelope<MembershipPass>, NodeError> {
    let shared_kek = derive_ed25519_dh_kek(creator, &member, &tier_id)?;
    let encrypted_tier_key = encrypt_member_blob(&shared_kek, seal_nonce, tier_key)?;
    let pass = MembershipPass {
        creator: creator.channel_id(),
        member,
        tier_id,
        valid_until,
        encrypted_tier_key,
    };
    Ok(SignedEnvelope::sign(creator, issued_at, pass)?)
}

/// Verifies a signed `MembershipPass`, checks expiration at `now_unix`, and unseals the 32-byte tier key.
pub fn unseal_membership_pass(
    member_identity: &SigningIdentity,
    pass_env: &SignedEnvelope<MembershipPass>,
    now_unix: u64,
) -> Result<[u8; 32], NodeError> {
    pass_env.verify()?;
    let pass = &pass_env.payload;
    if pass_env.author != pass.creator {
        return Err(NodeError::Storage(
            "membership pass signer does not match creator".to_string(),
        ));
    }
    if pass.member != member_identity.channel_id() {
        return Err(NodeError::Storage(
            "membership pass was not issued to this member".to_string(),
        ));
    }
    if !pass.is_active_at(now_unix) {
        return Err(NodeError::Storage("membership pass has expired".to_string()));
    }

    let shared_kek = derive_ed25519_dh_kek(member_identity, &pass.creator, &pass.tier_id)?;
    let raw_key = decrypt_member_blob(&shared_kek, &pass.encrypted_tier_key)?;
    raw_key
        .try_into()
        .map_err(|_| NodeError::Storage("unsealed tier key was not 32 bytes".to_string()))
}

/// Derives a symmetric 32-byte Key-Encryption Key via X25519 DH over Ed25519 identities.
///
/// Tricky cryptographic detail:
/// Converts the local Ed25519 `SigningKey` to its clamped X25519 scalar (`to_scalar_bytes`)
/// and the peer's Ed25519 `VerifyingKey` to its birationally equivalent Curve25519 Montgomery
/// point (`to_montgomery()`), computes `shared = peer_montgomery.mul_clamped(local_scalar)`,
/// and hashes `shared || tier_id` with domain-separated `BLAKE3` (`derive_key`).
fn derive_ed25519_dh_kek(
    local: &SigningIdentity,
    peer: &ChannelId,
    tier_id: &str,
) -> Result<[u8; 32], NodeError> {
    let sk = SigningKey::from_bytes(&local.to_seed_bytes());
    let peer_vk = VerifyingKey::from_bytes(peer.as_bytes())
        .map_err(|_| NodeError::Proto(localpeer_proto::ProtoError::InvalidPublicKey))?;

    let mut scalar_bytes = sk.to_scalar_bytes();
    let peer_montgomery = peer_vk.to_montgomery();
    let shared_point = peer_montgomery.mul_clamped(scalar_bytes);
    // Reject small-order / identity Curve25519 points (RFC 7748 §6.1): a malicious peer key
    // that maps to the all-zero shared secret would otherwise derive a publicly predictable KEK.
    if shared_point.as_bytes() == &[0u8; 32] {
        wipe_stack_bytes(&mut scalar_bytes);
        return Err(NodeError::Proto(localpeer_proto::ProtoError::InvalidPublicKey));
    }

    let mut material = Vec::with_capacity(32 + tier_id.len());
    material.extend_from_slice(shared_point.as_bytes());
    material.extend_from_slice(tier_id.as_bytes());

    let kek = blake3::derive_key("localpeer/v1/membership-kek", &material);
    wipe_stack_bytes(&mut scalar_bytes);
    wipe_stack_bytes(&mut material);
    Ok(kek)
}

/// Volatile zeroization helper preventing the compiler from eliding stack secret cleanup.
fn wipe_stack_bytes(buf: &mut [u8]) {
    for b in buf.iter_mut() {
        // SAFETY: `b` is a valid, aligned, exclusively-borrowed mutable reference to a `u8`.
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}
