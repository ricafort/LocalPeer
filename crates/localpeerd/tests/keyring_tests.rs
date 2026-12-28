//! Offline unit/integration tests for OS keyring identity seed protection (`TODO(M2)`).
//!
//! Uses `MemoryKeyringBackend` strictly so running `cargo test` never touches or pollutes the
//! host operating system's Credential Manager / Keychain / keyutils.

use localpeerd::keyring_store::{
    IDENTITY_KEY_FILE, IdentityStorageMode, KEYRING_MARKER_FILE, KEYRING_SERVICE, KeyringBackend,
    MemoryKeyringBackend, export_keyring_to_file_with_backend, inspect_identity_storage,
    load_or_create_identity_with_backend, migrate_identity_to_keyring_with_backend,
    vault_keyring_account,
};
use tempfile::TempDir;

#[test]
fn keyring_create_reload_and_tamper_detection() {
    let dir = TempDir::new().expect("tempdir");
    let backend = MemoryKeyringBackend::new();

    // 1. Fresh vault creates identity inside keyring and writes only non-secret marker file.
    let id1 = load_or_create_identity_with_backend(
        dir.path(),
        IdentityStorageMode::OsKeyringWithFallback,
        &backend,
    )
    .expect("create identity in keyring");
    assert!(dir.path().join(KEYRING_MARKER_FILE).exists());
    assert!(!dir.path().join(IDENTITY_KEY_FILE).exists());
    assert_eq!(backend.entry_count(), 1);

    let info = inspect_identity_storage(dir.path());
    assert!(info.protected_in_keyring);
    assert!(!info.key_file_present);
    assert_eq!(info.backend, "os-keyring");
    assert_eq!(info.channel_id.as_deref(), Some(id1.channel_id().to_hex().as_str()));

    // 2. Reload returns the exact same Ed25519 ChannelId.
    let id2 = load_or_create_identity_with_backend(
        dir.path(),
        IdentityStorageMode::OsKeyringWithFallback,
        &backend,
    )
    .expect("reload identity from keyring");
    assert_eq!(id1.channel_id(), id2.channel_id());

    // 3. Tampering with the stored secret fails closed on channel_id verification.
    let account = vault_keyring_account(dir.path());
    backend
        .set_secret(KEYRING_SERVICE, &account, &"11".repeat(32))
        .expect("overwrite secret");
    let err = load_or_create_identity_with_backend(
        dir.path(),
        IdentityStorageMode::OsKeyringWithFallback,
        &backend,
    )
    .err()
    .expect("must detect channel_id mismatch");
    assert!(err.to_string().contains("channel_id"));
}

#[test]
fn migrate_file_to_keyring_and_export_back_roundtrip() {
    let dir = TempDir::new().expect("tempdir");
    let backend = MemoryKeyringBackend::new();

    // 1. Create legacy `identity.key` vault (FileOnly).
    let orig = load_or_create_identity_with_backend(
        dir.path(),
        IdentityStorageMode::FileOnly,
        &backend,
    )
    .expect("create file identity");
    assert!(dir.path().join(IDENTITY_KEY_FILE).exists());
    assert!(!dir.path().join(KEYRING_MARKER_FILE).exists());

    // 2. Migrate into keyring -> marker written, plaintext `identity.key` wiped and removed.
    let after_mig = migrate_identity_to_keyring_with_backend(dir.path(), &backend)
        .expect("migrate to keyring");
    assert!(after_mig.protected_in_keyring);
    assert!(!after_mig.key_file_present);
    assert!(!dir.path().join(IDENTITY_KEY_FILE).exists());
    assert_eq!(backend.entry_count(), 1);

    let reloaded = load_or_create_identity_with_backend(
        dir.path(),
        IdentityStorageMode::FileOnly,
        &backend,
    )
    .expect("load via marker even under FileOnly mode");
    assert_eq!(orig.channel_id(), reloaded.channel_id());

    // 3. Export back to `0600` `identity.key` -> marker & keyring entry removed.
    let after_exp = export_keyring_to_file_with_backend(dir.path(), &backend)
        .expect("export back to file");
    assert!(!after_exp.protected_in_keyring);
    assert!(after_exp.key_file_present);
    assert_eq!(after_exp.backend, "file-0600");
    assert!(!dir.path().join(KEYRING_MARKER_FILE).exists());
    assert_eq!(backend.entry_count(), 0);

    let reloaded_file = load_or_create_identity_with_backend(
        dir.path(),
        IdentityStorageMode::FileOnly,
        &backend,
    )
    .expect("reload exported file");
    assert_eq!(orig.channel_id(), reloaded_file.channel_id());
}

#[test]
fn unavailable_keyring_falls_back_cleanly_to_file() {
    let dir = TempDir::new().expect("tempdir");
    let backend = MemoryKeyringBackend::unavailable("headless docker container without keyring");

    let id = load_or_create_identity_with_backend(
        dir.path(),
        IdentityStorageMode::OsKeyringWithFallback,
        &backend,
    )
    .expect("fallback to file");
    assert!(dir.path().join(IDENTITY_KEY_FILE).exists());
    assert!(!dir.path().join(KEYRING_MARKER_FILE).exists());

    let info = inspect_identity_storage(dir.path());
    assert!(!info.protected_in_keyring);
    assert!(info.key_file_present);
    assert_eq!(info.channel_id.as_deref(), Some(id.channel_id().to_hex().as_str()));
}
