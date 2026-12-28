//! OS-native credential store protection for the creator's 32-byte Ed25519 identity seed.
//!
//! Why this module exists (`TODO(M2)`):
//! A plaintext `<vault>/identity.key` is convenient and required for headless Docker/NAS
//! seedboxes, but on desktop OSes (Windows Credential Manager, macOS Keychain, Linux keyutils)
//! storing the Ed25519 secret seed inside the OS keyring ensures a copied vault folder or cloud
//! backup alone cannot hijack a creator's channel identity.
//!
//! Design invariants:
//! - Zero central servers and 100% backward compatibility with existing `identity.key` vaults.
//! - Headless/CI environments automatically fall back cleanly to `0600` `identity.key` when the
//!   OS keyring is unavailable or `LOCALPEER_DISABLE_KEYRING=1` is set.
//! - Tests use `MemoryKeyringBackend` so running `cargo test` never mutates host credentials.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use localpeer_node::NodeError;
use localpeer_proto::SigningIdentity;
use serde::{Deserialize, Serialize};

/// Service name registered inside Windows Credential Manager / macOS Keychain / Linux keyutils.
pub const KEYRING_SERVICE: &str = "io.github.ricafort.localpeer";

/// Non-secret JSON marker file stored in `<vault>/identity.keyring` when the seed lives in the OS keyring.
pub const KEYRING_MARKER_FILE: &str = "identity.keyring";

/// Plaintext fallback key filename (created with `0600` permissions on Unix).
pub const IDENTITY_KEY_FILE: &str = "identity.key";

/// Controls whether newly created vaults attempt OS keyring storage first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdentityStorageMode {
    /// Always use `<vault>/identity.key` (default for temp-dir tests and headless Docker seedboxes).
    FileOnly,
    /// Prefer the OS keyring; fall back cleanly to `0600` `identity.key` when unavailable.
    OsKeyringWithFallback,
}

/// Non-secret JSON pointer written to `<vault>/identity.keyring`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct KeyringMarker {
    service: String,
    account: String,
    channel_id: String,
}

/// Public, non-secret status summary exposed to CLI (`localpeerd identity-status`) and Studio UI.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct IdentityStorageInfo {
    /// Human-readable backend identifier (e.g. `"os-keyring"`, `"file-0600"`, `"uninitialized"`).
    pub backend: String,
    /// `true` when the active Ed25519 seed is stored inside the OS keyring rather than on disk.
    pub protected_in_keyring: bool,
    /// Public 64-hex `ChannelId` when initialized.
    pub channel_id: Option<String>,
    /// Vault-scoped keyring account name when `protected_in_keyring` is `true`.
    pub account: Option<String>,
    /// `true` when `<vault>/identity.key` exists on disk.
    pub key_file_present: bool,
    /// `true` when `LOCALPEER_DISABLE_KEYRING=1` disables keyring migration/creation.
    pub keyring_disabled_by_env: bool,
}

/// Abstraction over credential storage so unit tests stay 100% isolated from the host OS keyring.
pub trait KeyringBackend: Send + Sync {
    fn backend_name(&self) -> &'static str;
    fn get_secret(&self, service: &str, account: &str) -> Result<Option<String>, NodeError>;
    fn set_secret(&self, service: &str, account: &str, secret: &str) -> Result<(), NodeError>;
    fn delete_secret(&self, service: &str, account: &str) -> Result<(), NodeError>;
}

/// Production backend delegating directly to Windows Credential Manager, macOS Keychain, or Linux keyutils.
#[derive(Clone, Copy, Debug, Default)]
pub struct OsKeyringBackend;

impl KeyringBackend for OsKeyringBackend {
    fn backend_name(&self) -> &'static str {
        "os-keyring"
    }

    fn get_secret(&self, service: &str, account: &str) -> Result<Option<String>, NodeError> {
        let entry = keyring::Entry::new(service, account)
            .map_err(|e| NodeError::Storage(format!("keyring entry init: {e}")))?;
        match entry.get_password() {
            Ok(val) => Ok(Some(val)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(NodeError::Storage(format!("keyring read failed: {e}"))),
        }
    }

    fn set_secret(&self, service: &str, account: &str, secret: &str) -> Result<(), NodeError> {
        let entry = keyring::Entry::new(service, account)
            .map_err(|e| NodeError::Storage(format!("keyring entry init: {e}")))?;
        entry
            .set_password(secret)
            .map_err(|e| NodeError::Storage(format!("keyring write failed: {e}")))
    }

    fn delete_secret(&self, service: &str, account: &str) -> Result<(), NodeError> {
        let entry = keyring::Entry::new(service, account)
            .map_err(|e| NodeError::Storage(format!("keyring entry init: {e}")))?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(NodeError::Storage(format!("keyring delete failed: {e}"))),
        }
    }
}

/// In-memory test double for `KeyringBackend` so offline tests never touch host credentials.
#[derive(Clone, Debug, Default)]
pub struct MemoryKeyringBackend {
    entries: Arc<Mutex<HashMap<(String, String), String>>>,
    fail_with: Option<String>,
}

impl MemoryKeyringBackend {
    pub fn new() -> Self {
        Self::default()
    }

    /// Construct a backend that simulates a headless environment where the OS keyring is unavailable.
    pub fn unavailable(reason: impl Into<String>) -> Self {
        Self {
            entries: Arc::new(Mutex::new(HashMap::new())),
            fail_with: Some(reason.into()),
        }
    }

    pub fn entry_count(&self) -> usize {
        self.entries.lock().map(|m| m.len()).unwrap_or(0)
    }
}

impl KeyringBackend for MemoryKeyringBackend {
    fn backend_name(&self) -> &'static str {
        "memory-keyring"
    }

    fn get_secret(&self, service: &str, account: &str) -> Result<Option<String>, NodeError> {
        if let Some(msg) = &self.fail_with {
            return Err(NodeError::Storage(msg.clone()));
        }
        let guard = self
            .entries
            .lock()
            .map_err(|_| NodeError::Storage("memory keyring lock poisoned".to_string()))?;
        Ok(guard.get(&(service.to_string(), account.to_string())).cloned())
    }

    fn set_secret(&self, service: &str, account: &str, secret: &str) -> Result<(), NodeError> {
        if let Some(msg) = &self.fail_with {
            return Err(NodeError::Storage(msg.clone()));
        }
        let mut guard = self
            .entries
            .lock()
            .map_err(|_| NodeError::Storage("memory keyring lock poisoned".to_string()))?;
        guard.insert((service.to_string(), account.to_string()), secret.to_string());
        Ok(())
    }

    fn delete_secret(&self, service: &str, account: &str) -> Result<(), NodeError> {
        if let Some(msg) = &self.fail_with {
            return Err(NodeError::Storage(msg.clone()));
        }
        let mut guard = self
            .entries
            .lock()
            .map_err(|_| NodeError::Storage("memory keyring lock poisoned".to_string()))?;
        guard.remove(&(service.to_string(), account.to_string()));
        Ok(())
    }
}

pub(crate) fn is_keyring_disabled_by_env() -> bool {
    matches!(
        std::env::var("LOCALPEER_DISABLE_KEYRING")
            .ok()
            .as_deref()
            .map(str::trim),
        Some("1") | Some("true") | Some("TRUE") | Some("yes") | Some("YES")
    )
}

pub(crate) fn is_keyring_preferred_by_env() -> bool {
    if is_keyring_disabled_by_env() {
        return false;
    }
    matches!(
        std::env::var("LOCALPEER_USE_KEYRING")
            .ok()
            .as_deref()
            .map(str::trim),
        Some("1") | Some("true") | Some("TRUE") | Some("yes") | Some("YES")
    )
}

/// Deterministic vault-scoped keyring account name so multiple LocalPeer vaults coexist cleanly.
pub fn vault_keyring_account(vault_dir: &Path) -> String {
    let canonical = std::fs::canonicalize(vault_dir).unwrap_or_else(|_| vault_dir.to_path_buf());
    let hex = localpeer_proto::BlobHash::of_bytes(canonical.to_string_lossy().as_bytes()).to_hex();
    format!("vault-{}", &hex[..16])
}

fn encode_hex_32(bytes: &[u8; 32]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn decode_hex_32(s: &str) -> Result<[u8; 32], NodeError> {
    let s = s.trim();
    if s.len() != 64 {
        return Err(NodeError::Storage(
            "keyring identity seed must be exactly 64 hex chars".to_string(),
        ));
    }
    let bytes = s.as_bytes();
    let mut out = [0u8; 32];
    for i in 0..32 {
        let hi = hex_nibble(bytes[i * 2])?;
        let lo = hex_nibble(bytes[i * 2 + 1])?;
        out[i] = (hi << 4) | lo;
    }
    Ok(out)
}

fn hex_nibble(b: u8) -> Result<u8, NodeError> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err(NodeError::Storage(
            "keyring identity seed contains invalid hex character".to_string(),
        )),
    }
}

fn read_marker(vault_dir: &Path) -> Result<Option<KeyringMarker>, NodeError> {
    let marker_path = vault_dir.join(KEYRING_MARKER_FILE);
    if !marker_path.exists() {
        return Ok(None);
    }
    let raw = std::fs::read_to_string(&marker_path)
        .map_err(|e| NodeError::Storage(format!("read {KEYRING_MARKER_FILE}: {e}")))?;
    let marker: KeyringMarker = serde_json::from_str(&raw)
        .map_err(|e| NodeError::Storage(format!("parse {KEYRING_MARKER_FILE}: {e}")))?;
    Ok(Some(marker))
}

fn write_marker(vault_dir: &Path, marker: &KeyringMarker) -> Result<(), NodeError> {
    let marker_path = vault_dir.join(KEYRING_MARKER_FILE);
    let json = serde_json::to_vec_pretty(marker)
        .map_err(|e| NodeError::Storage(format!("serialize {KEYRING_MARKER_FILE}: {e}")))?;
    localpeer_node::atomic_write_file(&marker_path, &json, false)
}

/// Inspect `<vault>` without exposing any secret key material or prompting the OS keyring.
pub fn inspect_identity_storage(vault_dir: &Path) -> IdentityStorageInfo {
    let key_file_present = vault_dir.join(IDENTITY_KEY_FILE).exists();
    let keyring_disabled_by_env = is_keyring_disabled_by_env();
    match read_marker(vault_dir) {
        Ok(Some(marker)) => IdentityStorageInfo {
            backend: "os-keyring".to_string(),
            protected_in_keyring: true,
            channel_id: Some(marker.channel_id),
            account: Some(marker.account),
            key_file_present,
            keyring_disabled_by_env,
        },
        _ if key_file_present => {
            let channel_id = std::fs::read(vault_dir.join(IDENTITY_KEY_FILE))
                .ok()
                .and_then(|raw| <[u8; 32]>::try_from(raw).ok())
                .map(|mut seed| {
                    let id = SigningIdentity::from_seed(seed).channel_id().to_hex();
                    seed.fill(0);
                    id
                });
            IdentityStorageInfo {
                backend: "file-0600".to_string(),
                protected_in_keyring: false,
                channel_id,
                account: None,
                key_file_present: true,
                keyring_disabled_by_env,
            }
        }
        _ => IdentityStorageInfo {
            backend: "uninitialized".to_string(),
            protected_in_keyring: false,
            channel_id: None,
            account: None,
            key_file_present: false,
            keyring_disabled_by_env,
        },
    }
}

/// Load or generate a vault's `SigningIdentity` using the given `mode` and `backend`.
///
/// Resolution order:
/// 1. If `<vault>/identity.keyring` exists, load the seed from `backend` and verify its
///    derived `ChannelId` matches the marker (detecting tampering or wrong-account entries).
/// 2. Else if `<vault>/identity.key` exists, load the 32-byte seed directly (100% backward compatible).
/// 3. Else generate a new OS-CSPRNG seed; store in `backend` when `mode == OsKeyringWithFallback`,
///    falling back gracefully to `0600` `identity.key` if the keyring is unavailable.
pub fn load_or_create_identity_with_backend(
    vault_dir: &Path,
    mode: IdentityStorageMode,
    backend: &dyn KeyringBackend,
) -> Result<SigningIdentity, NodeError> {
    std::fs::create_dir_all(vault_dir)
        .map_err(|e| NodeError::Storage(format!("create vault dir: {e}")))?;

    if let Some(marker) = read_marker(vault_dir)? {
        let secret_hex = backend
            .get_secret(&marker.service, &marker.account)?
            .ok_or_else(|| {
                NodeError::Storage(format!(
                    "identity.keyring points to missing OS keyring entry ({}:{}). Restore using your LP1 recovery key.",
                    marker.service, marker.account
                ))
            })?;
        let mut seed = decode_hex_32(&secret_hex)?;
        let identity = SigningIdentity::from_seed(seed);
        seed.fill(0);
        if identity.channel_id().to_hex() != marker.channel_id {
            return Err(NodeError::Storage(
                "OS keyring identity seed does not match identity.keyring channel_id".to_string(),
            ));
        }
        return Ok(identity);
    }

    let key_path = vault_dir.join(IDENTITY_KEY_FILE);
    if key_path.exists() {
        let raw = std::fs::read(&key_path)
            .map_err(|e| NodeError::Storage(format!("read {IDENTITY_KEY_FILE}: {e}")))?;
        let mut seed: [u8; 32] = raw.try_into().map_err(|_| {
            NodeError::Storage(format!("{IDENTITY_KEY_FILE} must be exactly 32 bytes"))
        })?;
        let identity = SigningIdentity::from_seed(seed);
        seed.fill(0);
        return Ok(identity);
    }

    // Generate OS-CSPRNG seed via `iroh::SecretKey::generate` (no duplicate `rand` crate needed).
    let mut rng = localpeer_node::iroh_secret_key_random();
    let identity = SigningIdentity::from_seed(rng);
    let mut seed_bytes = identity.to_seed_bytes();
    let channel_id = identity.channel_id().to_hex();

    let result = if mode == IdentityStorageMode::OsKeyringWithFallback && !is_keyring_disabled_by_env() {
        let account = vault_keyring_account(vault_dir);
        let hex_seed = encode_hex_32(&seed_bytes);
        match backend.set_secret(KEYRING_SERVICE, &account, &hex_seed) {
            Ok(()) => {
                let marker = KeyringMarker {
                    service: KEYRING_SERVICE.to_string(),
                    account,
                    channel_id,
                };
                if let Err(err) = write_marker(vault_dir, &marker) {
                    let _ = backend.delete_secret(&marker.service, &marker.account);
                    Err(err)
                } else {
                    Ok(())
                }
            }
            Err(err) => {
                tracing::warn!(
                    backend = backend.backend_name(),
                    error = %err,
                    "OS keyring unavailable; falling back to restrictive 0600 identity.key"
                );
                localpeer_node::atomic_write_file(&key_path, &seed_bytes, true)
            }
        }
    } else {
        // Why atomic_write_file(..., true): creates `identity.key` with restrictive `0600`
        // permissions BEFORE writing the Ed25519 secret seed and renames atomically so crashes
        // never leave a truncated key file or world-readable race window.
        localpeer_node::atomic_write_file(&key_path, &seed_bytes, true)
    };

    // Wipe stack copies of the secret seed immediately.
    rng.fill(0);
    seed_bytes.fill(0);
    result?;
    Ok(identity)
}

/// Migrate an existing plaintext `<vault>/identity.key` into the keyring backend,
/// verify read-back matches `channel_id`, write `identity.keyring`, and shred+delete `identity.key`.
pub fn migrate_identity_to_keyring_with_backend(
    vault_dir: &Path,
    backend: &dyn KeyringBackend,
) -> Result<IdentityStorageInfo, NodeError> {
    if is_keyring_disabled_by_env() {
        return Err(NodeError::Storage(
            "OS keyring is disabled via LOCALPEER_DISABLE_KEYRING=1".to_string(),
        ));
    }
    if read_marker(vault_dir)?.is_some() {
        return Ok(inspect_identity_storage(vault_dir));
    }
    let key_path = vault_dir.join(IDENTITY_KEY_FILE);
    if !key_path.exists() {
        return Err(NodeError::Storage(format!(
            "{IDENTITY_KEY_FILE} not found in {}",
            vault_dir.display()
        )));
    }
    let raw = std::fs::read(&key_path)
        .map_err(|e| NodeError::Storage(format!("read {IDENTITY_KEY_FILE}: {e}")))?;
    let mut seed: [u8; 32] = raw.try_into().map_err(|_| {
        NodeError::Storage(format!("{IDENTITY_KEY_FILE} must be exactly 32 bytes"))
    })?;
    let identity = SigningIdentity::from_seed(seed);
    let expected_ch = identity.channel_id().to_hex();
    let account = vault_keyring_account(vault_dir);
    let hex_seed = encode_hex_32(&seed);
    seed.fill(0);

    backend.set_secret(KEYRING_SERVICE, &account, &hex_seed)?;
    // Verify round-trip read-back before removing `identity.key` from disk.
    let read_back = backend.get_secret(KEYRING_SERVICE, &account)?.ok_or_else(|| {
        NodeError::Storage("OS keyring write succeeded but immediate read-back returned empty".to_string())
    })?;
    let mut rb_seed = decode_hex_32(&read_back)?;
    let rb_ch = SigningIdentity::from_seed(rb_seed).channel_id().to_hex();
    rb_seed.fill(0);
    if rb_ch != expected_ch {
        let _ = backend.delete_secret(KEYRING_SERVICE, &account);
        return Err(NodeError::Storage(
            "OS keyring read-back channel_id mismatch; keeping identity.key intact".to_string(),
        ));
    }

    let marker = KeyringMarker {
        service: KEYRING_SERVICE.to_string(),
        account,
        channel_id: expected_ch,
    };
    write_marker(vault_dir, &marker)?;

    // Overwrite plaintext key file with zeros before unlinking (best-effort wipe).
    let _ = std::fs::write(&key_path, [0u8; 32]);
    std::fs::remove_file(&key_path)
        .map_err(|e| NodeError::Storage(format!("remove {IDENTITY_KEY_FILE}: {e}")))?;
    Ok(inspect_identity_storage(vault_dir))
}

/// Export a keyring-protected identity back to `<vault>/identity.key` (`0600`) for Docker/NAS portability.
pub fn export_keyring_to_file_with_backend(
    vault_dir: &Path,
    backend: &dyn KeyringBackend,
) -> Result<IdentityStorageInfo, NodeError> {
    let Some(marker) = read_marker(vault_dir)? else {
        return Ok(inspect_identity_storage(vault_dir));
    };
    let secret_hex = backend
        .get_secret(&marker.service, &marker.account)?
        .ok_or_else(|| {
            NodeError::Storage(format!(
                "missing OS keyring entry ({}:{}) while exporting identity.key",
                marker.service, marker.account
            ))
        })?;
    let mut seed = decode_hex_32(&secret_hex)?;
    let derived_ch = SigningIdentity::from_seed(seed).channel_id().to_hex();
    if derived_ch != marker.channel_id {
        seed.fill(0);
        return Err(NodeError::Storage(
            "OS keyring identity seed does not match identity.keyring channel_id".to_string(),
        ));
    }
    let key_path = vault_dir.join(IDENTITY_KEY_FILE);
    let write_res = localpeer_node::atomic_write_file(&key_path, &seed, true);
    seed.fill(0);
    write_res?;

    let marker_path = vault_dir.join(KEYRING_MARKER_FILE);
    if marker_path.exists() {
        let _ = std::fs::remove_file(&marker_path);
    }
    let _ = backend.delete_secret(&marker.service, &marker.account);
    Ok(inspect_identity_storage(vault_dir))
}

/// Production helper migrating `<vault>/identity.key` into the host OS keyring.
pub fn migrate_identity_to_keyring(vault_dir: &Path) -> Result<IdentityStorageInfo, NodeError> {
    migrate_identity_to_keyring_with_backend(vault_dir, &OsKeyringBackend)
}

/// Production helper exporting a keyring-protected identity back to `0600` `<vault>/identity.key`.
pub fn export_keyring_to_file(vault_dir: &Path) -> Result<IdentityStorageInfo, NodeError> {
    export_keyring_to_file_with_backend(vault_dir, &OsKeyringBackend)
}
