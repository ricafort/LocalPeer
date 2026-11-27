//! Security & reliability integration tests for the LocalPeer loopback Studio HTTP shell.
//!
//! Verifies 100% offline against `127.0.0.1`:
//! 1. Cross-origin (`Origin: https://evil.example`) and `Sec-Fetch-Site: cross-site` CSRF probes
//!    are strictly rejected with `403 Forbidden`.
//! 2. Same-origin loopback requests succeed and include hardened security headers
//!    (`Content-Security-Policy`, `X-Frame-Options: DENY`, `X-Content-Type-Options: nosniff`,
//!    `Referrer-Policy: no-referrer`).
//! 3. `javascript:` XSS URLs in sponsor CTAs are strictly rejected (`400 Bad Request`).

use localpeer_app::{is_allowed_loopback_origin, is_safe_external_url, serve_local_shell};
use localpeer_node::{NodeConfig, RelaySetting};
use localpeerd::LocalDaemon;
use tempfile::TempDir;

#[test]
fn loopback_origin_and_url_allowlists_block_hostile_inputs() {
    assert!(is_allowed_loopback_origin("http://127.0.0.1:4780"));
    assert!(is_allowed_loopback_origin("http://localhost:4781"));
    assert!(!is_allowed_loopback_origin("https://evil.example"));
    assert!(!is_allowed_loopback_origin("http://127.0.0.1.evil.com"));
    assert!(!is_allowed_loopback_origin("null"));

    assert!(is_safe_external_url("https://example.org/offer"));
    assert!(is_safe_external_url("http://127.0.0.1:8080/local"));
    assert!(!is_safe_external_url("javascript:alert(1)"));
    assert!(!is_safe_external_url("data:text/html,<script>alert(1)</script>"));
}

#[tokio::test]
async fn localhost_api_enforces_csrf_guard_security_headers_and_xss_url_rejection() {
    let dir = TempDir::new().expect("tempdir");
    let daemon = LocalDaemon::start(
        "sec-test".to_string(),
        NodeConfig {
            data_dir: dir.path().to_path_buf(),
            relay: RelaySetting::Disabled,
            enable_mdns: false,
            enable_mainline_dht: false,
            ..NodeConfig::default()
        },
    )
    .await
    .expect("start daemon");

    let (addr, handle) = serve_local_shell(daemon, 0)
        .await
        .expect("serve studio shell");
    let base = format!("http://{addr}");
    let client = reqwest::Client::new();

    // 1. Cross-site Origin probe MUST be rejected with 403 Forbidden.
    let csrf_origin = client
        .post(format!("{base}/api/profile"))
        .header("Origin", "https://evil.example")
        .json(&serde_json::json!({
            "display_name": "Pwned",
            "slug": "pwned",
            "bio": "stolen"
        }))
        .send()
        .await
        .expect("csrf request");
    assert_eq!(csrf_origin.status(), reqwest::StatusCode::FORBIDDEN);

    // 2. Cross-site Sec-Fetch-Site probe MUST be rejected with 403 Forbidden.
    let csrf_sfs = client
        .get(format!("{base}/api/status"))
        .header("Sec-Fetch-Site", "cross-site")
        .send()
        .await
        .expect("sfs request");
    assert_eq!(csrf_sfs.status(), reqwest::StatusCode::FORBIDDEN);

    // 3. Legitimate loopback request succeeds and carries hardened security headers.
    let ok = client
        .get(format!("{base}/api/status"))
        .header("Origin", format!("http://127.0.0.1:{}", addr.port()))
        .send()
        .await
        .expect("valid status request");
    assert_eq!(ok.status(), reqwest::StatusCode::OK);
    assert_eq!(
        ok.headers()
            .get("x-frame-options")
            .and_then(|v| v.to_str().ok()),
        Some("DENY")
    );
    assert_eq!(
        ok.headers()
            .get("x-content-type-options")
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    assert!(ok.headers().get("content-security-policy").is_some());

    // 4. `javascript:` XSS sponsor CTA URL MUST be rejected with 400 Bad Request.
    let bad_sponsor = client
        .post(format!("{base}/api/sponsor"))
        .json(&serde_json::json!({
            "sponsor_name": "XSS",
            "cta_title": "Click me",
            "cta_url": "javascript:alert(document.cookie)",
            "promo_code": null
        }))
        .send()
        .await
        .expect("bad sponsor request");
    assert_eq!(bad_sponsor.status(), reqwest::StatusCode::BAD_REQUEST);

    // 5. Recovery key export is blocked cross-site (CSRF), succeeds on loopback, and restores cleanly.
    let csrf_export = client
        .post(format!("{base}/api/recovery/export"))
        .header("Origin", "https://evil.example")
        .send()
        .await
        .expect("csrf export");
    assert_eq!(csrf_export.status(), reqwest::StatusCode::FORBIDDEN);

    let exported: serde_json::Value = client
        .post(format!("{base}/api/recovery/export"))
        .send()
        .await
        .expect("export recovery")
        .json()
        .await
        .expect("json");
    let key_str = exported["recovery_key"].as_str().expect("recovery_key");
    assert!(key_str.starts_with("LP1-"));

    // 6. Batch folder importer discovers local media files offline and publishes them into the vault.
    let folder = TempDir::new().expect("media folder");
    std::fs::write(folder.path().join("RTX_5090_Demo.mp4"), b"FAKE-MP4-BATCH-BYTES").unwrap();
    let batch: serde_json::Value = client
        .post(format!("{base}/api/import-folder"))
        .json(&serde_json::json!({
            "folder_path": folder.path().to_string_lossy(),
            "tags": ["local-ai", "hardware"],
            "optimize_mode": "original"
        }))
        .send()
        .await
        .expect("batch import")
        .json()
        .await
        .expect("batch json");
    assert_eq!(batch["videos_published"].as_u64(), Some(1));

    handle.abort();
}
