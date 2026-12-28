//! Security & reliability integration tests for the LocalPeer loopback Studio HTTP shell.
//!
//! Verifies 100% offline against `127.0.0.1`:
//! 1. Cross-origin (`Origin: https://evil.example`) and `Sec-Fetch-Site: cross-site` CSRF probes
//!    are strictly rejected with `403 Forbidden`.
//! 2. Same-origin loopback requests succeed and include hardened security headers
//!    (`Content-Security-Policy`, `X-Frame-Options: DENY`, `X-Content-Type-Options: nosniff`,
//!    `Referrer-Policy: no-referrer`).
//! 3. `javascript:` XSS URLs in sponsor CTAs are strictly rejected (`400 Bad Request`).

use localpeer_app::{
    is_allowed_loopback_origin, is_newer_semver, is_safe_external_url, parse_localpeer_uri,
    serve_local_shell, serve_local_shell_with_shutdown,
};
use localpeer_node::{NodeConfig, RelaySetting};
use localpeerd::{DaemonRpc, LocalDaemon};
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

    // Native `localpeer://` URI parser strictly allows verified 64-hex targets and rejects XSS/injection.
    let hex_a = "a".repeat(64);
    let hex_b = "b".repeat(64);
    assert_eq!(
        parse_localpeer_uri(&format!("localpeer://watch/{hex_a}/{hex_b}")),
        Some(("watch", format!("{hex_a}/{hex_b}")))
    );
    assert_eq!(
        parse_localpeer_uri(&format!("localpeer://watch/{hex_b}")),
        Some(("watch", hex_b.clone()))
    );
    assert_eq!(
        parse_localpeer_uri(&format!("localpeer://channel/{hex_a}")),
        Some(("channel", hex_a.clone()))
    );
    assert_eq!(parse_localpeer_uri("localpeer://watch/<script>alert(1)</script>"), None);
    assert_eq!(parse_localpeer_uri("javascript:alert(1)"), None);

    // Pure semver comparator for verified update checks.
    assert!(is_newer_semver("0.2.0", "v0.3.0"));
    assert!(is_newer_semver("0.2.0", "1.0.0"));
    assert!(!is_newer_semver("0.3.0", "v0.2.0"));
    assert!(!is_newer_semver("0.2.0", "v0.2.0"));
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
    // W6-P3-3: CSP drops `script-src 'unsafe-inline'` permanently; static CSS & JS serve cleanly.
    let csp = ok
        .headers()
        .get("content-security-policy")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(csp.contains("script-src 'self';"));
    assert!(!csp.contains("script-src 'self' 'unsafe-inline'"));

    let css_resp = client.get(format!("{base}/assets/app.css")).send().await.expect("css");
    assert_eq!(css_resp.status(), reqwest::StatusCode::OK);
    assert!(
        css_resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .starts_with("text/css")
    );
    let js_resp = client.get(format!("{base}/assets/app.js")).send().await.expect("js");
    assert_eq!(js_resp.status(), reqwest::StatusCode::OK);
    assert!(
        js_resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .starts_with("application/javascript")
    );
    for mod_name in [
        "utils.js",
        "seedbox_bandwidth.js",
        "state.js",
        "upload_wizard.js",
        "earn_hub.js",
        "live_studio.js",
        "playlists_memberships.js",
        "watch_player.js",
        "channel_library.js",
        "discover.js",
        "studio_dashboard.js",
    ] {
        let mod_resp = client
            .get(format!("{base}/assets/modules/{mod_name}"))
            .send()
            .await
            .expect("es module");
        assert_eq!(mod_resp.status(), reqwest::StatusCode::OK);
        assert!(
            mod_resp
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .starts_with("application/javascript")
        );
    }
    let missing_mod = client
        .get(format!("{base}/assets/modules/nonexistent.js"))
        .send()
        .await
        .expect("missing es module");
    assert_eq!(missing_mod.status(), reqwest::StatusCode::NOT_FOUND);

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

    // 7. End-to-end `#watch` deep-link + Lifeboat `/api/resolve-youtube` handoff (100% offline):
    //    Attach a mirrored YouTube URL to the published video, verify Companion extension probe
    //    with `Origin: https://www.youtube.com` resolves exact `watch_url` + `&t=42`, and verify
    //    `/api/resolve-watch` resolves `<creator>/<blob>` while mutating POST stays CSRF-blocked!
    let status_json: serde_json::Value = client
        .get(format!("{base}/api/status"))
        .send()
        .await
        .expect("status")
        .json()
        .await
        .expect("status json");
    let created = &status_json["creations"][0];
    let slug = created["slug"].as_str().expect("slug");
    let creator = created["creator"].as_str().expect("creator");
    let blob = created["blob"].as_str().expect("blob");
    let share_url = created["share_url"].as_str().expect("share_url");
    assert!(share_url.ends_with(&format!("#watch/{creator}/{blob}")));

    let upd = client
        .post(format!("{base}/api/creations/update"))
        .json(&serde_json::json!({
            "slug": slug,
            "title": "RTX 5090 Demo",
            "description_md": "Mirrored video",
            "tags": ["local-ai"],
            "youtube_mirror_video_id": "https://www.youtube.com/watch?v=dQw4w9WgXcQ"
        }))
        .send()
        .await
        .expect("update yt mirror");
    assert_eq!(upd.status(), reqwest::StatusCode::OK);

    let yt_match_resp = client
        .get(format!("{base}/api/resolve-youtube?v=dQw4w9WgXcQ&t=42"))
        .header("Origin", "https://www.youtube.com")
        .header("Sec-Fetch-Site", "cross-site")
        .send()
        .await
        .expect("resolve youtube");
    assert_eq!(yt_match_resp.status(), reqwest::StatusCode::OK);
    assert_eq!(
        yt_match_resp
            .headers()
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some("https://www.youtube.com")
    );
    let yt_json: serde_json::Value = yt_match_resp.json().await.expect("yt json");
    assert_eq!(yt_json["matched"].as_bool(), Some(true));
    assert_eq!(yt_json["match_kind"].as_str(), Some("video"));
    assert!(
        yt_json["watch_url"]
            .as_str()
            .unwrap_or("")
            .contains(&format!("?watch={creator}/{blob}&t=42"))
    );

    // Health check allows GitHub Pages launcher origin, but rejects untrusted websites.
    let gh_health = client
        .get(format!("{base}/api/health"))
        .header("Origin", "https://ricafort.github.io")
        .send()
        .await
        .expect("gh health");
    assert_eq!(gh_health.status(), reqwest::StatusCode::OK);

    let evil_health = client
        .get(format!("{base}/api/health"))
        .header("Origin", "https://evil.example")
        .send()
        .await
        .expect("evil health");
    assert_eq!(evil_health.status(), reqwest::StatusCode::FORBIDDEN);

    // `/api/resolve-watch` resolves `<creator>/<blob>` deep links into the exact playable CreationDto.
    let resolved: serde_json::Value = client
        .get(format!("{base}/api/resolve-watch?target={creator}/{blob}"))
        .send()
        .await
        .expect("resolve watch")
        .json()
        .await
        .expect("resolve json");
    assert_eq!(resolved["slug"].as_str(), Some(slug));
    assert_eq!(resolved["blob"].as_str(), Some(blob));

    // 8. End-to-end Live Streaming Studio API (start -> ingest 2s segments -> SuperChat boost ->
    //    OBS transparent overlay -> end stream & auto-publish permanent BLAKE3 VOD replay).
    let live_start: serde_json::Value = client
        .post(format!("{base}/api/live/start"))
        .json(&serde_json::json!({
            "title": "Zero-Server Live Test",
            "description_md": "Testing live P2P streaming",
            "tags": ["live", "local-ai"],
            "start_rtmp_listener": false
        }))
        .send()
        .await
        .expect("live start")
        .json()
        .await
        .expect("live start json");
    let live_slug = live_start["session"]["slug"].as_str().expect("live slug");
    let overlay_url = live_start["obs_overlay_url"]
        .as_str()
        .expect("obs_overlay_url");
    assert!(overlay_url.ends_with("/obs-overlay"));

    // Verify transparent OBS Browser Source overlay serves cleanly from the local HTTP gateway.
    let overlay_html = client
        .get(overlay_url)
        .send()
        .await
        .expect("fetch obs overlay")
        .text()
        .await
        .expect("overlay text");
    assert!(overlay_html.contains("EventSource('/obs-alerts')"));

    // Ingest two 2-second segments directly into ChunkedBlobLive.
    let seg0 = b"LOCALPEER-LIVE-INIT-SEG0|";
    let seg1 = b"LOCALPEER-LIVE-MEDIA-SEG1";
    for (seq, bytes) in [(0u64, seg0.as_slice()), (1u64, seg1.as_slice())] {
        let r = client
            .post(format!(
                "{base}/api/live/ingest-segment?slug={live_slug}&seq={seq}&duration_ms=2000"
            ))
            .body(bytes.to_vec())
            .send()
            .await
            .expect("ingest seg");
        assert_eq!(r.status(), reqwest::StatusCode::OK);
    }

    // Issue a creator-countersigned SuperChat boost & verify it appears in `/api/live/segments`.
    let boost_res = client
        .post(format!("{base}/api/live/boost"))
        .json(&serde_json::json!({
            "slug": live_slug,
            "display_amount": "5,000 sats",
            "payment_rail": "bolt12",
            "message": "First P2P SuperChat!"
        }))
        .send()
        .await
        .expect("send boost");
    assert_eq!(boost_res.status(), reqwest::StatusCode::OK);

    let live_segs: serde_json::Value = client
        .get(format!("{base}/api/live/segments/{creator}/{live_slug}"))
        .send()
        .await
        .expect("get live segs")
        .json()
        .await
        .expect("segs json");
    assert_eq!(live_segs["segments"].as_array().map(|a| a.len()), Some(2));
    assert_eq!(live_segs["boosts"].as_array().map(|a| a.len()), Some(1));
    assert_eq!(
        live_segs["boosts"][0]["message"].as_str(),
        Some("First P2P SuperChat!")
    );

    // End the live stream and verify it auto-archives into a permanent BLAKE3 VOD replay!
    let live_end: serde_json::Value = client
        .post(format!("{base}/api/live/end"))
        .json(&serde_json::json!({ "slug": live_slug }))
        .send()
        .await
        .expect("live end")
        .json()
        .await
        .expect("live end json");
    assert_eq!(live_end["ended"].as_bool(), Some(true));
    assert_eq!(live_end["vod_slug"].as_str(), Some(live_slug));
    let expected_vod_hash = localpeer_proto::BlobHash::of_bytes(
        b"LOCALPEER-LIVE-INIT-SEG0|LOCALPEER-LIVE-MEDIA-SEG1",
    )
    .to_hex();
    assert_eq!(live_end["vod_blob"].as_str(), Some(expected_vod_hash.as_str()));

    // 9. 100% Local AI Auto-Chapters & Full-Transcript Tantivy Search (zero cloud endpoints):
    let ai_status: serde_json::Value = client
        .get(format!("{base}/api/ai/status"))
        .send()
        .await
        .expect("ai status")
        .json()
        .await
        .expect("ai status json");
    assert!(ai_status["models_dir"].as_str().is_some());

    let sample_vtt = "WEBVTT\n\n00:00:00.000 --> 00:00:04.000\nWelcome to quantum photonics calibration\n\n00:00:25.000 --> 00:00:32.000\nMeasuring laser interferometer drift\n";
    let suggested: serde_json::Value = client
        .post(format!("{base}/api/ai/suggest-chapters"))
        .json(&serde_json::json!({ "vtt_text": sample_vtt }))
        .send()
        .await
        .expect("suggest chapters")
        .json()
        .await
        .expect("chapters json");
    assert_eq!(suggested["chapters"].as_array().map(|a| a.len()), Some(2));
    assert!(
        suggested["chapters_text"]
            .as_str()
            .unwrap_or("")
            .contains("00:25 Measuring laser")
    );

    // Publish a video with the `.vtt` file and verify full-text search matches spoken dialogue!
    let cap_media = folder.path().join("captioned.mp4");
    let cap_vtt = folder.path().join("captioned.vtt");
    std::fs::write(&cap_media, b"FAKE-MP4-CAPTIONED-VIDEO").unwrap();
    std::fs::write(&cap_vtt, sample_vtt).unwrap();
    let pub_cap = client
        .post(format!("{base}/api/publish"))
        .json(&serde_json::json!({
            "file_path": cap_media.to_string_lossy(),
            "caption_vtt_path": cap_vtt.to_string_lossy(),
            "title": "Lab Notebook Entry",
            "description_md": "Daily experiment log",
            "tags": ["science"]
        }))
        .send()
        .await
        .expect("publish captioned");
    assert_eq!(pub_cap.status(), reqwest::StatusCode::OK);

    let search_spoken: serde_json::Value = client
        .get(format!("{base}/api/discover?q=interferometer"))
        .send()
        .await
        .expect("search transcript")
        .json()
        .await
        .expect("search json");
    assert_eq!(
        search_spoken["items"].as_array().map(|a| a.len()),
        Some(1),
        "tantivy must match spoken words inside uploaded .vtt captions"
    );

    // 10. Playlists CRUD (create -> add video -> list resolved items -> delete):
    let pl: serde_json::Value = client
        .post(format!("{base}/api/playlists/create"))
        .json(&serde_json::json!({
            "title": "Local AI Mastery Series",
            "description": "Zero-cloud tutorials"
        }))
        .send()
        .await
        .expect("create playlist")
        .json()
        .await
        .expect("pl json");
    let playlist_id = pl["playlist_id"].as_str().expect("playlist_id");

    let add_pl = client
        .post(format!("{base}/api/playlists/add"))
        .json(&serde_json::json!({
            "playlist_id": playlist_id,
            "creator": creator,
            "slug": slug
        }))
        .send()
        .await
        .expect("add playlist item");
    assert_eq!(add_pl.status(), reqwest::StatusCode::OK);

    let playlists_list: serde_json::Value = client
        .get(format!("{base}/api/playlists"))
        .send()
        .await
        .expect("list playlists")
        .json()
        .await
        .expect("playlists json");
    assert_eq!(
        playlists_list["playlists"][0]["items"]
            .as_array()
            .map(|a| a.len()),
        Some(1)
    );

    // 11. 0%-Cut XChaCha20-Poly1305 Members-Only Video + Pass Issuance & Decrypted HTTP 206 Playback:
    let secret_bytes = b"TOP-SECRET-SUPPORTER-ONLY-4K-EPISODE-BYTES-0123456789";
    let mem_media = folder.path().join("supporter-ep.mp4");
    std::fs::write(&mem_media, secret_bytes).unwrap();
    let pub_mem: serde_json::Value = client
        .post(format!("{base}/api/publish"))
        .json(&serde_json::json!({
            "file_path": mem_media.to_string_lossy(),
            "title": "Supporter-Only Deep Dive",
            "description_md": "Encrypted with XChaCha20-Poly1305",
            "tags": ["members"],
            "member_tier_id": "supporter"
        }))
        .send()
        .await
        .expect("publish member video")
        .json()
        .await
        .expect("pub mem json");
    let mem_blob = pub_mem["blob"].as_str().expect("mem blob");

    // Issue a real X25519-sealed MembershipPass token for a supporter node & verify creator decrypts via HTTP 206.
    let fan_id = localpeer_proto::SigningIdentity::from_seed([0x99; 32]).channel_id();
    let issued: serde_json::Value = client
        .post(format!("{base}/api/memberships/issue"))
        .json(&serde_json::json!({
            "member_channel_id": fan_id.to_hex(),
            "tier_id": "supporter",
            "valid_days": 30
        }))
        .send()
        .await
        .expect("issue pass")
        .json()
        .await
        .expect("issued json");
    assert!(
        issued["pass_token"]
            .as_str()
            .unwrap_or("")
            .starts_with("LP_PASS1:")
    );

    let dec_resp = client
        .get(format!("{base}/api/member-stream/{creator}/{mem_blob}/supporter"))
        .header("Range", "bytes=0-19")
        .send()
        .await
        .expect("member stream");
    assert_eq!(dec_resp.status(), reqwest::StatusCode::PARTIAL_CONTENT);
    let dec_bytes = dec_resp.bytes().await.expect("dec bytes");
    assert_eq!(dec_bytes.as_ref(), &secret_bytes[0..=19]);

    // 12. 100% Offline Day-1 Unauthenticated Atom RSS Poller against local `mock-youtube` (zero Google calls):
    let mut mock_yt = mock_youtube::MockYouTubeServer::spawn(mock_youtube::MockYouTubeConfig::default())
        .await
        .expect("spawn mock youtube");
    mock_yt.add_feed_entries(
        "UC-LOCALPEER-TEST",
        vec![mock_youtube::MockFeedEntry {
            video_id: "dQw4w9WgXcQ".to_string(),
            title: "RTX 5090 Demo (Mirrored on LocalPeer)".to_string(),
            published_rfc3339: "2026-11-28T00:00:00+00:00".to_string(),
        }],
    );
    let feed_url = format!("{}/feeds/videos.xml?channel_id=UC-LOCALPEER-TEST", mock_yt.base_url());
    let rss_res: serde_json::Value = client
        .post(format!("{base}/api/subscriptions/poll-rss"))
        .json(&serde_json::json!({ "feed_urls": [feed_url] }))
        .send()
        .await
        .expect("poll rss")
        .json()
        .await
        .expect("rss json");
    assert_eq!(rss_res["feeds_polled"].as_u64(), Some(1));
    assert_eq!(rss_res["items"].as_array().map(|a| a.len()), Some(1));
    assert_eq!(
        rss_res["items"][0]["native_p2p_match"]["blob"].as_str(),
        Some(blob),
        "RSS poller must automatically upgrade mirrored YouTube videos to native LocalPeer P2P!"
    );
    mock_yt.shutdown();

    // 13. Auto-start status & CSRF protection on `/api/shutdown` and `/api/autostart`:
    let auto_status: serde_json::Value = client
        .get(format!("{base}/api/autostart"))
        .send()
        .await
        .expect("autostart get")
        .json()
        .await
        .expect("autostart json");
    assert_eq!(auto_status["supported"].as_bool(), Some(true));

    let csrf_shutdown = client
        .post(format!("{base}/api/shutdown"))
        .header("Origin", "https://evil.example")
        .send()
        .await
        .expect("csrf shutdown");
    assert_eq!(csrf_shutdown.status(), reqwest::StatusCode::FORBIDDEN);

    // 14. Storage Vault Manager (auto-pin disk budget slider & clear-cache):
    let vault_set: serde_json::Value = client
        .post(format!("{base}/api/vault/settings"))
        .json(&serde_json::json!({ "budget_gb": 25, "auto_pin_enabled": true }))
        .send()
        .await
        .expect("vault settings")
        .json()
        .await
        .expect("vault json");
    assert_eq!(vault_set["auto_pin_budget_gb"].as_u64(), Some(25));

    let vault_info: serde_json::Value = client
        .get(format!("{base}/api/vault"))
        .send()
        .await
        .expect("vault info")
        .json()
        .await
        .expect("vault info json");
    assert_eq!(vault_info["auto_pin_budget_gb"].as_u64(), Some(25));

    // 15. Read-Only Mobile LAN Companion PIN Pairing (unauthenticated LAN rejected, valid PIN works):
    let lan_on: serde_json::Value = client
        .post(format!("{base}/api/lan-pair"))
        .json(&serde_json::json!({ "enabled": true }))
        .send()
        .await
        .expect("lan on")
        .json()
        .await
        .expect("lan json");
    assert_eq!(lan_on["active"].as_bool(), Some(true));
    let lan_url = lan_on["url"].as_str().expect("lan url");
    let lan_pin = lan_on["pin"].as_str().expect("lan pin");
    assert_eq!(lan_pin.len(), 6);
    let lan_base = lan_url.split("/?pin=").next().unwrap();

    // Unauthenticated LAN call to `/lan/videos` MUST return 401 Unauthorized.
    let unauth_lan = client
        .get(format!("{lan_base}/lan/videos"))
        .send()
        .await
        .expect("unauth lan");
    assert_eq!(unauth_lan.status(), reqwest::StatusCode::UNAUTHORIZED);

    // Authenticated LAN call with the 6-digit PIN returns the vault videos cleanly!
    let auth_lan: serde_json::Value = client
        .get(format!("{lan_base}/lan/videos?pin={lan_pin}"))
        .send()
        .await
        .expect("auth lan")
        .json()
        .await
        .expect("auth lan json");
    assert!(!auth_lan["items"].as_array().unwrap().is_empty());

    let lan_off = client
        .post(format!("{base}/api/lan-pair"))
        .json(&serde_json::json!({ "enabled": false }))
        .send()
        .await
        .expect("lan off");
    assert_eq!(lan_off.status(), reqwest::StatusCode::OK);

    // 16. Anti-Freebooter pHash Provenance + Nostr NIP-71 / Blossom SHA-256 Export:
    let nip71: serde_json::Value = client
        .get(format!("{base}/api/export/nip71/{slug}"))
        .send()
        .await
        .expect("export nip71")
        .json()
        .await
        .expect("nip71 json");
    assert_eq!(nip71["nip71_event"]["kind"].as_u64(), Some(21));
    assert_eq!(nip71["sha256"].as_str().map(|s| s.len()), Some(64));

    // 17. Community Posts / Markdown Devlogs (`MediaKind::Article` + full-text search):
    let post_pub: serde_json::Value = client
        .post(format!("{base}/api/posts/publish"))
        .json(&serde_json::json!({
            "title": "LocalPeer v0.4 Architecture Devlog",
            "body_md": "# Welcome\nCommunity posts stream as signed BLAKE3 Markdown blobs with zero servers.",
            "tags": ["devlog", "architecture"]
        }))
        .send()
        .await
        .expect("publish post")
        .json()
        .await
        .expect("post json");
    assert_eq!(post_pub["kind"].as_str(), Some("article"));
    let post_blob = post_pub["blob"].as_str().expect("post blob");
    let article_body: serde_json::Value = client
        .get(format!("{base}/api/article/{creator}/{post_blob}"))
        .send()
        .await
        .expect("get article")
        .json()
        .await
        .expect("article json");
    assert!(
        article_body["body_md"]
            .as_str()
            .unwrap_or("")
            .contains("signed BLAKE3 Markdown")
    );

    // 18. Signed Asset Drop (`MediaKind::AssetBundle`) + Verified Download with BLAKE3 Header:
    let drop_bytes = b"PK\x03\x04LOCALPEER-INDIE-GAME-BUILD-V04";
    let drop_file = folder.path().join("indie-demo.zip");
    std::fs::write(&drop_file, drop_bytes).unwrap();
    let drop_pub: serde_json::Value = client
        .post(format!("{base}/api/publish"))
        .json(&serde_json::json!({
            "file_path": drop_file.to_string_lossy(),
            "kind": "bundle",
            "title": "Indie Game Demo v0.4",
            "description_md": "Signed asset drop with 0% store cut",
            "tags": ["gamedev"]
        }))
        .send()
        .await
        .expect("publish drop")
        .json()
        .await
        .expect("drop json");
    let drop_blob = drop_pub["blob"].as_str().expect("drop blob");
    let dl_resp = client
        .get(format!("{base}/api/download/{creator}/{drop_blob}/indie-demo.zip"))
        .send()
        .await
        .expect("download drop");
    assert_eq!(dl_resp.status(), reqwest::StatusCode::OK);
    assert_eq!(
        dl_resp
            .headers()
            .get("x-localpeer-blake3")
            .and_then(|v| v.to_str().ok()),
        Some(drop_blob)
    );
    assert_eq!(dl_resp.bytes().await.unwrap().as_ref(), drop_bytes);

    // 19. Multi-Rendition Quality Switcher (`POST /api/creations/add-rendition`):
    let rend_720 = folder.path().join("demo-720p.mp4");
    std::fs::write(&rend_720, b"720p-stream-rendition-bytes").unwrap();
    let add_rend: serde_json::Value = client
        .post(format!("{base}/api/creations/add-rendition"))
        .json(&serde_json::json!({
            "slug": slug,
            "label": "720p",
            "file_path": rend_720.to_string_lossy(),
            "width": 1280,
            "height": 720
        }))
        .send()
        .await
        .expect("add rendition")
        .json()
        .await
        .expect("add rendition json");
    assert_eq!(add_rend["rendition_count"].as_u64(), Some(2));
    let disc_after: serde_json::Value = client
        .get(format!("{base}/api/discover"))
        .send()
        .await
        .expect("discover after rendition")
        .json()
        .await
        .expect("disc json");
    let matched_video = disc_after["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|i| i["slug"].as_str() == Some(slug))
        .expect("matched video");
    assert_eq!(
        matched_video["renditions"].as_array().map(|a| a.len()),
        Some(2),
        "CreationDto must expose both original and 720p renditions for the Quality Switcher"
    );

    // 20. Human-to-Human Copyright Dispute Inbox (`DisputeNotice` submit, list, resolve + XSS URL block):
    let bad_disp = client
        .post(format!("{base}/api/disputes/submit"))
        .json(&serde_json::json!({
            "target_creator": creator,
            "target_blob": blob,
            "target_slug": slug,
            "claimant_name": "Evil",
            "claimant_contact": "evil@example.org",
            "claim_summary": "XSS test",
            "evidence_url": "javascript:alert(1)"
        }))
        .send()
        .await
        .expect("bad dispute");
    assert_eq!(bad_disp.status(), reqwest::StatusCode::BAD_REQUEST);

    let ok_disp: serde_json::Value = client
        .post(format!("{base}/api/disputes/submit"))
        .json(&serde_json::json!({
            "target_creator": creator,
            "target_blob": blob,
            "target_slug": slug,
            "claimant_name": "Original Studio",
            "claimant_contact": "legal@original.example",
            "claim_summary": "Please add attribution credit for sample clip.",
            "evidence_url": "https://original.example/proof"
        }))
        .send()
        .await
        .expect("submit dispute")
        .json()
        .await
        .expect("disp json");
    let dispute_id = ok_disp["dispute_id"].as_str().expect("dispute_id");

    let disputes_list: serde_json::Value = client
        .get(format!("{base}/api/disputes"))
        .send()
        .await
        .expect("list disputes")
        .json()
        .await
        .expect("disputes json");
    assert_eq!(disputes_list["disputes"].as_array().map(|a| a.len()), Some(1));
    assert_eq!(disputes_list["disputes"][0]["resolved"].as_bool(), Some(false));

    let resolve_disp: serde_json::Value = client
        .post(format!("{base}/api/disputes/resolve"))
        .json(&serde_json::json!({ "dispute_id": dispute_id, "resolved": true }))
        .send()
        .await
        .expect("resolve dispute")
        .json()
        .await
        .expect("resolve json");
    assert_eq!(resolve_disp["resolved"].as_bool(), Some(true));

    // 21. Live Swarm Health Diagnostics in `/api/analytics`:
    let analytics: serde_json::Value = client
        .get(format!("{base}/api/analytics"))
        .send()
        .await
        .expect("get analytics")
        .json()
        .await
        .expect("analytics json");
    assert!(
        analytics["swarm_health"]["endpoint_id"]
            .as_str()
            .is_some_and(|s| !s.is_empty()),
        "analytics must include swarm_health diagnostics"
    );
    assert!(analytics["swarm_health"]["peers_by_source"]["lan_mdns"].is_u64());

    // 22. Layer-2 Official Verification Kit + Offline Project Pages, GitHub README & DNS TXT Verification:
    let kit: serde_json::Value = client
        .get(format!("{base}/api/domain-verify/kit?domain=https://ricafort.github.io/LocalPeer"))
        .send()
        .await
        .expect("domain kit")
        .json()
        .await
        .expect("kit json");
    assert_eq!(kit["domain"].as_str(), Some("ricafort.github.io/LocalPeer"));
    assert_eq!(kit["host"].as_str(), Some("ricafort.github.io"));
    assert_eq!(kit["dns_txt_host"].as_str(), Some("_localpeer.ricafort.github.io"));
    assert_eq!(
        kit["well_known_url"].as_str(),
        Some("https://ricafort.github.io/LocalPeer/.well-known/localpeer.json")
    );
    let wk_json = kit["well_known_json"].as_str().expect("well_known_json").to_string();
    let dns_txt_val = kit["dns_txt_value"].as_str().expect("dns_txt_value").to_string();
    let readme_md = kit["readme_badge_md"].as_str().expect("readme_badge_md").to_string();

    // Serve signed `/.well-known/localpeer.json` AND `/README.md` from a 100% offline `127.0.0.1` server.
    let wk_clone = wk_json.clone();
    let readme_clone = readme_md.clone();
    let wk_app = axum::Router::new()
        .route(
            "/.well-known/localpeer.json",
            axum::routing::get(move || {
                let body = wk_clone.clone();
                async move {
                    (
                        [(axum::http::header::CONTENT_TYPE, "application/json")],
                        body,
                    )
                }
            }),
        )
        .route(
            "/README.md",
            axum::routing::get(move || {
                let body = readme_clone.clone();
                async move { ([(axum::http::header::CONTENT_TYPE, "text/plain")], body) }
            }),
        );
    let wk_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let wk_addr = wk_listener.local_addr().unwrap();
    let wk_handle = tokio::spawn(async move {
        let _ = axum::serve(wk_listener, wk_app).await;
    });

    // Valid `.well-known/localpeer.json` on GitHub Project Pages MUST verify cleanly!
    let wk_ok: serde_json::Value = client
        .post(format!("{base}/api/domain-verify/check"))
        .json(&serde_json::json!({
            "domain": "ricafort.github.io/LocalPeer",
            "custom_base_url": format!("http://{wk_addr}")
        }))
        .send()
        .await
        .expect("check well-known")
        .json()
        .await
        .expect("wk ok json");
    assert_eq!(wk_ok["verified"].as_bool(), Some(true));

    // GitHub README verification (`github.com/<owner>/<repo>`) MUST verify offline when README contains ChannelId!
    let gh_ok: serde_json::Value = client
        .post(format!("{base}/api/domain-verify/check"))
        .json(&serde_json::json!({
            "domain": "github.com/ricafort/LocalPeer",
            "custom_base_url": format!("http://{wk_addr}")
        }))
        .send()
        .await
        .expect("check github readme")
        .json()
        .await
        .expect("gh ok json");
    assert_eq!(gh_ok["verified"].as_bool(), Some(true));
    assert_eq!(gh_ok["method"].as_str(), Some("github_readme"));

    // Wrong domain MUST fail cryptographic `VanityDomainProof` check!
    let wk_wrong_domain: serde_json::Value = client
        .post(format!("{base}/api/domain-verify/check"))
        .json(&serde_json::json!({
            "domain": "impersonator.example",
            "custom_base_url": format!("http://{wk_addr}")
        }))
        .send()
        .await
        .expect("check wrong domain")
        .json()
        .await
        .expect("wk wrong json");
    assert_eq!(wk_wrong_domain["verified"].as_bool(), Some(false));

    // Valid DNS TXT (`v=lp1; id=...`) MUST verify cleanly!
    let dns_ok: serde_json::Value = client
        .post(format!("{base}/api/domain-verify/check"))
        .json(&serde_json::json!({
            "domain": "ricafort.github.io",
            "dns_txt_override": dns_txt_val
        }))
        .send()
        .await
        .expect("check dns txt")
        .json()
        .await
        .expect("dns json");
    assert_eq!(dns_ok["verified"].as_bool(), Some(true));

    wk_handle.abort();

    // 23. Two-Way & Per-Video YouTube <-> LocalPeer Sync (100% Offline against `mock-youtube`):
    let mut sync_mock = mock_youtube::MockYouTubeServer::spawn(mock_youtube::MockYouTubeConfig::default())
        .await
        .expect("spawn sync mock youtube");
    sync_mock.add_feed_entries(
        "UC-SYNC-TEST",
        vec![
            mock_youtube::MockFeedEntry {
                video_id: "yt_only_999".to_string(),
                title: "Unbacked YouTube Episode".to_string(),
                published_rfc3339: "2026-11-29T00:00:00+00:00".to_string(),
            },
        ],
    );

    // Publish a fresh un-mirrored local video to test per-video `LocalPeer -> YouTube` push.
    let push_media = folder.path().join("push-target-test.mp4");
    std::fs::write(&push_media, b"LOCALPEER-PUSH-VIDEO-BYTES-0123456789").unwrap();
    let push_pub: serde_json::Value = client
        .post(format!("{base}/api/publish"))
        .json(&serde_json::json!({
            "file_path": push_media.to_string_lossy(),
            "title": "Push Target Test Video",
            "description_md": "Mirrored to mock-youtube offline"
        }))
        .send()
        .await
        .expect("publish for push")
        .json()
        .await
        .expect("push pub json");
    let push_slug = push_pub["slug"].as_str().expect("push slug");

    // Save sync config pointing strictly to local `mock-youtube` (zero internet calls).
    let cfg_res: serde_json::Value = client
        .post(format!("{base}/api/sync/config"))
        .json(&serde_json::json!({
            "direction": "bidirectional",
            "youtube_channel_id": "UC-SYNC-TEST",
            "upload_api_base_url": sync_mock.base_url(),
            "bearer_token": "offline-test-token"
        }))
        .send()
        .await
        .expect("save sync cfg")
        .json()
        .await
        .expect("sync cfg json");
    assert_eq!(cfg_res["direction"].as_str(), Some("bidirectional"));
    assert_eq!(cfg_res["has_bearer_token"].as_bool(), Some(true));

    // Per-video push (`LocalPeer -> YouTube`): uploads bytes to mock-youtube & saves `remote_id`.
    let per_video_push: serde_json::Value = client
        .post(format!("{base}/api/sync/push-video"))
        .json(&serde_json::json!({ "slug": push_slug, "dry_run": false }))
        .send()
        .await
        .expect("per video push")
        .json()
        .await
        .expect("per video push json");
    assert!(
        per_video_push["remote_id"]
            .as_str()
            .is_some_and(|s| !s.is_empty()),
        "per-video push must return remote_id from mock-youtube"
    );

    // Reverse direction (`YouTube -> LocalPeer` Pull Audit via offline mock-youtube Atom RSS):
    let pull_url = format!("{}/feeds/videos.xml?channel_id=UC-SYNC-TEST", sync_mock.base_url());
    let pull_audit: serde_json::Value = client
        .post(format!("{base}/api/sync/run"))
        .json(&serde_json::json!({
            "direction": "youtube_to_localpeer",
            "feed_url_override": pull_url
        }))
        .send()
        .await
        .expect("pull audit")
        .json()
        .await
        .expect("pull audit json");
    assert_eq!(
        pull_audit["youtube_videos"][0]["video_id"].as_str(),
        Some("yt_only_999")
    );
    assert_eq!(
        pull_audit["youtube_videos"][0]["status"].as_str(),
        Some("missing_locally")
    );

    // Outbox Auto-Sync Folder test: drop a new `.mp4` into an outbox dir & scan!
    let outbox_dir = TempDir::new().unwrap();
    std::fs::write(outbox_dir.path().join("Fresh_Outbox_Render.mp4"), b"OUTBOX-MP4").unwrap();
    let _ = client
        .post(format!("{base}/api/sync/config"))
        .json(&serde_json::json!({
            "direction": "localpeer_to_youtube",
            "outbox_folder": outbox_dir.path().to_string_lossy()
        }))
        .send()
        .await
        .expect("save outbox");
    let outbox_res: serde_json::Value = client
        .post(format!("{base}/api/sync/scan-outbox"))
        .send()
        .await
        .expect("scan outbox")
        .json()
        .await
        .expect("outbox json");
    assert_eq!(outbox_res["published"].as_u64(), Some(1));

    sync_mock.shutdown();

    // 24. Hands-Free Live Donation Webhooks (Ko-fi & Stripe) + SuperChat Color Tiers:
    let wh_cfg: serde_json::Value = client
        .post(format!("{base}/api/live/webhooks/config"))
        .json(&serde_json::json!({ "generate_random": true }))
        .send()
        .await
        .expect("gen webhook secret")
        .json()
        .await
        .expect("wh cfg json");
    let wh_token = wh_cfg["token"].as_str().expect("wh token").to_string();

    // Wrong verification token MUST return 401 Unauthorized.
    let bad_kofi = client
        .post(format!("{base}/api/webhooks/kofi"))
        .json(&serde_json::json!({
            "verification_token": "wrong-token",
            "from_name": "Spoofer",
            "message": "Fake alert",
            "amount": "999.00",
            "currency": "USD"
        }))
        .send()
        .await
        .expect("bad kofi");
    assert_eq!(bad_kofi.status(), reqwest::StatusCode::UNAUTHORIZED);

    // Valid Ko-fi webhook MUST countersign Ed25519 SignedBoost and assign amber tier for $25.00!
    let ok_kofi: serde_json::Value = client
        .post(format!("{base}/api/webhooks/kofi"))
        .json(&serde_json::json!({
            "verification_token": wh_token,
            "from_name": "Alice",
            "message": "Love the stream!",
            "amount": "25.00",
            "currency": "USD",
            "slug": "live-demo-stream"
        }))
        .send()
        .await
        .expect("ok kofi")
        .json()
        .await
        .expect("ok kofi json");
    assert_eq!(ok_kofi["ok"].as_bool(), Some(true));
    assert_eq!(ok_kofi["tier"].as_str(), Some("amber"));

    // Valid Stripe webhook MUST countersign SignedBoost and appear in `/api/live/segments/...`!
    let ok_stripe: serde_json::Value = client
        .post(format!("{base}/api/webhooks/stripe"))
        .json(&serde_json::json!({
            "webhook_token": wh_token,
            "sender_name": "Bob",
            "message": "0% cut FTW!",
            "display_amount": "$10.00",
            "slug": "live-demo-stream"
        }))
        .send()
        .await
        .expect("ok stripe")
        .json()
        .await
        .expect("ok stripe json");
    assert_eq!(ok_stripe["tier"].as_str(), Some("emerald"));

    let live_segs: serde_json::Value = client
        .get(format!("{base}/api/live/segments/{creator}/live-demo-stream"))
        .send()
        .await
        .expect("live segments")
        .json()
        .await
        .expect("live segs json");
    assert_eq!(live_segs["boosts"].as_array().map(|a| a.len()), Some(2));
    assert!(live_segs["online_viewers"].as_u64().unwrap_or(0) >= 1);

    handle.abort();
}

#[tokio::test]
async fn browser_companion_resolves_bio_handles_channel_ids_and_enforces_origin_allowlist() {
    let dir = TempDir::new().expect("tempdir");
    let daemon = LocalDaemon::start(
        "companioncreator".to_string(),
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

    let my_ch = daemon.node().channel_id().to_hex();
    let my_handle = daemon.status().await.expect("status").handle;
    let (addr, handle) = serve_local_shell(daemon, 0)
        .await
        .expect("serve studio shell");
    let base = format!("http://{addr}");
    let client = reqwest::Client::new();

    // 1. Both Chrome (`chrome-extension://`) and Firefox (`moz-extension://`) companion origins
    //    are allowlisted on read-only `/api/resolve-youtube`, while hostile web origins get 403.
    let hostile = client
        .get(format!("{base}/api/resolve-youtube?lp_channel={my_ch}"))
        .header("Origin", "https://evil.example")
        .send()
        .await
        .expect("hostile resolve");
    assert_eq!(hostile.status(), reqwest::StatusCode::FORBIDDEN);

    let ff_resp = client
        .get(format!("{base}/api/resolve-youtube?lp_channel={my_ch}"))
        .header("Origin", "moz-extension://12345678-1234-1234-1234-123456789abc")
        .send()
        .await
        .expect("firefox resolve");
    assert_eq!(ff_resp.status(), reqwest::StatusCode::OK);
    let ff_json: serde_json::Value = ff_resp.json().await.expect("ff json");
    assert_eq!(ff_json["matched"], true);
    assert_eq!(ff_json["match_kind"], "channel");
    assert!(
        ff_json["channel_url"]
            .as_str()
            .unwrap()
            .ends_with(&format!("/?channel={my_ch}"))
    );

    // 2. Explicit `localpeer:@handle#tag` in YouTube bio resolves known local channel directly,
    //    and unknown valid `@handle#tag` deep-links cleanly to `/?search=...`.
    let known_handle_resp: serde_json::Value = client
        .get(format!(
            "{base}/api/resolve-youtube?lp_handle={}",
            my_handle.replace('#', "%23")
        ))
        .header("Origin", "chrome-extension://abcdefghijklmnop")
        .send()
        .await
        .expect("known handle")
        .json()
        .await
        .expect("json");
    assert_eq!(known_handle_resp["matched"], true);
    assert_eq!(known_handle_resp["match_kind"], "channel");

    let remote_handle_resp: serde_json::Value = client
        .get(format!(
            "{base}/api/resolve-youtube?lp_handle=localpeer:@indiecreator%23tzcz"
        ))
        .header("Origin", "chrome-extension://abcdefghijklmnop")
        .send()
        .await
        .expect("remote handle")
        .json()
        .await
        .expect("json");
    assert_eq!(remote_handle_resp["matched"], true);
    assert_eq!(remote_handle_resp["match_kind"], "bio_handle");
    assert!(
        remote_handle_resp["channel_url"]
            .as_str()
            .unwrap()
            .contains("/?search=@indiecreator%23tzcz")
    );

    // 3. Explicit `lp_watch` preserves timestamp `&t=42`, while hostile XSS `lp_handle` is ignored.
    let blob_hex = "b".repeat(64);
    let watch_resp: serde_json::Value = client
        .get(format!(
            "{base}/api/resolve-youtube?lp_watch={my_ch}/{blob_hex}&t=42"
        ))
        .send()
        .await
        .expect("lp_watch")
        .json()
        .await
        .expect("json");
    assert_eq!(watch_resp["matched"], true);
    assert_eq!(watch_resp["match_kind"], "video");
    assert!(
        watch_resp["watch_url"]
            .as_str()
            .unwrap()
            .contains(&format!("/?watch={my_ch}/{blob_hex}&t=42"))
    );

    let xss_resp: serde_json::Value = client
        .get(format!(
            "{base}/api/resolve-youtube?lp_handle=@evil%231234%26injected=1"
        ))
        .send()
        .await
        .expect("xss handle")
        .json()
        .await
        .expect("json");
    assert_eq!(xss_resp["matched"], false);

    // 4. Dual-Rail Verified Auto-Updater API (`POST /api/update/verify`):
    //    accepts valid Ed25519 + BLAKE3 release artifact and rejects tampered bytes or rogue keys.
    let release_signer = localpeer_proto::SigningIdentity::from_seed([0xA5; 32]);
    let rogue_signer = localpeer_proto::SigningIdentity::from_seed([0xA6; 32]);
    let update_bytes = b"VERIFIED-LOCALPEER-V9.9.9-RELEASE-ARCHIVE-BYTES";
    let update_file = dir.path().join("localpeer-v9.9.9.zip");
    std::fs::write(&update_file, update_bytes).unwrap();
    let rel_manifest = localpeer_proto::ReleaseManifest {
        version: "9.9.9".to_string(),
        notes_md: "Dual-rail verified update test.".to_string(),
        published_at: 1_796_200_000,
        artifacts: vec![localpeer_proto::ReleaseArtifact {
            target_triple: "x86_64-pc-windows-msvc".to_string(),
            filename: "localpeer-v9.9.9.zip".to_string(),
            blob_hash: localpeer_proto::BlobHash::of_bytes(update_bytes),
            byte_len: update_bytes.len() as u64,
            https_mirror_url: None,
        }],
    };
    let signed_rel =
        localpeer_proto::SignedEnvelope::sign(&release_signer, 1_796_200_000, rel_manifest).unwrap();
    let manifest_json = serde_json::to_string(&signed_rel).unwrap();

    // Valid signature + matching BLAKE3 succeeds and stages verified artifact under `<vault>/updates/`.
    let ok_upd = client
        .post(format!("{base}/api/update/verify"))
        .json(&serde_json::json!({
            "manifest_json": manifest_json,
            "trusted_release_key_hex": release_signer.channel_id().to_hex(),
            "target_triple": "x86_64-pc-windows-msvc",
            "artifact_path": update_file.to_string_lossy(),
        }))
        .send()
        .await
        .expect("verify update ok");
    assert_eq!(ok_upd.status(), reqwest::StatusCode::OK);
    let ok_upd_json: serde_json::Value = ok_upd.json().await.expect("upd json");
    assert_eq!(ok_upd_json["verified"], true);
    assert_eq!(ok_upd_json["version"], "9.9.9");
    let staged_path = ok_upd_json["staged_path"].as_str().unwrap();
    assert_eq!(std::fs::read(staged_path).unwrap(), update_bytes);

    // Wrong pinned key MUST be rejected with 400 Bad Request.
    let bad_key = client
        .post(format!("{base}/api/update/verify"))
        .json(&serde_json::json!({
            "manifest_json": manifest_json,
            "trusted_release_key_hex": rogue_signer.channel_id().to_hex(),
            "target_triple": "x86_64-pc-windows-msvc",
            "artifact_path": update_file.to_string_lossy(),
        }))
        .send()
        .await
        .expect("verify bad key");
    assert_eq!(bad_key.status(), reqwest::StatusCode::BAD_REQUEST);

    // Tampered file bytes MUST fail BLAKE3 check with 400 Bad Request.
    let tampered_file = dir.path().join("tampered-v9.9.9.zip");
    std::fs::write(&tampered_file, b"TAMPERED-LOCALPEER-V9.9.9-RELEASE-ARCHIVE-BYTES").unwrap();
    let bad_hash = client
        .post(format!("{base}/api/update/verify"))
        .json(&serde_json::json!({
            "manifest_json": manifest_json,
            "trusted_release_key_hex": release_signer.channel_id().to_hex(),
            "target_triple": "x86_64-pc-windows-msvc",
            "artifact_path": tampered_file.to_string_lossy(),
        }))
        .send()
        .await
        .expect("verify bad hash");
    assert_eq!(bad_hash.status(), reqwest::StatusCode::BAD_REQUEST);

    handle.abort();
}

#[tokio::test]
async fn wave3_p0_security_xss_dns_rebinding_csrf_pna_family_pin_lan_and_graceful_shutdown() {
    use localpeer_app::{
        is_allowed_bound_host, is_allowed_bound_loopback_origin, serve_local_shell_with_shutdown,
    };

    // 1. W3-P0-1: `is_safe_external_url` blocks attribute-breakout & control-char XSS payloads.
    assert!(!is_safe_external_url("https://x.test/\" onclick=\"alert(1)"));
    assert!(!is_safe_external_url("https://x.test/' onmouseover='alert(1)"));
    assert!(!is_safe_external_url("https://x.test/<script>alert(1)</script>"));
    assert!(!is_safe_external_url("https://x.test/foo\\bar"));
    assert!(!is_safe_external_url("https://x.test/foo bar"));
    assert!(is_safe_external_url("https://example.org/donate?tier=1"));

    // 2. W3-P0-5: Strict bound-port Host & Origin helpers reject DNS rebinding & cross-port CSRF.
    assert!(is_allowed_bound_host("127.0.0.1:4780", Some(4780)));
    assert!(is_allowed_bound_host("localhost:4780", Some(4780)));
    assert!(!is_allowed_bound_host("localhost.evil.com:4780", Some(4780)));
    assert!(!is_allowed_bound_host("127.0.0.1:4781", Some(4780)));
    assert!(!is_allowed_bound_host("evil.example", Some(4780)));
    assert!(is_allowed_bound_loopback_origin("http://127.0.0.1:4780", Some(4780)));
    assert!(!is_allowed_bound_loopback_origin("http://127.0.0.1:9999", Some(4780)));

    let dir = TempDir::new().expect("tempdir");
    let daemon = LocalDaemon::start(
        "wave3test".to_string(),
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
    let creator_hex = daemon.node().channel_id().to_hex();

    let (shutdown_tx, _shutdown_rx) = tokio::sync::watch::channel(false);
    let (addr, handle) =
        serve_local_shell_with_shutdown(daemon, 0, Some(shutdown_tx))
            .await
            .expect("serve shell");
    let base = format!("http://{addr}");
    let client = reqwest::Client::new();

    // 3. W3-P0-5 live HTTP checks: cross-port Origin CSRF blocked, PNA OPTIONS preflight allowed.
    let other_port = if addr.port() == 9999 { 9998 } else { 9999 };
    let cross_port = client
        .post(format!("{base}/api/recovery/export"))
        .header("Origin", format!("http://127.0.0.1:{other_port}"))
        .send()
        .await
        .expect("cross port");
    assert_eq!(
        cross_port.status(),
        reqwest::StatusCode::FORBIDDEN,
        "another localhost port must not be able to call mutating Studio APIs"
    );

    let pna_opt = client
        .request(reqwest::Method::OPTIONS, format!("{base}/api/health"))
        .header("Origin", "https://ricafort.github.io")
        .header("Access-Control-Request-Private-Network", "true")
        .send()
        .await
        .expect("pna preflight");
    assert_eq!(pna_opt.status(), reqwest::StatusCode::NO_CONTENT);
    assert_eq!(
        pna_opt
            .headers()
            .get("access-control-allow-private-network")
            .and_then(|v| v.to_str().ok()),
        Some("true")
    );

    // DNS rebinding Host header rejected cleanly.
    let rebind = client
        .get(format!("{base}/api/status"))
        .header("Host", format!("evil.rebind.test:{}", addr.port()))
        .send()
        .await
        .expect("rebind");
    assert_eq!(rebind.status(), reqwest::StatusCode::FORBIDDEN);

    // 4. W3-P0-3: Close Family PIN Mode bypass (cannot overwrite PIN or mute/refuse while locked).
    let lock_ok = client
        .post(format!("{base}/api/safety/family-mode"))
        .json(&serde_json::json!({
            "enable": true,
            "pin": "4829",
            "allowlist": [creator_hex],
            "hide_comments": true,
            "disable_global_search": true
        }))
        .send()
        .await
        .expect("enable family mode");
    assert_eq!(lock_ok.status(), reqwest::StatusCode::OK);

    let overwrite_attempt = client
        .post(format!("{base}/api/safety/family-mode"))
        .json(&serde_json::json!({
            "enable": true,
            "pin": "0000",
            "allowlist": []
        }))
        .send()
        .await
        .expect("overwrite family mode");
    assert_eq!(
        overwrite_attempt.status(),
        reqwest::StatusCode::FORBIDDEN,
        "must reject overwriting an already-locked Family Mode PIN"
    );

    let mute_while_locked = client
        .post(format!("{base}/api/safety/mute-channel"))
        .json(&serde_json::json!({ "channel_id": "a".repeat(64), "muted": true }))
        .send()
        .await
        .expect("mute locked");
    assert_eq!(mute_while_locked.status(), reqwest::StatusCode::FORBIDDEN);

    let refuse_while_locked = client
        .post(format!("{base}/api/safety/refuse-blob"))
        .json(&serde_json::json!({ "blob_hash": "b".repeat(64), "refused": true }))
        .send()
        .await
        .expect("refuse locked");
    assert_eq!(refuse_while_locked.status(), reqwest::StatusCode::FORBIDDEN);

    let wrong_unlock = client
        .post(format!("{base}/api/safety/family-mode"))
        .json(&serde_json::json!({ "enable": false, "pin": "0000" }))
        .send()
        .await
        .expect("wrong unlock");
    assert_eq!(wrong_unlock.status(), reqwest::StatusCode::FORBIDDEN);

    let right_unlock = client
        .post(format!("{base}/api/safety/family-mode"))
        .json(&serde_json::json!({ "enable": false, "pin": "4829" }))
        .send()
        .await
        .expect("right unlock");
    assert_eq!(right_unlock.status(), reqwest::StatusCode::OK);

    // 5. W3-P0-2: LAN Companion security headers, safe DOM (no innerHTML), and PIN lockout (429).
    let lan_on: serde_json::Value = client
        .post(format!("{base}/api/lan-pair"))
        .json(&serde_json::json!({ "enabled": true }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let lan_url = lan_on["url"].as_str().unwrap();
    let lan_pin = lan_on["pin"].as_str().unwrap();
    let lan_base = lan_url.split("/?pin=").next().unwrap();

    let lan_home = client
        .get(format!("{lan_base}/?pin={lan_pin}"))
        .send()
        .await
        .unwrap();
    assert_eq!(lan_home.status(), reqwest::StatusCode::OK);
    assert_eq!(
        lan_home
            .headers()
            .get("x-frame-options")
            .and_then(|v| v.to_str().ok()),
        Some("DENY")
    );
    assert!(lan_home.headers().get("content-security-policy").is_some());
    let lan_html = lan_home.text().await.unwrap();
    assert!(
        !lan_html.contains("innerHTML"),
        "LAN companion HTML must use safe DOM textContent instead of innerHTML"
    );

    // 5 wrong PIN attempts must trigger 429 Too Many Requests lockout.
    let mut last_status = reqwest::StatusCode::OK;
    for attempt in 0..5 {
        let wrong = format!("{:06}", 100_000 + attempt);
        let pin_try = if wrong == lan_pin { "999999" } else { &wrong };
        last_status = client
            .get(format!("{lan_base}/lan/videos?pin={pin_try}"))
            .send()
            .await
            .unwrap()
            .status();
    }
    assert_eq!(
        last_status,
        reqwest::StatusCode::TOO_MANY_REQUESTS,
        "5 consecutive wrong LAN PIN attempts must lock out with 429"
    );

    // 6. W3-P0-7: Member stream sniffs real MIME (`audio/mpeg` for ID3 MP3) instead of `video/mp4`.
    let mp3_file = dir.path().join("vip-podcast.mp3");
    std::fs::write(&mp3_file, b"ID3\x03\x00\x00\x00\x00\x00\x00VIP-PODCAST-AUDIO").unwrap();
    let pub_audio: serde_json::Value = client
        .post(format!("{base}/api/publish"))
        .json(&serde_json::json!({
            "file_path": mp3_file.to_string_lossy(),
            "kind": "audio",
            "title": "VIP Audio Episode",
            "description_md": "Members-only MP3",
            "member_tier_id": "audio-vip"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let audio_blob = pub_audio["blob"].as_str().unwrap();
    let audio_stream = client
        .get(format!(
            "{base}/api/member-stream/{creator_hex}/{audio_blob}/audio-vip"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(audio_stream.status(), reqwest::StatusCode::OK);
    assert_eq!(
        audio_stream
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("audio/mpeg")
    );

    // 7. W3-P1-3: Static site ZIP export uses a temp dir and MUST NOT delete `<data_dir>/static-site-export`.
    let user_export_dir = dir.path().join("static-site-export");
    std::fs::create_dir_all(&user_export_dir).unwrap();
    let marker = user_export_dir.join("keep.txt");
    std::fs::write(&marker, b"user-folder-export").unwrap();
    let zip_resp = client
        .get(format!("{base}/api/export/static-site.zip"))
        .send()
        .await
        .unwrap();
    assert_eq!(zip_resp.status(), reqwest::StatusCode::OK);
    let zip_bytes = zip_resp.bytes().await.unwrap();
    assert!(zip_bytes.starts_with(b"PK\x03\x04"));
    assert!(
        marker.exists(),
        "ZIP download must not delete the user's persistent static-site-export folder"
    );

    // 8. W3-P1-2 + W3-P0-6: Imported subscriptions persist across graceful shutdown & restart!
    // Also verify oversized thumbnail uploads drain cleanly and return HTTP 413 (not TCP RST).
    let oversized_thumb = vec![0x42u8; (10 * 1024 * 1024) + 65_536];
    let oversized_resp = client
        .post(format!("{base}/api/upload-thumbnail?filename=huge.png"))
        .body(oversized_thumb)
        .send()
        .await
        .expect("oversized thumbnail must receive clean HTTP 413 instead of TCP reset");
    assert_eq!(oversized_resp.status(), reqwest::StatusCode::PAYLOAD_TOO_LARGE);
    let oversized_msg = oversized_resp.text().await.unwrap();
    assert!(
        oversized_msg.contains("10 MB"),
        "413 body should explain the 10 MB image cap: {oversized_msg}"
    );

    let imp = client
        .post(format!("{base}/api/import-subscriptions"))
        .json(&serde_json::json!({
            "content": "Channel Id,Channel Url,Channel Title\nUCpersist123,https://youtube.com/channel/UCpersist123,PersistedChan\n"
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(imp.status(), reqwest::StatusCode::OK);

    // Trigger graceful shutdown via `/api/shutdown` and await server task completion (proves clean exit).
    let shut = client
        .post(format!("{base}/api/shutdown"))
        .send()
        .await
        .unwrap();
    assert_eq!(shut.status(), reqwest::StatusCode::OK);
    tokio::time::timeout(std::time::Duration::from_secs(5), handle)
        .await
        .expect("graceful shutdown must finish within 5s")
        .expect("server task clean exit");

    // Restart a fresh daemon on the same `data_dir` and verify `imported_subs` survived!
    let daemon2 = LocalDaemon::start(
        "wave3test".to_string(),
        NodeConfig {
            data_dir: dir.path().to_path_buf(),
            relay: RelaySetting::Disabled,
            enable_mdns: false,
            enable_mainline_dht: false,
            ..NodeConfig::default()
        },
    )
    .await
    .expect("restart daemon");
    let (shutdown_tx2, _rx2) = tokio::sync::watch::channel(false);
    let (addr2, handle2) =
        serve_local_shell_with_shutdown(daemon2, 0, Some(shutdown_tx2.clone()))
            .await
            .expect("restart shell");
    let status2: serde_json::Value = client
        .get(format!("http://{addr2}/api/status"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        status2["imported_subscriptions"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|s| s["external_channel_id"] == "UCpersist123")),
        "imported subscriptions must persist across restarts"
    );

    let _ = shutdown_tx2.send(true);
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), handle2).await;
}

#[test]
fn wave4_ui_navigation_persistence_and_firefox_mv3_companion_invariants() {
    let ui_html = include_str!("../ui/index.html").replace("\r\n", "\n");
    let mut ui_js = include_str!("../ui/assets/app.js").replace("\r\n", "\n");
    for (_name, body) in localpeer_app::STUDIO_JS_MODULES {
        ui_js.push('\n');
        ui_js.push_str(&body.replace("\r\n", "\n"));
    }
    // W6-P3-3 + v0.8.0: HTML loads external /assets/app.css & native ES-module /assets/app.js with zero inline scripts/handlers.
    assert!(ui_html.contains("<link rel=\"stylesheet\" href=\"/assets/app.css\" />"));
    assert!(ui_html.contains("<script type=\"module\" src=\"/assets/app.js\"></script>"));
    assert!(!ui_html.contains("onclick="));
    // W4-P1-1: F5 refresh navigation persistence + Back/Forward history listeners.
    assert!(ui_js.contains("function setRouteHash("));
    assert!(ui_js.contains("#studio/${hashTab}"));
    assert!(ui_js.contains("#viewer/${tab}"));
    assert!(ui_js.contains("window.addEventListener(\"hashchange\""));
    assert!(ui_js.contains("window.addEventListener(\"popstate\""));
    // W4-P1-3: Playlist capture listener calls stopPropagation().
    assert!(ui_js.contains("e.stopPropagation();\n        appState.activePlaylist = pl;"));
    // W4-P1-4: Upload modal resets generatedVttPath and preserves pre-filled pub-title.
    assert!(ui_js.contains("generatedVttPath = null;"));
    assert!(ui_js.contains("if (!titleEl.value.trim())"));
    // W4-P1-5: Per-video upload visibility never toggles channel-wide /api/discovery-settings.
    assert!(
        !ui_js.contains("public_discovery: visibility === \"public\""),
        "per-video visibility dropdown must not overwrite channel-wide public_discovery"
    );
    // W4-P1-6: Video hotkeys scoped strictly to active #tab-viewer and closed modals.
    assert!(ui_js.contains("if (!document.getElementById(\"tab-viewer\")?.classList.contains(\"active\")) return;"));
    // W4-P1-7: Profile save preserves non-fiat/non-bolt12 payment links.
    assert!(ui_js.contains("p.kind !== \"fiat\" && p.kind !== \"bolt12\""));
    // W4-P1-8: loadCreation race guard & livePollInFlight overlap guard.
    assert!(ui_js.contains("const mySeq = ++loadCreationSeq;"));
    assert!(ui_js.contains("if (!watchingLive || livePollInFlight) return;"));
    // Auto-optimize oversized thumbnails/avatars/banners before upload so 4K PNGs never hit 413.
    assert!(ui_js.contains("export async function prepareImageForUpload("));

    // W4-P1-2: Firefox MV3 Promise API, 4780..4795 scan, channel_id verification, and dynamic timestamp.
    let bg_js = include_str!("../../../extensions/browser-companion/background.js");
    let content_js = include_str!("../../../extensions/browser-companion/content.js");
    let popup_js = include_str!("../../../extensions/browser-companion/popup.js");
    assert!(bg_js.contains("Array.from({ length: 16 }, (_, i) => 4780 + i)"));
    assert!(bg_js.contains("typeof data.channel_id === \"string\""));
    assert!(bg_js.contains("if (isFirefoxPromiseApi)"));
    assert!(content_js.contains("withDynamicTimestamp"));
    assert!(content_js.contains("expectedGen !== navGeneration"));
    assert!(content_js.contains("if (!hasSpaNavigated)"));
    assert!(popup_js.contains("isFirefoxPromiseApi"));

    // Legal compliance & domain isolation (`VULN-3`): static GitHub Pages launcher (`docs/index.html`)
    // MUST NEVER allow arbitrary external `https:` in `media-src` / `img-src` or auto-assign
    // third-party `https://` mirrors to `<video>.src`.
    let docs_launcher = include_str!("../../../docs/index.html").replace("\r\n", "\n");
    assert!(
        docs_launcher.contains("media-src 'self' http://127.0.0.1:*;"),
        "docs/index.html CSP must restrict inline media playback strictly to 'self' and 127.0.0.1 loopback"
    );
    assert!(
        !docs_launcher.contains("media-src 'self' https:"),
        "docs/index.html must not permit arbitrary third-party https: inline video framing"
    );
    assert!(docs_launcher.contains("mirrorInfo.kind === \"loopback\""));
    assert!(!ui_html.contains("onclick="));
}

#[tokio::test]
async fn zero_custody_illegal_content_block_purge_report_class1a_search_and_zero_trust_thumb_gate() {
    let dir = TempDir::new().expect("tempdir");
    let cfg = NodeConfig {
        data_dir: dir.path().to_path_buf(),
        relay: RelaySetting::Disabled,
        enable_mdns: false,
        enable_mainline_dht: false,
        public_discovery: false,
        unknown_key_pow_bits: 0,
        ..NodeConfig::default()
    };
    let daemon = LocalDaemon::start("safe-studio".to_string(), cfg)
        .await
        .expect("start daemon");
    let (shutdown_tx, _shutdown_rx) = tokio::sync::watch::channel(false);
    let (addr, handle) =
        localpeer_app::serve_local_shell_with_shutdown(daemon, 0, Some(shutdown_tx.clone()))
            .await
            .expect("serve shell");
    let base = format!("http://{addr}");
    let client = reqwest::Client::new();

    // 1. Class 1A prohibited CSAM search deterrence (`VULN-8`): blocks query immediately with
    //    confidential prevention & reporting helplines and zero results.
    let blocked_search: serde_json::Value = client
        .get(format!("{base}/api/discover?q=child%20pornography"))
        .send()
        .await
        .expect("class1a search")
        .json()
        .await
        .expect("class1a json");
    assert_eq!(blocked_search["class1a_search_blocked"], true);
    assert_eq!(
        blocked_search["items"].as_array().map(|a| a.len()),
        Some(0)
    );
    assert!(
        blocked_search["helplines"]
            .as_array()
            .is_some_and(|arr| !arr.is_empty()),
        "Class 1A block response must surface Stop It Now! / eSafety helplines"
    );

    // Normal technical search (`child process`) MUST NOT be blocked.
    let clean_search: serde_json::Value = client
        .get(format!("{base}/api/discover?q=child%20process"))
        .send()
        .await
        .expect("clean search")
        .json()
        .await
        .expect("clean json");
    assert_eq!(clean_search["class1a_search_blocked"], false);

    // 2. 0-trust remote thumbnail gate (`VULN-1`): requesting `/api/thumb/{stranger}/{blob}`
    //    WITHOUT `?confirm=1` MUST return 403 Forbidden without dialing any remote peer!
    let stranger_hex = "99".repeat(32);
    let dummy_blob_hex = "aa".repeat(32);
    let unconfirmed_thumb = client
        .get(format!("{base}/api/thumb/{stranger_hex}/{dummy_blob_hex}"))
        .send()
        .await
        .expect("unconfirmed 0-trust thumb");
    assert_eq!(
        unconfirmed_thumb.status(),
        reqwest::StatusCode::FORBIDDEN,
        "0-trust remote thumbnail must require explicit ?confirm=1 user click"
    );

    // 3. Publish a local test file, verify it appears in `/api/discover`, then invoke
    //    `POST /api/safety/block-and-report` and verify physical disk purge + 451 gateway block +
    //    zero-custody forensic metadata receipt + opaque BadBits pack (`VULN-4`, `VULN-5`, `VULN-8`)!
    let sample_file = dir.path().join("suspect.mp4");
    std::fs::write(&sample_file, b"0000ftypisom-suspect-test-bytes-for-purge").unwrap();
    let pub_resp: serde_json::Value = client
        .post(format!("{base}/api/publish"))
        .json(&serde_json::json!({
            "file_path": sample_file.to_string_lossy(),
            "title": "Suspect Upload",
            "description_md": "Test item to purge",
            "tags": ["test"]
        }))
        .send()
        .await
        .expect("publish test item")
        .json()
        .await
        .expect("publish json");
    let blob_hex = pub_resp["blob"].as_str().expect("blob hex").to_string();
    let slug = pub_resp["slug"].as_str().expect("slug").to_string();

    let disc_before: serde_json::Value = client
        .get(format!("{base}/api/discover?q=Suspect"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let stream_url = disc_before["items"][0]["stream_url"]
        .as_str()
        .expect("stream_url")
        .to_string();

    let report_resp: serde_json::Value = client
        .post(format!("{base}/api/safety/block-and-report"))
        .json(&serde_json::json!({
            "blob_hash": blob_hex,
            "channel_id": stranger_hex,
            "slug": slug,
            "reason": "Offline legal compliance purge test"
        }))
        .send()
        .await
        .expect("block-and-report")
        .json()
        .await
        .expect("block-and-report json");

    assert_eq!(report_resp["ok"], true);
    assert_eq!(
        report_resp["local_disk_purged"], true,
        "block-and-report must physically erase cached bytes from FsStore"
    );
    assert_eq!(
        report_resp["receipt"]["blob_hash_blake3"].as_str(),
        Some(blob_hex.as_str())
    );
    assert!(
        report_resp["receipt"]["official_hotlines"]
            .as_array()
            .is_some_and(|arr| arr.len() >= 4)
    );
    let opaque_pack_str = serde_json::to_string(&report_resp["signed_opaque_pack"]).unwrap();
    assert!(
        !opaque_pack_str.contains(&blob_hex),
        "signed_opaque_pack must use irreversible BadBits double-hashing and never contain raw blob_hex"
    );

    // Loopback HTTP 206 gateway MUST now reject `/blob/{hash}` with 451 Unavailable For Legal Reasons,
    // and `/api/discover?q=Suspect` MUST return 0 items (scrubbed from SQLite & Tantivy!).
    let gw_after = client.get(&stream_url).send().await.expect("gateway after purge");
    assert_eq!(
        gw_after.status(),
        reqwest::StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS
    );
    let disc_after: serde_json::Value = client
        .get(format!("{base}/api/discover?q=Suspect"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        disc_after["items"].as_array().map(|a| a.len()),
        Some(0),
        "purged item must disappear from both SQLite and Tantivy full-text search"
    );

    let _ = shutdown_tx.send(true);
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), handle).await;
}

#[tokio::test]
async fn calm_homepage_pagination_scoped_peers_and_no_auto_refresh_flicker() {
    // 1. Static UI & CSP regression check:
    //    - Verify `app.js` no longer runs the old 5-second `refreshDiscover(false)` DOM-wipe timer.
    //    - Verify quiet background update banner (`checkDiscoverUpdatesQuietly`, `new-videos-banner`),
    //      manual refresh (`btn-refresh-discover`), pagination (`btn-discover-load-more`), and
    //      collapsed swarm peers drawer (`swarm-peers-details`) are wired with zero inline `onclick=`.
    let mut app_js = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/ui/assets/app.js"
    ))
    .expect("read ui/assets/app.js");
    for (_name, body) in localpeer_app::STUDIO_JS_MODULES {
        app_js.push('\n');
        app_js.push_str(body);
    }
    let index_html = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/ui/index.html"
    ))
    .expect("read ui/index.html");

    assert!(
        !app_js.contains("}, 5000);"),
        "Homepage must not run a 5-second auto-refresh loop that rebuilds the Discover grid DOM"
    );
    assert!(app_js.contains("checkDiscoverUpdatesQuietly"));
    assert!(app_js.contains("DISCOVER_PAGE_SIZE = 24"));
    assert!(index_html.contains("id=\"new-videos-banner\""));
    assert!(index_html.contains("id=\"btn-refresh-discover\""));
    assert!(index_html.contains("id=\"btn-discover-load-more\""));
    assert!(index_html.contains("id=\"swarm-peers-details\""));
    assert!(
        !index_html.to_ascii_lowercase().contains("onclick="),
        "ui/index.html must remain 100% free of inline onclick= attributes for strict CSP"
    );

    // 2. Live `/api/discover` pagination (`limit`, `offset`, `has_more`, `next_offset`, `total_items`)
    //    and scoped `featured_peers` verification (100% offline):
    let dir = TempDir::new().expect("tempdir");
    let cfg = NodeConfig {
        data_dir: dir.path().to_path_buf(),
        relay: RelaySetting::Disabled,
        enable_mdns: false,
        enable_mainline_dht: false,
        public_discovery: false,
        unknown_key_pow_bits: 0,
        ..NodeConfig::default()
    };
    let daemon = LocalDaemon::start("paged-studio".to_string(), cfg)
        .await
        .expect("start daemon");
    let (shutdown_tx, _shutdown_rx) = tokio::sync::watch::channel(false);
    let (addr, handle) =
        localpeer_app::serve_local_shell_with_shutdown(daemon, 0, Some(shutdown_tx.clone()))
            .await
            .expect("serve shell");
    let base = format!("http://{addr}");
    let client = reqwest::Client::new();

    for idx in 1..=5 {
        let fpath = dir.path().join(format!("clip_{idx}.mp4"));
        std::fs::write(&fpath, format!("0000ftypisom-paged-clip-{idx}").as_bytes()).unwrap();
        let resp = client
            .post(format!("{base}/api/publish"))
            .json(&serde_json::json!({
                "file_path": fpath.to_string_lossy(),
                "title": format!("Paged Clip {idx}"),
                "description_md": "Pagination test clip",
                "tags": ["rust"]
            }))
            .send()
            .await
            .expect("publish clip");
        assert!(resp.status().is_success());
    }

    let p1: serde_json::Value = client
        .get(format!("{base}/api/discover?limit=2&offset=0"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(p1["total_items"], 5);
    assert_eq!(p1["limit"], 2);
    assert_eq!(p1["offset"], 0);
    assert_eq!(p1["has_more"], true);
    assert_eq!(p1["next_offset"], 2);
    assert_eq!(p1["items"].as_array().map(|a| a.len()), Some(2));
    assert_eq!(p1["top_item_keys"].as_array().map(|a| a.len()), Some(5));
    assert_eq!(
        p1["featured_peers"].as_array().map(|a| a.len()),
        Some(0),
        "unsubscribed/unverified peers must never dump onto Homepage featured_peers"
    );

    let p2: serde_json::Value = client
        .get(format!("{base}/api/discover?limit=2&offset=2"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(p2["has_more"], true);
    assert_eq!(p2["next_offset"], 4);
    assert_eq!(p2["items"].as_array().map(|a| a.len()), Some(2));

    let p3: serde_json::Value = client
        .get(format!("{base}/api/discover?limit=2&offset=4"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(p3["has_more"], false);
    assert_eq!(p3["next_offset"], 5);
    assert_eq!(p3["items"].as_array().map(|a| a.len()), Some(1));

    let mut seen_slugs = std::collections::HashSet::new();
    for page in [&p1, &p2, &p3] {
        for item in page["items"].as_array().unwrap() {
            let slug = item["slug"].as_str().unwrap().to_string();
            assert!(
                seen_slugs.insert(slug),
                "paginated slices must be 100% duplicate-free across offsets"
            );
        }
    }
    assert_eq!(seen_slugs.len(), 5);

    // 3. Visual NSFW bait-and-switch playback guard (`VULN-7`):
    //    - Verify UI wires `#visual-nsfw-watch-shield` and `/api/safety/scan-visual-frame`.
    //    - Clean 64x64 game cover frame -> `flagged: false`, `should_pause_and_blur: false`.
    //    - Spliced explicit 64x64 frame from an unsubscribed remote stranger -> `flagged: true`,
    //      `should_pause_and_blur: true`, and persists `"visual-nsfw"` in `safety_policy.json`.
    //    - Same explicit frame from the viewer's own channel -> `bypassed_for_subscription: true`,
    //      `should_pause_and_blur: false` (Non-Ban / Direct-Subscription Bypass invariant).
    assert!(index_html.contains("id=\"visual-nsfw-watch-shield\""));
    assert!(app_js.contains("/api/safety/scan-visual-frame"));

    let stranger_creator = "88".repeat(32);
    let bait_blob = "77".repeat(32);

    let mut clean_rgb = vec![18u8; localpeer_ai::RGB64_FRAME_BYTES];
    for i in (0..clean_rgb.len()).step_by(3) {
        clean_rgb[i] = 20;
        clean_rgb[i + 1] = 32;
        clean_rgb[i + 2] = 54;
    }
    let clean_hex: String = clean_rgb.iter().map(|b| format!("{b:02x}")).collect();
    let clean_scan: serde_json::Value = client
        .post(format!("{base}/api/safety/scan-visual-frame"))
        .json(&serde_json::json!({
            "blob_hash": bait_blob,
            "creator_id": stranger_creator,
            "frame_hex": clean_hex,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(clean_scan["flagged"], false);
    assert_eq!(clean_scan["should_pause_and_blur"], false);

    let mut explicit_rgb = vec![18u8; localpeer_ai::RGB64_FRAME_BYTES];
    for r in 6..58usize {
        for c in 10..54usize {
            let idx = (r * localpeer_ai::RGB64_DIM + c) * 3;
            let dx = (c as f32 - 32.0) / 22.0;
            let dy = (r as f32 - 32.0) / 26.0;
            let falloff = ((dx * dx + dy * dy).min(1.0) * 42.0) as u8;
            explicit_rgb[idx] = 224u8.saturating_sub(falloff);
            explicit_rgb[idx + 1] = 166u8.saturating_sub((falloff * 4) / 5);
            explicit_rgb[idx + 2] = 134u8.saturating_sub((falloff * 3) / 4);
        }
    }
    let explicit_hex: String = explicit_rgb.iter().map(|b| format!("{b:02x}")).collect();
    let stranger_scan: serde_json::Value = client
        .post(format!("{base}/api/safety/scan-visual-frame"))
        .json(&serde_json::json!({
            "blob_hash": bait_blob,
            "creator_id": stranger_creator,
            "frame_hex": explicit_hex,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(stranger_scan["flagged"], true);
    assert_eq!(stranger_scan["should_pause_and_blur"], true);
    assert_eq!(stranger_scan["label"], "visual-nsfw");

    // Verify own channel bypasses advisory blur even on explicit frames (`AGENTS.md` §1.2).
    let status_json: serde_json::Value = client
        .get(format!("{base}/api/status"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let self_creator = status_json["channel_id"].as_str().unwrap();
    let self_scan: serde_json::Value = client
        .post(format!("{base}/api/safety/scan-visual-frame"))
        .json(&serde_json::json!({
            "blob_hash": "66".repeat(32),
            "creator_id": self_creator,
            "frame_hex": explicit_hex,
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(self_scan["flagged"], true);
    assert_eq!(self_scan["bypassed_for_subscription"], true);
    assert_eq!(self_scan["should_pause_and_blur"], false);

    let _ = shutdown_tx.send(true);
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), handle).await;
}

#[tokio::test]
async fn zero_install_public_base_url_upgrades_public_share_urls_and_skips_members() {
    let dir = TempDir::new().unwrap();
    let daemon = LocalDaemon::start(
        "sharecreator".to_string(),
        NodeConfig {
            data_dir: dir.path().to_path_buf(),
            relay: RelaySetting::Disabled,
            enable_mdns: false,
            enable_mainline_dht: false,
            unknown_key_pow_bits: 0,
            ..NodeConfig::default()
        },
    )
    .await
    .expect("start daemon");

    // Publish one public video and one encrypted members-only video.
    let pub_file = dir.path().join("public-share.mp4");
    std::fs::write(&pub_file, b"public-share-video-bytes").unwrap();
    let pub_env = daemon
        .node()
        .publish_file(
            &pub_file,
            "Public Share Test".to_string(),
            "Testing zero-install share links".to_string(),
            localpeer_proto::MediaKind::Video,
            Some("public-share-test".to_string()),
        )
        .await
        .expect("publish public video");
    let pub_blob = pub_env.payload.renditions[0].blob.to_hex();

    let priv_file = dir.path().join("member-share.mp4");
    std::fs::write(&priv_file, b"member-only-secret-bytes").unwrap();
    let priv_env = daemon
        .node()
        .publish_member_only_media(
            &priv_file,
            None,
            None,
            "Members Only Share Test".to_string(),
            "Encrypted video must never use a public web share link".to_string(),
            localpeer_proto::MediaKind::Video,
            vec!["vip".to_string()],
            None,
            vec![],
            "vip".to_string(),
        )
        .await
        .expect("publish member video");
    let priv_slug = priv_env.payload.slug.clone();
    let priv_blob = priv_env.payload.renditions[0].blob.to_hex();
    let creator_hex = daemon.node().channel_id().to_hex();

    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let (addr, handle) = serve_local_shell_with_shutdown(daemon, 0, Some(shutdown_tx.clone()))
        .await
        .expect("serve local shell");
    let _ = shutdown_rx;
    let base = format!("http://{addr}");
    let client = reqwest::Client::new();

    // 1. Default `share_url` (no `public_base_url`) uses `#watch/<creator>/<blob>` with no `?m=`.
    let status_default: serde_json::Value = client
        .get(format!("{base}/api/status"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let creations_default = status_default["creations"].as_array().unwrap();
    let pub_default = creations_default
        .iter()
        .find(|c| c["slug"] == "public-share-test")
        .unwrap()["share_url"]
        .as_str()
        .unwrap();
    assert!(pub_default.ends_with(&format!("#watch/{creator_hex}/{pub_blob}")));
    assert!(!pub_default.contains("?m="));

    // 2. Reject hostile `javascript:` / non-HTTPS `public_base_url`.
    let bad_js = client
        .post(format!("{base}/api/social-announce/config"))
        .json(&serde_json::json!({ "public_base_url": "javascript:alert(1)" }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_js.status(), reqwest::StatusCode::BAD_REQUEST);

    let bad_http = client
        .post(format!("{base}/api/social-announce/config"))
        .json(&serde_json::json!({ "public_base_url": "http://videos.example.com" }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad_http.status(), reqwest::StatusCode::BAD_REQUEST);

    // 3. Configure a valid creator `public_base_url` and verify public share links upgrade
    //    while members-only share links remain strictly on `#watch/<creator>/<blob>`.
    let ok_save = client
        .post(format!("{base}/api/social-announce/config"))
        .json(&serde_json::json!({ "public_base_url": "https://videos.example.com/" }))
        .send()
        .await
        .unwrap();
    assert_eq!(ok_save.status(), reqwest::StatusCode::OK);
    let save_json: serde_json::Value = ok_save.json().await.unwrap();
    assert_eq!(save_json["public_base_url"], "https://videos.example.com");

    let status_upgraded: serde_json::Value = client
        .get(format!("{base}/api/status"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let creations_upgraded = status_upgraded["creations"].as_array().unwrap();
    let pub_upgraded = creations_upgraded
        .iter()
        .find(|c| c["slug"] == "public-share-test")
        .unwrap()["share_url"]
        .as_str()
        .unwrap();
    assert_eq!(
        pub_upgraded,
        "https://videos.example.com/watch/public-share-test.html"
    );

    let priv_upgraded = creations_upgraded
        .iter()
        .find(|c| c["slug"] == priv_slug)
        .unwrap()["share_url"]
        .as_str()
        .unwrap();
    assert!(priv_upgraded.ends_with(&format!("#watch/{creator_hex}/{priv_blob}")));
    assert!(!priv_upgraded.contains("videos.example.com"));

    let _ = shutdown_tx.send(true);
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), handle).await;
}

#[tokio::test]
async fn member_stream_supports_lpenc1_chunk_crossing_http206_and_416() {
    let dir = TempDir::new().unwrap();
    let daemon = LocalDaemon::start(
        "vipstreamcreator".to_string(),
        NodeConfig {
            data_dir: dir.path().to_path_buf(),
            relay: RelaySetting::Disabled,
            enable_mdns: false,
            enable_mainline_dht: false,
            unknown_key_pow_bits: 0,
            ..NodeConfig::default()
        },
    )
    .await
    .expect("start daemon");

    // 600 KiB synthetic MP4 spanning 3 `LPENC1` chunks (256 KiB each).
    let mut member_bytes = vec![0u8; 600 * 1024];
    member_bytes[4..8].copy_from_slice(b"ftyp");
    for (i, b) in member_bytes.iter_mut().enumerate().skip(16) {
        *b = (i.wrapping_mul(29) % 256) as u8;
    }
    let media_path = dir.path().join("vip-seek.mp4");
    std::fs::write(&media_path, &member_bytes).unwrap();

    let env = daemon
        .node()
        .publish_member_only_media(
            &media_path,
            None,
            None,
            "VIP Seekable 4K Test".to_string(),
            "Chunked LPENC1 streaming".to_string(),
            localpeer_proto::MediaKind::Video,
            vec!["vip".to_string()],
            None,
            vec![],
            "vip".to_string(),
        )
        .await
        .expect("publish LPENC1 member video");
    let creator_hex = daemon.node().channel_id().to_hex();
    let blob_hex = env.payload.renditions[0].blob.to_hex();

    let (shutdown_tx, _shutdown_rx) = tokio::sync::watch::channel(false);
    let (addr, handle) = serve_local_shell_with_shutdown(daemon, 0, Some(shutdown_tx.clone()))
        .await
        .expect("serve local shell");
    let base = format!("http://{addr}");
    let client = reqwest::Client::new();
    let url = format!("{base}/api/member-stream/{creator_hex}/{blob_hex}/vip");

    // 1. Mid-file Range crossing chunk 0 -> chunk 1 -> chunk 2 returns exact 206 bytes.
    let start = 256 * 1024 - 19;
    let end = 512 * 1024 + 55;
    let r206 = client
        .get(&url)
        .header("Range", format!("bytes={start}-{end}"))
        .send()
        .await
        .unwrap();
    assert_eq!(r206.status(), reqwest::StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        r206.headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok()),
        Some(format!("bytes {start}-{end}/{}", member_bytes.len()).as_str())
    );
    assert_eq!(
        r206.headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok()),
        Some("video/mp4")
    );
    let body = r206.bytes().await.unwrap();
    assert_eq!(body.as_ref(), &member_bytes[start..=end]);

    // 2. Out-of-bounds Range returns 416 Range Not Satisfiable.
    let r416 = client
        .get(&url)
        .header("Range", format!("bytes={}-", member_bytes.len() + 100))
        .send()
        .await
        .unwrap();
    assert_eq!(r416.status(), reqwest::StatusCode::RANGE_NOT_SATISFIABLE);

    let _ = shutdown_tx.send(true);
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), handle).await;
}

#[tokio::test]
async fn bandwidth_and_remote_seedbox_rpc_studio_routes() {
    let studio_dir = tempfile::tempdir().unwrap();
    let seedbox_dir = tempfile::tempdir().unwrap();

    let daemon = LocalDaemon::start(
        "studio-user".to_string(),
        NodeConfig {
            data_dir: studio_dir.path().to_path_buf(),
            relay: RelaySetting::Disabled,
            enable_mdns: false,
            enable_mainline_dht: false,
            public_discovery: false,
            ..NodeConfig::default()
        },
    )
    .await
    .expect("start studio daemon");
    let studio_ch = daemon.node().channel_id();

    let seedbox = localpeer_node::LocalPeerNode::start(
        localpeer_proto::SigningIdentity::from_seed([77u8; 32]),
        NodeConfig {
            data_dir: seedbox_dir.path().to_path_buf(),
            relay: RelaySetting::Disabled,
            enable_mdns: false,
            enable_mainline_dht: false,
            public_discovery: false,
            ..NodeConfig::default()
        },
    )
    .await
    .expect("start remote seedbox");
    seedbox
        .publish_channel_profile("Remote Box".into(), "remotebox".into(), "Seedbox".into())
        .await
        .unwrap();
    seedbox
        .authorize_device_subkey(
            studio_ch,
            "Creator Studio".into(),
            localpeer_proto::DeviceSubKeyRole::SeedboxMirror,
            30,
        )
        .unwrap();
    let seedbox_ticket = serde_json::to_string(&seedbox.endpoint_addr()).unwrap();

    let (shutdown_tx, _shutdown_rx) = tokio::sync::watch::channel(false);
    let (addr, handle) = serve_local_shell_with_shutdown(daemon, 0, Some(shutdown_tx.clone()))
        .await
        .expect("serve local shell");
    let base = format!("http://{addr}");
    let client = reqwest::Client::new();

    // 1. Upload bandwidth GET/POST + /api/vault exposes max_upload_kbps.
    let bw0: serde_json::Value = client
        .get(format!("{base}/api/network/bandwidth"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(bw0["max_upload_kbps"].as_u64(), Some(0));

    let bw1: serde_json::Value = client
        .post(format!("{base}/api/network/bandwidth"))
        .json(&serde_json::json!({ "max_upload_mbps": 12 }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(bw1["max_upload_kbps"].as_u64(), Some(12_000));
    assert_eq!(bw1["max_upload_mbps"].as_u64(), Some(12));

    let vault: serde_json::Value = client
        .get(format!("{base}/api/vault"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(vault["max_upload_kbps"].as_u64(), Some(12_000));

    // 2. Authenticated irpc 1.0 remote seedbox control routes succeed.
    let rpc_status: serde_json::Value = client
        .post(format!("{base}/api/seedbox/rpc/status"))
        .json(&serde_json::json!({ "target": seedbox_ticket }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        rpc_status["channel_id"].as_str(),
        Some(seedbox.channel_id().to_hex().as_str())
    );
    assert!(
        rpc_status["handle"]
            .as_str()
            .is_some_and(|h| h.starts_with("@remotebox#"))
    );

    let rpc_settings: serde_json::Value = client
        .post(format!("{base}/api/seedbox/rpc/settings"))
        .json(&serde_json::json!({
            "target": seedbox_ticket,
            "budget_gb": 5,
            "auto_pin_enabled": true,
            "max_upload_kbps": 6_000
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(rpc_settings["max_upload_kbps"].as_u64(), Some(6_000));

    let _ = shutdown_tx.send(true);
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), handle).await;
    seedbox.shutdown().await.unwrap();
}

#[tokio::test]
async fn live_sse_events_push_segments_and_identity_storage_reports_status() {
    use futures_util::StreamExt;

    let dir = TempDir::new().expect("tempdir");
    let cfg = NodeConfig {
        data_dir: dir.path().to_path_buf(),
        relay: RelaySetting::Disabled,
        enable_mdns: false,
        enable_mainline_dht: false,
        ..NodeConfig::default()
    };
    let daemon = LocalDaemon::start("sse-live-test".to_string(), cfg)
        .await
        .expect("start daemon");
    let creator_hex = daemon.node().channel_id().to_hex();
    let (shutdown_tx, _rx) = tokio::sync::watch::channel(false);
    let (addr, handle) = serve_local_shell_with_shutdown(daemon, 0, Some(shutdown_tx.clone()))
        .await
        .expect("serve shell");
    let base = format!("http://{addr}");
    let client = reqwest::Client::new();

    // 1. `/api/identity/storage` returns non-secret backend posture without touching host OS keyring.
    let id_info: serde_json::Value = client
        .get(format!("{base}/api/identity/storage"))
        .send()
        .await
        .expect("identity storage")
        .json()
        .await
        .expect("json");
    assert_eq!(id_info["backend"].as_str(), Some("file-0600"));
    assert_eq!(id_info["protected_in_keyring"].as_bool(), Some(false));
    assert_eq!(id_info["key_file_present"].as_bool(), Some(true));

    // 2. Start live stream & connect to `/api/live/events/{creator}/{slug}` SSE feed.
    let started: serde_json::Value = client
        .post(format!("{base}/api/live/start"))
        .json(&serde_json::json!({
            "title": "SSE Push Test",
            "description_md": "Testing live SSE push",
            "tags": ["live"],
            "start_rtmp_listener": false
        }))
        .send()
        .await
        .expect("live start")
        .json()
        .await
        .expect("json");
    let slug = started["session"]["slug"].as_str().expect("slug").to_string();

    let sse_resp = client
        .get(format!("{base}/api/live/events/{creator_hex}/{slug}"))
        .send()
        .await
        .expect("open sse");
    assert_eq!(sse_resp.status(), reqwest::StatusCode::OK);
    let ct = sse_resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(ct.starts_with("text/event-stream"), "expected text/event-stream, got {ct}");

    let mut stream = sse_resp.bytes_stream();
    let first = tokio::time::timeout(std::time::Duration::from_secs(3), stream.next())
        .await
        .expect("snapshot timeout")
        .expect("snapshot item")
        .expect("snapshot bytes");
    let first_txt = String::from_utf8_lossy(&first);
    assert!(first_txt.contains("event: snapshot"), "got: {first_txt}");

    // 3. Ingest a segment and verify real-time push arrives as `event: segment`.
    let ingest = client
        .post(format!("{base}/api/live/ingest-segment?slug={slug}&seq=0&duration_ms=1000"))
        .body(b"\x1A\x45\xDF\xA3FAKE-WEBM-SEG0".to_vec())
        .send()
        .await
        .expect("ingest seg 0");
    assert_eq!(ingest.status(), reqwest::StatusCode::OK);

    let second = tokio::time::timeout(std::time::Duration::from_secs(3), stream.next())
        .await
        .expect("segment timeout")
        .expect("segment item")
        .expect("segment bytes");
    let second_txt = String::from_utf8_lossy(&second);
    assert!(second_txt.contains("event: segment"), "got: {second_txt}");
    assert!(second_txt.contains("\"seq\":0"), "got: {second_txt}");

    let _ = shutdown_tx.send(true);
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), handle).await;
}
