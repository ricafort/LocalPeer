//! `XChaCha20-Poly1305` member-only content encryption & `MembershipPass` sealing (`SPEC.md` §2.6).
//!
//! Cryptographic design:
//! - Small blobs (`MembershipPass.encrypted_tier_key`, `.lpsync` bundles) use single-shot
//!   `encrypt_member_blob` (`[24-byte nonce][ciphertext + 16-byte tag]`).
//! - Multi-GB members-only media files use **`LPENC1` chunked random-access AEAD framing**:
//!   - 44-byte header: `b"LPENC1" || chunk_size (u32 LE) || plaintext_len (u64 LE) || base_nonce (16B) || reserved (10B zeros)`
//!   - Per-chunk 24-byte `XNonce`: `base_nonce (16B) || chunk_index (u64 LE)`
//!   - Per-chunk 53-byte AAD: `header (44B) || chunk_index (u64 LE) || is_final (u8)`
//!   - Allows O(1)-RAM streaming encryption on publish and O(1)-RAM HTTP `206` seeking on playback
//!     while cryptographically rejecting header tampering, chunk swaps, reordering, and truncation.
//! - To grant access to a specific paying supporter (`member: ChannelId`), the creator's node
//!   performs X25519 Diffie-Hellman by converting both Ed25519 keys to Curve25519 Montgomery
//!   form (`SigningKey::to_scalar_bytes()` + `VerifyingKey::to_montgomery()`), derives a
//!   domain-separated 32-byte key-encryption key with `BLAKE3`, seals the tier key inside
//!   `MembershipPass.encrypted_tier_key`, and signs the pass in a `SignedEnvelope<MembershipPass>`.
//! - Only the intended `member` holding their private Ed25519 seed can unseal the tier key.

use std::path::Path;

use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use ed25519_dalek::{SigningKey, VerifyingKey};
use localpeer_proto::{ChannelId, MembershipPass, SignedEnvelope, SigningIdentity};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::NodeError;

/// Nonce width for `XChaCha20-Poly1305` (192 bits = 24 bytes).
const XNONCE_LEN: usize = 24;
/// Authentication tag width for Poly1305 (128 bits = 16 bytes).
pub const LPENC1_TAG_LEN: usize = 16;
/// Magic prefix identifying chunked random-access `LPENC1` media blobs.
pub const LPENC1_MAGIC: &[u8; 6] = b"LPENC1";
/// Fixed header size (bytes) for `LPENC1` chunked blobs.
pub const LPENC1_HEADER_LEN: usize = 44;
/// Default plaintext chunk size (256 KiB) — keeps seek latency fast and RAM < 1 MiB.
pub const LPENC1_DEFAULT_CHUNK_SIZE: u32 = 256 * 1024;
/// Minimum allowed `LPENC1` chunk size (4 KiB).
pub const LPENC1_MIN_CHUNK_SIZE: u32 = 4 * 1024;
/// Maximum allowed `LPENC1` chunk size (4 MiB) to bound per-chunk RAM allocation.
pub const LPENC1_MAX_CHUNK_SIZE: u32 = 4 * 1024 * 1024;

/// Parsed 44-byte `LPENC1` chunked AEAD container header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lpenc1Header {
    /// Plaintext byte length of every non-final chunk (`LPENC1_MIN_CHUNK_SIZE..=LPENC1_MAX_CHUNK_SIZE`).
    pub chunk_size: u32,
    /// Total unencrypted payload length in bytes.
    pub plaintext_len: u64,
    /// Per-file OS-CSPRNG 16-byte nonce prefix combined with `chunk_idx` (u64 LE).
    pub base_nonce: [u8; 16],
}

impl Lpenc1Header {
    /// Encode this header into its canonical 44-byte wire representation.
    pub fn encode(&self) -> [u8; LPENC1_HEADER_LEN] {
        let mut out = [0u8; LPENC1_HEADER_LEN];
        out[0..6].copy_from_slice(LPENC1_MAGIC);
        out[6..10].copy_from_slice(&self.chunk_size.to_le_bytes());
        out[10..18].copy_from_slice(&self.plaintext_len.to_le_bytes());
        out[18..34].copy_from_slice(&self.base_nonce);
        // out[34..44] remains zeroed reserved bytes.
        out
    }

    /// Parse and validate a 44-byte `LPENC1` container header.
    pub fn parse(bytes: &[u8]) -> Result<Self, NodeError> {
        if bytes.len() < LPENC1_HEADER_LEN {
            return Err(NodeError::Storage("LPENC1 header is truncated".to_string()));
        }
        if &bytes[0..6] != LPENC1_MAGIC {
            return Err(NodeError::Storage("invalid LPENC1 magic".to_string()));
        }
        let chunk_size = u32::from_le_bytes([bytes[6], bytes[7], bytes[8], bytes[9]]);
        if !(LPENC1_MIN_CHUNK_SIZE..=LPENC1_MAX_CHUNK_SIZE).contains(&chunk_size) {
            return Err(NodeError::Storage(format!(
                "invalid LPENC1 chunk_size {chunk_size}"
            )));
        }
        let plaintext_len = u64::from_le_bytes([
            bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15], bytes[16], bytes[17],
        ]);
        let mut base_nonce = [0u8; 16];
        base_nonce.copy_from_slice(&bytes[18..34]);
        if bytes[34..44].iter().any(|&b| b != 0) {
            return Err(NodeError::Storage(
                "non-zero reserved bytes in LPENC1 header".to_string(),
            ));
        }
        Ok(Self {
            chunk_size,
            plaintext_len,
            base_nonce,
        })
    }

    /// Total number of authenticated chunks (always at least `1` so 0-byte files authenticate header).
    pub fn chunk_count(&self) -> u64 {
        if self.plaintext_len == 0 {
            1
        } else {
            self.plaintext_len.div_ceil(u64::from(self.chunk_size))
        }
    }

    /// Exact expected byte length of the complete sealed `LPENC1` blob (checked for overflow).
    pub fn expected_sealed_len(&self) -> Option<u64> {
        let tags_bytes = self.chunk_count().checked_mul(LPENC1_TAG_LEN as u64)?;
        (LPENC1_HEADER_LEN as u64)
            .checked_add(self.plaintext_len)?
            .checked_add(tags_bytes)
    }

    /// Exact byte offset inside the sealed blob where chunk `chunk_idx` begins.
    pub fn chunk_sealed_offset(&self, chunk_idx: u64) -> Option<u64> {
        if chunk_idx >= self.chunk_count() {
            return None;
        }
        let sealed_stride = u64::from(self.chunk_size).checked_add(LPENC1_TAG_LEN as u64)?;
        let rel = chunk_idx.checked_mul(sealed_stride)?;
        (LPENC1_HEADER_LEN as u64).checked_add(rel)
    }

    /// Exact plaintext byte length of chunk `chunk_idx`.
    pub fn chunk_plaintext_len(&self, chunk_idx: u64) -> Option<usize> {
        let total_chunks = self.chunk_count();
        if chunk_idx >= total_chunks {
            return None;
        }
        if self.plaintext_len == 0 {
            return Some(0);
        }
        if chunk_idx + 1 < total_chunks {
            Some(self.chunk_size as usize)
        } else {
            let consumed = chunk_idx.checked_mul(u64::from(self.chunk_size))?;
            usize::try_from(self.plaintext_len.checked_sub(consumed)?).ok()
        }
    }

    fn chunk_nonce(&self, chunk_idx: u64) -> [u8; XNONCE_LEN] {
        let mut nonce = [0u8; XNONCE_LEN];
        nonce[0..16].copy_from_slice(&self.base_nonce);
        nonce[16..24].copy_from_slice(&chunk_idx.to_le_bytes());
        nonce
    }

    fn chunk_aad(&self, chunk_idx: u64, is_final: bool) -> [u8; LPENC1_HEADER_LEN + 9] {
        let mut aad = [0u8; LPENC1_HEADER_LEN + 9];
        aad[0..LPENC1_HEADER_LEN].copy_from_slice(&self.encode());
        aad[LPENC1_HEADER_LEN..LPENC1_HEADER_LEN + 8].copy_from_slice(&chunk_idx.to_le_bytes());
        aad[LPENC1_HEADER_LEN + 8] = u8::from(is_final);
        aad
    }
}

/// Encrypt one `LPENC1` chunk binding header, chunk index, and `is_final` flag via AAD.
pub fn encrypt_lpenc1_chunk(
    tier_key: &[u8; 32],
    header: &Lpenc1Header,
    chunk_idx: u64,
    is_final: bool,
    plaintext: &[u8],
) -> Result<Vec<u8>, NodeError> {
    let expected_pt = header
        .chunk_plaintext_len(chunk_idx)
        .ok_or_else(|| NodeError::Storage(format!("chunk index {chunk_idx} out of bounds")))?;
    if plaintext.len() != expected_pt {
        return Err(NodeError::Storage(format!(
            "LPENC1 chunk {chunk_idx} length mismatch: expected {expected_pt}, got {}",
            plaintext.len()
        )));
    }
    let expected_final = chunk_idx + 1 == header.chunk_count();
    if is_final != expected_final {
        return Err(NodeError::Storage("LPENC1 chunk is_final flag mismatch".to_string()));
    }
    let cipher = XChaCha20Poly1305::new(tier_key.into());
    let nonce_bytes = header.chunk_nonce(chunk_idx);
    let aad = header.chunk_aad(chunk_idx, is_final);
    cipher
        .encrypt(
            XNonce::from_slice(&nonce_bytes),
            Payload {
                msg: plaintext,
                aad: &aad,
            },
        )
        .map_err(|_| NodeError::Storage("LPENC1 chunk encrypt failed".to_string()))
}

/// Decrypt and authenticate one `LPENC1` chunk against header, index, and `is_final` AAD.
pub fn decrypt_lpenc1_chunk(
    tier_key: &[u8; 32],
    header: &Lpenc1Header,
    chunk_idx: u64,
    is_final: bool,
    ciphertext: &[u8],
) -> Result<Vec<u8>, NodeError> {
    let expected_pt = header
        .chunk_plaintext_len(chunk_idx)
        .ok_or_else(|| NodeError::Storage(format!("chunk index {chunk_idx} out of bounds")))?;
    let expected_ct = expected_pt.saturating_add(LPENC1_TAG_LEN);
    if ciphertext.len() != expected_ct {
        return Err(NodeError::Storage(format!(
            "LPENC1 ciphertext chunk {chunk_idx} length mismatch: expected {expected_ct}, got {}",
            ciphertext.len()
        )));
    }
    let expected_final = chunk_idx + 1 == header.chunk_count();
    if is_final != expected_final {
        return Err(NodeError::Storage("LPENC1 chunk is_final flag mismatch".to_string()));
    }
    let cipher = XChaCha20Poly1305::new(tier_key.into());
    let nonce_bytes = header.chunk_nonce(chunk_idx);
    let aad = header.chunk_aad(chunk_idx, is_final);
    cipher
        .decrypt(
            XNonce::from_slice(&nonce_bytes),
            Payload {
                msg: ciphertext,
                aad: &aad,
            },
        )
        .map_err(|_| {
            NodeError::Storage(
                "LPENC1 chunk decrypt failed (bad key, wrong order, or tampered data)".to_string(),
            )
        })
}

/// Stream-encrypt a local file into an `LPENC1` chunked AEAD file in O(1) RAM.
///
/// Why O(1) streaming: a 4 GiB 4K supporter video uses only ~512 KiB of RAM during publish
/// instead of loading the entire plaintext + ciphertext into heap memory.
pub async fn encrypt_file_to_lpenc1(
    input_path: &Path,
    output_path: &Path,
    tier_key: &[u8; 32],
    base_nonce: [u8; 16],
    chunk_size: u32,
) -> Result<Lpenc1Header, NodeError> {
    if !(LPENC1_MIN_CHUNK_SIZE..=LPENC1_MAX_CHUNK_SIZE).contains(&chunk_size) {
        return Err(NodeError::Storage(format!(
            "invalid LPENC1 chunk_size {chunk_size}"
        )));
    }
    if let Some(parent) = output_path.parent() {
        tokio::fs::create_dir_all(parent)
            .await
            .map_err(|e| NodeError::Storage(format!("create LPENC1 parent dir: {e}")))?;
    }
    let meta = tokio::fs::metadata(input_path)
        .await
        .map_err(|e| NodeError::Storage(format!("stat member media file: {e}")))?;
    let plaintext_len = meta.len();
    let header = Lpenc1Header {
        chunk_size,
        plaintext_len,
        base_nonce,
    };

    let mut input = tokio::fs::File::open(input_path)
        .await
        .map_err(|e| NodeError::Storage(format!("open member media file: {e}")))?;
    let mut output = tokio::fs::File::create(output_path)
        .await
        .map_err(|e| NodeError::Storage(format!("create LPENC1 output file: {e}")))?;

    let write_res = async {
        output
            .write_all(&header.encode())
            .await
            .map_err(|e| NodeError::Storage(format!("write LPENC1 header: {e}")))?;

        let total_chunks = header.chunk_count();
        let mut buf = vec![0u8; chunk_size as usize];
        let mut total_read = 0u64;

        for chunk_idx in 0..total_chunks {
            let want = header.chunk_plaintext_len(chunk_idx).ok_or_else(|| {
                NodeError::Storage("LPENC1 chunk index arithmetic overflow".to_string())
            })?;
            if want > 0 {
                input
                    .read_exact(&mut buf[..want])
                    .await
                    .map_err(|e| NodeError::Storage(format!("read member media chunk: {e}")))?;
            }
            total_read = total_read.saturating_add(want as u64);
            let is_final = chunk_idx + 1 == total_chunks;
            let sealed_chunk =
                encrypt_lpenc1_chunk(tier_key, &header, chunk_idx, is_final, &buf[..want])?;
            output
                .write_all(&sealed_chunk)
                .await
                .map_err(|e| NodeError::Storage(format!("write LPENC1 chunk: {e}")))?;
        }

        // Verify the source file did not grow or shrink mid-encryption.
        let mut trailing = [0u8; 1];
        let extra = input
            .read(&mut trailing)
            .await
            .map_err(|e| NodeError::Storage(format!("check trailing bytes: {e}")))?;
        if extra != 0 || total_read != plaintext_len {
            return Err(NodeError::Storage(
                "member media file size changed while encrypting".to_string(),
            ));
        }

        output
            .flush()
            .await
            .map_err(|e| NodeError::Storage(format!("flush LPENC1 output: {e}")))?;
        Ok::<Lpenc1Header, NodeError>(header)
    }
    .await;

    if write_res.is_err() {
        drop(output);
        let _ = tokio::fs::remove_file(output_path).await;
    }
    write_res
}

/// Decrypt an entire in-memory `LPENC1` buffer sequentially, rejecting truncation or tampering.
pub fn decrypt_lpenc1_slice(tier_key: &[u8; 32], sealed: &[u8]) -> Result<Vec<u8>, NodeError> {
    let header = Lpenc1Header::parse(sealed)?;
    let expected_len = header
        .expected_sealed_len()
        .ok_or_else(|| NodeError::Storage("LPENC1 sealed length overflow".to_string()))?;
    if sealed.len() as u64 != expected_len {
        return Err(NodeError::Storage(format!(
            "LPENC1 container length mismatch: expected {expected_len}, got {}",
            sealed.len()
        )));
    }
    let out_cap = usize::try_from(header.plaintext_len)
        .map_err(|_| NodeError::Storage("LPENC1 plaintext exceeds addressable memory".to_string()))?;
    let mut plaintext = Vec::with_capacity(out_cap);
    let total_chunks = header.chunk_count();
    let mut offset = LPENC1_HEADER_LEN;

    for chunk_idx in 0..total_chunks {
        let pt_len = header
            .chunk_plaintext_len(chunk_idx)
            .ok_or_else(|| NodeError::Storage("LPENC1 chunk index overflow".to_string()))?;
        let ct_len = pt_len.saturating_add(LPENC1_TAG_LEN);
        let end = offset.saturating_add(ct_len);
        let is_final = chunk_idx + 1 == total_chunks;
        let dec = decrypt_lpenc1_chunk(tier_key, &header, chunk_idx, is_final, &sealed[offset..end])?;
        plaintext.extend_from_slice(&dec);
        offset = end;
    }
    Ok(plaintext)
}

/// Encrypts a small member blob payload under a 32-byte `tier_key` using single-shot `XChaCha20-Poly1305`.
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

/// Decrypts a member blob encrypted by either `LPENC1` chunked streaming framing or legacy
/// single-shot `encrypt_member_blob`.
pub fn decrypt_member_blob(tier_key: &[u8; 32], sealed: &[u8]) -> Result<Vec<u8>, NodeError> {
    if sealed.len() >= LPENC1_HEADER_LEN && &sealed[..6] == LPENC1_MAGIC {
        // Parse header first: if it parses as valid `LPENC1`, fail closed inside `decrypt_lpenc1_slice`
        // so tampered chunked blobs never fall through. Only fall back on header-parse failure in
        // the 2^-48 event a random legacy 24-byte nonce begins with `b"LPENC1"`.
        if Lpenc1Header::parse(sealed).is_ok() {
            return decrypt_lpenc1_slice(tier_key, sealed);
        }
    }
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
