//! Offline end-to-end tests for `v0.8.0` Phase 2:
//! 1. Home-ISP upload bandwidth token-bucket limiter (`UploadBandwidthLimiter`) + restart persistence.
//! 2. Real `irpc 1.0` remote Studio <-> 24/7 seedbox control over `LOCALPEER_RPC_ALPN`,
//!    authenticated strictly by `ChannelId` / revocable `DeviceSubKeyGrant` (`SeedboxMirror` role).

use std::time::{Duration, Instant};

use localpeer_node::{LocalPeerNode, NodeConfig, RelaySetting, UploadBandwidthLimiter};
use localpeer_proto::{DeviceSubKeyRole, MediaKind, SigningIdentity};

fn offline_config(dir: &std::path::Path) -> NodeConfig {
    NodeConfig {
        data_dir: dir.to_path_buf(),
        relay: RelaySetting::Disabled,
        enable_mdns: false,
        enable_mainline_dht: false,
        public_discovery: false,
        unknown_key_pow_bits: 10,
        ..NodeConfig::default()
    }
}

#[tokio::test]
async fn upload_bandwidth_limiter_paces_sustained_bytes_and_unlimited_is_instant() {
    // Unlimited mode (0 kbps) must bypass locking/sleeping completely.
    let unlimited = UploadBandwidthLimiter::new(0);
    let t0 = Instant::now();
    unlimited.acquire(512 * 1024).await;
    assert!(
        t0.elapsed() < Duration::from_millis(50),
        "unlimited limiter unexpectedly delayed: {:?}",
        t0.elapsed()
    );

    // 1 Mbps = 1_000 kbps = 125_000 bytes/sec, burst = 32 KiB.
    // Acquiring 128 KiB (131_072 B) in 16 KiB slices leaves ~98_304 B to pace (~786 ms).
    let capped = UploadBandwidthLimiter::new(1_000);
    assert_eq!(capped.max_bytes_per_sec(), 125_000);
    let t1 = Instant::now();
    for _ in 0..8 {
        capped.acquire(16 * 1024).await;
    }
    let elapsed = t1.elapsed();
    assert!(
        elapsed >= Duration::from_millis(500),
        "expected ~786ms pacing for 128 KiB at 1 Mbps, got {:?}",
        elapsed
    );

    // Raising the cap to unlimited (0) clears prior debt immediately.
    let _ = capped.reserve(512 * 1024);
    capped.set_max_upload_kbps(0);
    let t2 = Instant::now();
    capped.acquire(256 * 1024).await;
    assert!(
        t2.elapsed() < Duration::from_millis(50),
        "disabling cap should clear debt immediately, took {:?}",
        t2.elapsed()
    );
}

#[tokio::test]
async fn irpc_remote_seedbox_auth_control_revocation_and_upload_cap_persistence() {
    let seedbox_dir = tempfile::tempdir().unwrap();
    let workstation_dir = tempfile::tempdir().unwrap();
    let stranger_dir = tempfile::tempdir().unwrap();

    let seedbox_id = SigningIdentity::from_seed([11u8; 32]);
    let workstation_id = SigningIdentity::from_seed([22u8; 32]);
    let stranger_id = SigningIdentity::from_seed([33u8; 32]);

    let seedbox = LocalPeerNode::start(seedbox_id.clone(), offline_config(seedbox_dir.path()))
        .await
        .unwrap();
    let workstation = LocalPeerNode::start(workstation_id, offline_config(workstation_dir.path()))
        .await
        .unwrap();
    let stranger = LocalPeerNode::start(stranger_id, offline_config(stranger_dir.path()))
        .await
        .unwrap();

    seedbox
        .publish_channel_profile("Home Seedbox".into(), "homebox".into(), "24/7 node".into())
        .await
        .unwrap();
    let seedbox_ticket = serde_json::to_string(&seedbox.endpoint_addr()).unwrap();
    let workstation_ticket = serde_json::to_string(&workstation.endpoint_addr()).unwrap();

    // 1. Unauthorized stranger MUST be rejected on LOCALPEER_RPC_ALPN.
    let (_sb_ch, stranger_client) = stranger.remote_rpc_client(&seedbox_ticket).unwrap();
    assert!(
        stranger_client.status().await.is_err(),
        "unauthorized peer must be denied LOCALPEER_RPC_ALPN access"
    );

    // 2. Least privilege: `ViewerSync` sub-key MUST NOT grant seedbox remote control.
    seedbox
        .authorize_device_subkey(
            workstation.channel_id(),
            "Living Room Tablet".into(),
            DeviceSubKeyRole::ViewerSync,
            30,
        )
        .unwrap();
    let (_sb_ch, ws_client) = workstation.remote_rpc_client(&seedbox_ticket).unwrap();
    assert!(
        ws_client.status().await.is_err(),
        "ViewerSync sub-key must not be permitted to call remote seedbox RPCs"
    );

    // 3. Upgrade workstation to `SeedboxMirror` (seq = 2) -> all control RPCs succeed.
    seedbox
        .authorize_device_subkey(
            workstation.channel_id(),
            "Creator Workstation".into(),
            DeviceSubKeyRole::SeedboxMirror,
            30,
        )
        .unwrap();

    // Recreate client after the closed unauthorized connection to get a fresh handshake.
    let (_sb_ch, authed_client) = workstation.remote_rpc_client(&seedbox_ticket).unwrap();
    let st = authed_client.status().await.unwrap();
    assert_eq!(st.channel_id, seedbox.channel_id().to_hex());
    assert!(st.handle.starts_with("@homebox#"));
    assert_eq!(st.max_upload_kbps, 0);

    // Adjust auto-pin budget (4 GiB) + home-ISP upload cap (8_000 kbps = 8 Mbps).
    let four_gib = 4u64 * 1024 * 1024 * 1024;
    let updated = authed_client
        .update_vault_settings(four_gib, true, Some(8_000))
        .await
        .unwrap();
    assert_eq!(updated.auto_pin_budget_bytes, four_gib);
    assert_eq!(updated.max_upload_kbps, 8_000);

    let st_after = authed_client.status().await.unwrap();
    assert_eq!(st_after.auto_pin_budget_bytes, four_gib);
    assert_eq!(st_after.max_upload_kbps, 8_000);

    // Publish a creation on workstation and instruct seedbox remotely to mirror & pin it.
    let sample_file = workstation_dir.path().join("demo.mp4");
    std::fs::write(&sample_file, vec![0x42u8; 64 * 1024]).unwrap();
    let created = workstation
        .publish_file(
            &sample_file,
            "Remote Mirror Demo".into(),
            "Mirrored via irpc 1.0".into(),
            MediaKind::Video,
            Some("remote-mirror-demo".into()),
        )
        .await
        .unwrap();

    let mirror_res = authed_client
        .mirror_channel(workstation_ticket, true)
        .await
        .unwrap();
    assert_eq!(mirror_res.channel_id, workstation.channel_id().to_hex());
    assert!(mirror_res.records_ingested >= 1);
    assert!(mirror_res.blobs_pinned >= 1);

    let remote_creations = authed_client.list_creations(None, 50).await.unwrap();
    assert!(
        remote_creations
            .iter()
            .any(|c| c.slug == created.payload.slug && c.title == "Remote Mirror Demo"),
        "expected mirrored creation in remote list_creations: {remote_creations:?}"
    );

    // Submit a P2P DisputeNotice from stranger -> verify workstation sees it via remote RPC.
    // First register seedbox's direct endpoint address on stranger so offline push reaches it.
    let _ = stranger.connect_and_discover_peer(&seedbox_ticket).await;
    let target_blob = localpeer_proto::BlobHash::of_bytes(b"disputed-clip");
    let (_dispute_id, _env, delivered) = stranger
        .submit_dispute_notice(
            seedbox.channel_id(),
            target_blob,
            "homebox-clip".into(),
            "Original Author".into(),
            "author@example.org".into(),
            "Please add attribution link.".into(),
            Some("https://example.org/proof".into()),
        )
        .await
        .unwrap();
    assert!(delivered, "expected DisputeNotice delivered to seedbox");

    let remote_disputes = authed_client.list_disputes().await.unwrap();
    assert_eq!(remote_disputes.len(), 1);
    assert_eq!(remote_disputes[0].target_slug, "homebox-clip");
    assert_eq!(remote_disputes[0].claimant, stranger.channel_id().to_hex());

    // 4. Instant mid-session revocation MUST block the already-open `authed_client` immediately.
    seedbox
        .revoke_device_subkey(workstation.channel_id())
        .unwrap();
    assert!(
        authed_client.status().await.is_err(),
        "revoked DeviceSubKeyGrant must immediately block active irpc connection"
    );

    // 5. Upload bandwidth cap (8_000 kbps) MUST persist across seedbox restart even when booted
    //    with `NodeConfig::max_upload_kbps == 0`.
    let seedbox_data_path = seedbox_dir.path().to_path_buf();
    stranger.shutdown().await.unwrap();
    workstation.shutdown().await.unwrap();
    seedbox.shutdown().await.unwrap();

    let rebooted = LocalPeerNode::start(seedbox_id, offline_config(&seedbox_data_path))
        .await
        .unwrap();
    assert_eq!(
        rebooted.max_upload_kbps(),
        8_000,
        "persisted max_upload_kbps must survive restart"
    );
    rebooted.shutdown().await.unwrap();
}
