//! Zero-Server Encrypted Multi-Device Sync (`.lpsync` bundles, 60-second ephemeral P2P
//! pairing with 4-digit visual SAS verification, and revocable `DeviceSubKeyGrant` registry).
//!
//! Why this works with zero central account servers:
//! 1. **Encrypted `.lpsync` Bundles:** Serializes subscriptions, playlists, watch-later,
//!    watch history, signed supporter `MembershipPass`es, local safety policy, and device
//!    sub-key grants, then encrypts the payload with `XChaCha20-Poly1305` under a salted
//!    65,536-round BLAKE3 key. Never exports the user's root `LP1-...` Ed25519 private seed.
//! 2. **60-Second Ephemeral P2P Pairing:** Pins a one-time `XChaCha20-Poly1305`-sealed sync
//!    bundle directly into `iroh-blobs` for 60 seconds and emits a compact `LPPAIR1-...` code
//!    plus a deterministic 4-digit visual SAS code (`compute_pairing_sas_digits`). The joining
//!    device fetches the encrypted blob directly from the host over `iroh 1.5` QUIC, confirms
//!    the 4-digit code, decrypts, and merges all library state idempotently.
//! 3. **Revocable Viewer Sub-Keys:** Keeps the root creator identity strictly on the primary
//!    workstation while authorizing secondary devices via signed `DeviceSubKeyGrant` entries
//!    that can be revoked individually in one click (`seq + 1, revoked = true`).

use std::path::Path;

use localpeer_proto::{
    BlobHash, ChannelId, DeviceSubKeyGrant, DeviceSubKeyRole, MembershipPass, SignedEnvelope,
    compute_pairing_sas_digits, derive_sync_bundle_key, is_device_grant_active,
};
use serde::{Deserialize, Serialize};

use crate::{
    LocalSafetyPolicy, NodeError, decrypt_member_blob, encrypt_member_blob, hex_decode, hex_encode,
    iroh_secret_key_random,
};

/// Filename inside `<data_dir>` storing signed revocable `DeviceSubKeyGrant` envelopes.
pub const DEVICE_GRANTS_FILENAME: &str = "device_grants.json";

/// Magic identifier stamped on every `.lpsync` encrypted bundle file.
pub const LPSYNC_MAGIC: &str = "localpeer-sync-v1";

/// Prefix for short-lived 60-second P2P device pairing codes.
pub const LPPAIR_PREFIX: &str = "LPPAIR1-";

/// Strict 60-second expiry window for ephemeral P2P device pairing codes.
pub const EPHEMERAL_PAIRING_TTL_SECS: u64 = 60;

/// Single playlist snapshot inside a `SyncBundlePayload`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SyncPlaylistEntry {
    pub playlist_id: String,
    pub owner_hex: String,
    pub title: String,
    pub description: String,
    pub created_at: u64,
    pub updated_at: u64,
    /// Ordered `(creator_hex, slug)` items in this playlist.
    pub items: Vec<(String, String)>,
}

/// Decrypted multi-device library snapshot (never contains root `identity.key` private bytes).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SyncBundlePayload {
    pub version: u16,
    pub source_channel: String,
    pub exported_at: u64,
    #[serde(default)]
    pub subscriptions: Vec<String>,
    #[serde(default)]
    pub playlists: Vec<SyncPlaylistEntry>,
    #[serde(default)]
    pub watch_later: Vec<(String, String, u64)>,
    #[serde(default)]
    pub watch_history: Vec<(String, String, u64, u64)>,
    #[serde(default)]
    pub membership_passes: Vec<SignedEnvelope<MembershipPass>>,
    #[serde(default)]
    pub safety_policy: Option<LocalSafetyPolicy>,
    #[serde(default)]
    pub device_grants: Vec<SignedEnvelope<DeviceSubKeyGrant>>,
}

/// Authenticated `XChaCha20-Poly1305` encrypted `.lpsync` envelope safe to save, email, or
/// transfer over LAN/cloud storage without revealing viewing history or passes.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EncryptedSyncBundle {
    pub magic: String,
    pub source_channel: String,
    pub created_at: u64,
    pub salt_hex: String,
    pub ciphertext_hex: String,
}

/// Summary returned after importing an `.lpsync` bundle or redeeming a P2P pairing code.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SyncBundleImportReport {
    pub source_channel: String,
    pub subscriptions_merged: usize,
    pub playlists_merged: usize,
    pub watch_later_merged: usize,
    pub watch_history_merged: usize,
    pub membership_passes_merged: usize,
    pub device_grants_merged: usize,
    pub safety_policy_merged: bool,
}

/// Compact payload encoded inside a 60-second `LPPAIR1-...` ephemeral pairing token.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EphemeralPairingPayload {
    /// Host node's 64-hex `ChannelId`.
    pub host_channel: String,
    /// Host node's direct `iroh` EndpointAddr JSON ticket so the peer can dial immediately.
    pub host_peer_ticket: String,
    /// BLAKE3 hash of the `XChaCha20-Poly1305`-sealed `.lpsync` bundle pinned in `iroh-blobs`.
    pub bundle_blob: String,
    /// 32-byte one-time ephemeral secret (64 hex chars) used to decrypt the sealed bundle & derive SAS.
    pub pairing_secret_hex: String,
    /// Friendly label assigned to the secondary device.
    pub device_name: String,
    /// Intended role (`viewer_sync` or `seedbox_mirror`).
    pub role: DeviceSubKeyRole,
    /// Unix timestamp (seconds) after which this pairing token MUST be rejected.
    pub expires_at: u64,
}

/// Pairing offer returned to the host UI/CLI when starting a 60-second device pairing session.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EphemeralPairingOffer {
    /// Encoded `LPPAIR1-...` token to paste or scan as QR on the second device.
    pub pairing_code: String,
    /// 4-digit visual verification SAS code (`"0000"`..`"9999"`) displayed on both screens.
    pub sas_code: String,
    /// Unix timestamp (seconds) when this pairing offer expires (`now + 60`).
    pub expires_at: u64,
    /// BLAKE3 blob hash of the encrypted `.lpsync` bundle staged in `iroh-blobs`.
    pub bundle_blob: String,
}

/// Result returned on the joining device after redeeming a 60-second pairing code over `iroh 1.5`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PairingRedeemReport {
    /// Host node's 64-hex `ChannelId`.
    pub host_channel: String,
    /// Independently computed 4-digit SAS code matching the host screen.
    pub sas_code: String,
    /// Counts of merged library items.
    pub import_report: SyncBundleImportReport,
}

/// Encrypts `payload` into an authenticated `.lpsync` envelope using a fresh 16-byte salt,
/// 65,536-round BLAKE3 KDF, and 24-byte `XNonce` with `XChaCha20-Poly1305`.
pub fn seal_sync_bundle(
    payload: &SyncBundlePayload,
    passphrase: &str,
) -> Result<EncryptedSyncBundle, NodeError> {
    if passphrase.trim().len() < 4 {
        return Err(NodeError::Storage(
            "Sync passphrase must be at least 4 characters".into(),
        ));
    }
    let rand_a = iroh_secret_key_random();
    let rand_b = iroh_secret_key_random();
    let mut salt = [0u8; 16];
    salt.copy_from_slice(&rand_a[..16]);
    let mut nonce = [0u8; 24];
    nonce.copy_from_slice(&rand_b[..24]);

    let key = derive_sync_bundle_key(&salt, passphrase);
    let plaintext = serde_json::to_vec(payload)
        .map_err(|e| NodeError::Storage(format!("serialize sync bundle payload: {e}")))?;
    let sealed = encrypt_member_blob(&key, nonce, &plaintext)?;

    Ok(EncryptedSyncBundle {
        magic: LPSYNC_MAGIC.to_string(),
        source_channel: payload.source_channel.clone(),
        created_at: payload.exported_at,
        salt_hex: hex_encode(&salt),
        ciphertext_hex: hex_encode(&sealed),
    })
}

/// Decrypts and authenticates an `.lpsync` envelope using `passphrase`.
pub fn open_sync_bundle(
    bundle: &EncryptedSyncBundle,
    passphrase: &str,
) -> Result<SyncBundlePayload, NodeError> {
    if bundle.magic != LPSYNC_MAGIC {
        return Err(NodeError::Storage(format!(
            "unsupported .lpsync magic: {}",
            bundle.magic
        )));
    }
    let salt_vec = hex_decode(&bundle.salt_hex)
        .map_err(|_| NodeError::Storage("invalid .lpsync salt hex".into()))?;
    if salt_vec.len() != 16 {
        return Err(NodeError::Storage("invalid .lpsync salt length".into()));
    }
    let mut salt = [0u8; 16];
    salt.copy_from_slice(&salt_vec);

    let sealed = hex_decode(&bundle.ciphertext_hex)
        .map_err(|_| NodeError::Storage("invalid .lpsync ciphertext hex".into()))?;
    let key = derive_sync_bundle_key(&salt, passphrase);
    let plaintext = decrypt_member_blob(&key, &sealed)
        .map_err(|_| NodeError::Storage("wrong passphrase or corrupted .lpsync bundle".into()))?;
    let payload: SyncBundlePayload = serde_json::from_slice(&plaintext)
        .map_err(|e| NodeError::Storage(format!("parse decrypted .lpsync payload: {e}")))?;
    // Verify the unauthenticated outer header matches the authenticated inner payload so an
    // attacker cannot spoof `source_channel` metadata on an encrypted `.lpsync` wrapper.
    if !payload
        .source_channel
        .eq_ignore_ascii_case(&bundle.source_channel)
    {
        return Err(NodeError::Storage(
            "mismatched source_channel between .lpsync envelope and decrypted payload".into(),
        ));
    }
    Ok(payload)
}

/// Encodes an `EphemeralPairingPayload` into a portable `LPPAIR1-...` token string.
pub fn encode_pairing_code(payload: &EphemeralPairingPayload) -> Result<String, NodeError> {
    let raw = serde_json::to_vec(payload)
        .map_err(|e| NodeError::Storage(format!("serialize pairing payload: {e}")))?;
    Ok(format!("{LPPAIR_PREFIX}{}", hex_encode(&raw)))
}

/// Decodes an `LPPAIR1-...` token string back into an `EphemeralPairingPayload`.
pub fn decode_pairing_code(code: &str) -> Result<EphemeralPairingPayload, NodeError> {
    let trimmed = code.trim();
    let hex_body = trimmed.strip_prefix(LPPAIR_PREFIX).ok_or_else(|| {
        NodeError::Storage(format!("pairing code must start with {LPPAIR_PREFIX}"))
    })?;
    let raw = hex_decode(hex_body)
        .map_err(|_| NodeError::Storage("invalid pairing code hex encoding".into()))?;
    serde_json::from_slice(&raw)
        .map_err(|e| NodeError::Storage(format!("invalid pairing code payload: {e}")))
}

/// Computes the 4-digit visual SAS code for an `EphemeralPairingPayload`.
pub fn pairing_payload_sas(payload: &EphemeralPairingPayload) -> Result<String, NodeError> {
    let host = ChannelId::from_hex(&payload.host_channel)?;
    let blob = BlobHash::from_hex(&payload.bundle_blob)?;
    let secret_vec = hex_decode(&payload.pairing_secret_hex)
        .map_err(|_| NodeError::Storage("invalid pairing secret hex".into()))?;
    if secret_vec.len() != 32 {
        return Err(NodeError::Storage("pairing secret must be 32 bytes".into()));
    }
    let mut secret = [0u8; 32];
    secret.copy_from_slice(&secret_vec);
    Ok(compute_pairing_sas_digits(&host, blob.as_bytes(), &secret))
}

/// Loads all verified `DeviceSubKeyGrant` envelopes persisted in `<data_dir>/device_grants.json`,
/// deduplicating by `(root_channel, device_key)` to keep strictly the highest verified `seq`.
pub fn load_device_grants(data_dir: &Path) -> Vec<SignedEnvelope<DeviceSubKeyGrant>> {
    let path = data_dir.join(DEVICE_GRANTS_FILENAME);
    let Ok(raw) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let parsed: Vec<SignedEnvelope<DeviceSubKeyGrant>> =
        serde_json::from_str(&raw).unwrap_or_default();
    let mut deduped = Vec::new();
    for grant in parsed {
        let _ = upsert_device_grant(&mut deduped, grant);
    }
    deduped
}

/// Atomically persists `DeviceSubKeyGrant` envelopes into `<data_dir>/device_grants.json`
/// (`0600` on Unix).
pub fn save_device_grants(
    data_dir: &Path,
    grants: &[SignedEnvelope<DeviceSubKeyGrant>],
) -> Result<(), NodeError> {
    let path = data_dir.join(DEVICE_GRANTS_FILENAME);
    let raw = serde_json::to_string_pretty(grants)
        .map_err(|e| NodeError::Storage(format!("serialize device_grants.json: {e}")))?;
    crate::atomic_write_file(&path, raw.as_bytes(), true)
}

/// Merges a verified `DeviceSubKeyGrant` into `grants`, keeping the highest `seq` per
/// `(root_channel, device_key)` so revocations (`seq + 1, revoked = true`) deterministically win.
pub fn upsert_device_grant(
    grants: &mut Vec<SignedEnvelope<DeviceSubKeyGrant>>,
    incoming: SignedEnvelope<DeviceSubKeyGrant>,
) -> Result<bool, NodeError> {
    incoming.verify()?;
    if incoming.author != incoming.payload.root_channel {
        return Err(NodeError::Storage(
            "DeviceSubKeyGrant signer does not match root_channel".into(),
        ));
    }
    if let Some(pos) = grants.iter().position(|g| {
        g.payload.root_channel == incoming.payload.root_channel
            && g.payload.device_key == incoming.payload.device_key
    }) {
        if incoming.payload.seq > grants[pos].payload.seq {
            grants[pos] = incoming;
            return Ok(true);
        }
        return Ok(false);
    }
    grants.push(incoming);
    Ok(true)
}

/// Returns `true` if `device_key`'s **highest-`seq` verified grant** from `root_channel` is
/// currently active and unrevoked.
///
/// Why we take `max_by_key(seq)` instead of `.any(is_active)`:
/// If a caller passes an un-deduplicated slice containing both an older active grant (`seq = 1`)
/// and a newer revocation (`seq = 2, revoked = true`), `.any()` would bypass the revocation!
/// Evaluating strictly the highest verified `seq` guarantees revocations always win.
pub fn is_device_authorized(
    grants: &[SignedEnvelope<DeviceSubKeyGrant>],
    root_channel: &ChannelId,
    device_key: &ChannelId,
    now_unix: u64,
) -> bool {
    grants
        .iter()
        .filter(|g| {
            g.payload.root_channel == *root_channel
                && g.payload.device_key == *device_key
                && g.author == *root_channel
                && g.verify().is_ok()
        })
        .max_by_key(|g| g.payload.seq)
        .is_some_and(|latest| is_device_grant_active(latest, now_unix))
}

/// Returns `true` if `remote_channel` is authorized to issue authenticated `irpc 1.0` remote
/// seedbox control RPCs (`LOCALPEER_RPC_ALPN`) against `local_channel`.
///
/// Why both grant directions are checked with strict `SeedboxMirror` least privilege:
/// - Same key (`remote_channel == local_channel`) is always allowed (e.g., loopback or mirrored root).
/// - A creator's workstation grants a `SeedboxMirror` sub-key to its 24/7 seedbox (`root = workstation,
///   device = seedbox`) OR a seedbox grants a `SeedboxMirror` sub-key to a workstation controller
///   (`root = seedbox, device = workstation`).
/// - `ViewerSync` sub-keys are intentionally denied so a living-room tablet cannot reconfigure
///   pin budgets, upload caps, or mirrored channels on a creator's seedbox.
/// - Evaluating strictly the highest verified `seq` per `(root_channel, device_key)` pair ensures
///   a revocation (`seq + 1, revoked = true`) takes effect immediately even mid-session.
pub fn is_seedbox_rpc_authorized(
    grants: &[SignedEnvelope<DeviceSubKeyGrant>],
    local_channel: &ChannelId,
    remote_channel: &ChannelId,
    now_unix: u64,
) -> bool {
    if remote_channel == local_channel {
        return true;
    }
    let has_active_seedbox_grant = |root: &ChannelId, device: &ChannelId| -> bool {
        grants
            .iter()
            .filter(|g| {
                g.payload.root_channel == *root
                    && g.payload.device_key == *device
                    && g.author == *root
                    && g.verify().is_ok()
            })
            .max_by_key(|g| g.payload.seq)
            .is_some_and(|latest| {
                latest.payload.role == DeviceSubKeyRole::SeedboxMirror
                    && is_device_grant_active(latest, now_unix)
            })
    };
    has_active_seedbox_grant(local_channel, remote_channel)
        || has_active_seedbox_grant(remote_channel, local_channel)
}
