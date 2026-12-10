//! 100% offline Wave 1 (`v0.6.6`) security, privacy, and reliability regression tests
//! for `localpeer-node`.
//!
//! Covers:
//! - W1-P0-2: `relay_only` Privacy Mode disables raw-UDP `DhtDirectory`.
//! - W1-P0-4: Atomic `safety_policy.json` backup recovery + fail-closed corruption guard.
//! - W1-P0-5: Revoked `DeviceSubKeyGrant` (`seq + 1`) beats older active grant even in raw slices.
//! - W1-P0-6: Small-order / identity Curve25519 public keys are rejected in `issue_membership_pass`.
//! - W1-P1-1: Multi-stream `LOCALPEER_SYNC_ALPN` allows `sync_channel_social` to pull + flush outbox on one QUIC conn.
//! - W1-P1-2: Replayed `SignedBoost` over `PushRecords` never double-fires `/obs-alerts`.
//! - W1-P1-4: Paginated `RecordsSince` sync delivers > 500 records seamlessly.
//! - W1-P1-5: Forged comment edit from wrong author does NOT pollute `sync_log`.
//! - W1-P1-6: Stale `SafetyLabelList` seq rollback is rejected.

use localpeer_node::sync::SyncRecord;
use localpeer_node::{
    LocalPeerNode, LocalSafetyPolicy, NodeConfig, RelaySetting, ReplicaStore,
    SAFETY_POLICY_FILENAME, SqliteReplicaStore, is_device_authorized, issue_membership_pass,
};
use localpeer_proto::{
    BlobHash, ChannelId, CommentEntry, DeviceSubKeyGrant, DeviceSubKeyRole, SafetyLabelList,
    SignedBoost, SignedEnvelope, SigningIdentity,
};
use tempfile::TempDir;

fn offline_config(dir: &TempDir) -> NodeConfig {
    NodeConfig {
        data_dir: dir.path().to_path_buf(),
        relay: RelaySetting::Disabled,
        enable_mdns: false,
        enable_mainline_dht: false,
        public_discovery: false,
        unknown_key_pow_bits: 0,
        ..NodeConfig::default()
    }
}

#[test]
fn w1_p0_5_revoked_device_grant_overrides_older_active_grant_in_raw_slice() {
    let root = SigningIdentity::from_seed([0xB1; 32]);
    let device = SigningIdentity::from_seed([0xB2; 32]).channel_id();
    let now = 1_765_000_000u64;

    let active_grant = SignedEnvelope::sign(
        &root,
        now,
        DeviceSubKeyGrant {
            root_channel: root.channel_id(),
            device_key: device,
            device_name: "Laptop".to_string(),
            role: DeviceSubKeyRole::ViewerSync,
            issued_at: now,
            expires_at: now + 86_400,
            revoked: false,
            seq: 1,
        },
    )
    .expect("sign active grant");

    let revoked_grant = SignedEnvelope::sign(
        &root,
        now + 10,
        DeviceSubKeyGrant {
            root_channel: root.channel_id(),
            device_key: device,
            device_name: "Laptop".to_string(),
            role: DeviceSubKeyRole::ViewerSync,
            issued_at: now + 10,
            expires_at: now + 10,
            revoked: true,
            seq: 2,
        },
    )
    .expect("sign revoked grant");

    assert!(is_device_authorized(
        std::slice::from_ref(&active_grant),
        &root.channel_id(),
        &device,
        now + 20
    ));
    // Even when an un-deduplicated slice contains BOTH `seq = 1` (active) and `seq = 2` (revoked),
    // the higher-`seq` revocation MUST win deterministically!
    assert!(!is_device_authorized(
        &[active_grant, revoked_grant],
        &root.channel_id(),
        &device,
        now + 20
    ));
}

#[test]
fn w1_p0_6_small_order_curve25519_key_is_rejected_by_membership_dh() {
    let creator = SigningIdentity::from_seed([0xB3; 32]);
    // Ed25519 identity point (0x01, 0x00 * 31) maps to Curve25519 order-1 / zero shared secret.
    let mut small_order_bytes = [0u8; 32];
    small_order_bytes[0] = 1;
    let small_order_member = ChannelId::from_bytes(small_order_bytes);

    let res = issue_membership_pass(
        &creator,
        small_order_member,
        "vip".to_string(),
        2_000_000_000,
        &[0x42; 32],
        [0x11; 24],
        1_765_000_000,
    );
    assert!(
        res.is_err(),
        "small-order / identity Ed25519 point MUST be rejected by X25519 DH"
    );
}

#[test]
fn w1_p0_4_and_p1_6_safety_policy_recovers_backup_fails_closed_and_blocks_labeler_rollback() {
    let dir = TempDir::new().expect("tempdir");

    // 1. Save an initial policy, then update it so `.bak` holds the prior valid JSON.
    let mut policy = LocalSafetyPolicy::default();
    policy
        .enable_family_mode("4829", vec![], true, true)
        .expect("enable family mode");
    policy.save_to_dir(dir.path()).expect("save v1");
    policy.watch_privately = true;
    policy.save_to_dir(dir.path()).expect("save v2 with .bak");

    // Corrupt primary JSON -> must recover cleanly from `.bak` with Family Mode still ON!
    let primary = dir.path().join(SAFETY_POLICY_FILENAME);
    std::fs::write(&primary, "{corrupted-json").expect("corrupt primary");
    let recovered = LocalSafetyPolicy::load_from_dir(dir.path());
    assert!(
        recovered.family_mode_enabled,
        "corrupted safety_policy.json must recover Family Mode from .bak"
    );

    // Corrupt BOTH primary and `.bak` -> must fail CLOSED (`family_mode_enabled = true`), never open!
    let bak = dir.path().join(format!("{SAFETY_POLICY_FILENAME}.bak"));
    std::fs::write(&bak, "{also-corrupted").expect("corrupt bak");
    let failed_closed = LocalSafetyPolicy::load_from_dir(dir.path());
    assert!(
        failed_closed.family_mode_enabled,
        "unrecoverable safety_policy.json must fail closed with Family Mode enabled"
    );

    // 2. Safety labeler monotonic `seq` check prevents rollback to older list.
    let steward = SigningIdentity::from_seed([0xB4; 32]);
    let v2 = SignedEnvelope::sign(
        &steward,
        1_765_000_100,
        SafetyLabelList {
            list_name: "family-pack".to_string(),
            description: "v2".to_string(),
            entries: vec![],
            seq: 2,
        },
    )
    .expect("sign v2");
    let v1 = SignedEnvelope::sign(
        &steward,
        1_765_000_050,
        SafetyLabelList {
            list_name: "family-pack".to_string(),
            description: "stale v1".to_string(),
            entries: vec![],
            seq: 1,
        },
    )
    .expect("sign v1");

    let mut clean = LocalSafetyPolicy::default();
    clean.import_signed_labeler(v2).expect("import v2");
    assert!(
        clean.import_signed_labeler(v1).is_err(),
        "stale labeler seq=1 must be rejected after seq=2"
    );
}

#[tokio::test]
async fn w1_p1_5_forged_comment_edit_does_not_pollute_sync_log() {
    let store = SqliteReplicaStore::open_in_memory().expect("open in-memory store");
    let creator = SigningIdentity::from_seed([0xB5; 32]).channel_id();
    let alice = SigningIdentity::from_seed([0xB6; 32]);
    let attacker = SigningIdentity::from_seed([0xB7; 32]);
    let cid = BlobHash::of_bytes(b"shared-comment-id");

    let legit = SignedEnvelope::sign(
        &alice,
        1_765_000_000,
        CommentEntry {
            creation_author: creator,
            creation_slug: "vid-1".to_string(),
            comment_id: cid,
            parent_id: None,
            body_md: "Original Alice comment".to_string(),
            timestamp_ref_ms: None,
            deleted: false,
            seq: 1,
            pow: None,
        },
    )
    .expect("sign legit");
    store.put_comment(legit, 0).await.expect("store legit");

    let forged = SignedEnvelope::sign(
        &attacker,
        1_765_000_010,
        CommentEntry {
            creation_author: creator,
            creation_slug: "vid-1".to_string(),
            comment_id: cid,
            parent_id: None,
            body_md: "Hijacked body".to_string(),
            timestamp_ref_ms: None,
            deleted: false,
            seq: 99,
            pow: None,
        },
    )
    .expect("sign forged");
    store.put_comment(forged, 0).await.expect("ignore forged");

    let (records, _) = store
        .list_sync_records_since(&creator, 0, 50)
        .expect("list sync_log");
    assert_eq!(
        records.len(),
        1,
        "forged comment edit by wrong author must NOT append to sync_log"
    );
    let comments = store.list_comments(&creator, "vid-1").await.expect("list comments");
    assert_eq!(comments.len(), 1);
    assert_eq!(comments[0].payload.body_md, "Original Alice comment");
}

#[tokio::test]
async fn w1_p1_2_replayed_signed_boost_does_not_double_fire_obs_alerts() {
    let dir_a = TempDir::new().expect("dir a");
    let dir_b = TempDir::new().expect("dir b");
    let creator_id = SigningIdentity::from_seed([0xC1; 32]);
    let viewer_id = SigningIdentity::from_seed([0xC2; 32]);

    let creator = LocalPeerNode::start(creator_id.clone(), offline_config(&dir_a))
        .await
        .expect("start creator");
    let viewer = LocalPeerNode::start(viewer_id.clone(), offline_config(&dir_b))
        .await
        .expect("start viewer");

    let mut obs_rx = creator.subscribe_boost_alerts();
    let boost = SignedBoost::issue(
        &creator_id,
        "live-ep".to_string(),
        viewer_id.channel_id(),
        "Awesome stream!".to_string(),
        "$10".to_string(),
        "lightning".to_string(),
        BlobHash::of_bytes(b"unique-receipt-1"),
        1_765_000_000,
    )
    .expect("sign boost");

    // Push the EXACT same SignedBoost TWICE over `LOCALPEER_SYNC_ALPN`.
    let addr = creator.endpoint_addr();
    viewer
        .push_records_to_peer(addr.clone(), vec![SyncRecord::SignedBoost(boost.clone())])
        .await
        .expect("first push");
    viewer
        .push_records_to_peer(addr, vec![SyncRecord::SignedBoost(boost.clone())])
        .await
        .expect("second replay push");

    // First alert arrives immediately.
    let first = tokio::time::timeout(std::time::Duration::from_secs(2), obs_rx.recv())
        .await
        .expect("first boost timeout")
        .expect("first boost recv");
    assert_eq!(first.receipt_hash, boost.receipt_hash);

    // Second alert MUST NOT fire!
    let second = tokio::time::timeout(std::time::Duration::from_millis(250), obs_rx.recv()).await;
    assert!(
        second.is_err(),
        "replayed SignedBoost MUST NOT double-fire OBS alert"
    );

    viewer.shutdown().await.expect("shutdown viewer");
    creator.shutdown().await.expect("shutdown creator");
}

#[tokio::test]
async fn w1_p1_1_and_p1_4_multi_stream_outbox_flush_and_paginated_sync_over_500_records() {
    let dir_a = TempDir::new().expect("dir a");
    let dir_b = TempDir::new().expect("dir b");
    let creator_id = SigningIdentity::from_seed([0xD1; 32]);
    let viewer_id = SigningIdentity::from_seed([0xD2; 32]);

    let creator = LocalPeerNode::start(creator_id.clone(), offline_config(&dir_a))
        .await
        .expect("start creator");
    let viewer = LocalPeerNode::start(viewer_id.clone(), offline_config(&dir_b))
        .await
        .expect("start viewer");

    // Seed 520 distinct comments on the creator's node (crossing the 500-record page boundary).
    let creator_ch = creator.channel_id();
    // Mark creator's own key as trusted in its local store so seeding 520 items bypasses the
    // 60/min unknown-author flood cap (subscriber `viewer` also subscribes before syncing).
    creator
        .store()
        .subscribe(creator_ch, false)
        .await
        .expect("trust own key");
    for i in 0..520u64 {
        let env = SignedEnvelope::sign(
            &creator_id,
            1_765_000_000 + i,
            CommentEntry {
                creation_author: creator_ch,
                creation_slug: "mega-thread".to_string(),
                comment_id: BlobHash::of_bytes(format!("c-{i}").as_bytes()),
                parent_id: None,
                body_md: format!("Comment #{i}"),
                timestamp_ref_ms: None,
                deleted: false,
                seq: 1,
                pow: None,
            },
        )
        .expect("sign comment");
        creator.store().put_comment(env, 0).await.expect("store comment");
    }

    // Also enqueue an outbound viewer comment in viewer's `pending_social_outbox` BEFORE syncing.
    let viewer_comment = SignedEnvelope::sign(
        &viewer_id,
        1_765_001_000,
        CommentEntry {
            creation_author: creator_ch,
            creation_slug: "mega-thread".to_string(),
            comment_id: BlobHash::of_bytes(b"viewer-outbox-msg"),
            parent_id: None,
            body_md: "Queued from outbox!".to_string(),
            timestamp_ref_ms: None,
            deleted: false,
            seq: 1,
            pow: None,
        },
    )
    .expect("sign viewer comment");
    viewer
        .store()
        .enqueue_pending_social_push(
            &creator_ch,
            &SyncRecord::Comment(viewer_comment),
            1_765_001_000,
        )
        .expect("enqueue outbox");

    // Subscribe & sync -> MUST paginate past 500 and retrieve ALL 520 comments!
    let summary = viewer
        .subscribe_and_sync(creator_ch, creator.endpoint_addr(), false)
        .await
        .expect("subscribe and paginated sync");
    assert_eq!(
        summary.records_ingested, 520,
        "paginated subscribe_and_sync must ingest all 520 records across 2 pages"
    );

    // Now run `sync_channel_social`, which executes paginated `RecordsSince` AND `PushRecords`
    // over the SAME QUIC connection (verifying W1-P1-1 multi-stream server loop)!
    let _ = viewer
        .sync_channel_social(creator_ch)
        .await
        .expect("sync_channel_social");

    // Creator MUST have received the queued outbox comment, and viewer's outbox MUST be empty.
    let creator_comments = creator
        .store()
        .list_comments(&creator_ch, "mega-thread")
        .await
        .expect("list creator comments");
    assert!(
        creator_comments
            .iter()
            .any(|c| c.payload.body_md == "Queued from outbox!"),
        "sync_channel_social must flush pending_social_outbox over the same QUIC connection"
    );
    let remaining_outbox = viewer
        .store()
        .list_pending_social_pushes(50)
        .expect("check outbox");
    assert!(
        remaining_outbox.is_empty(),
        "delivered outbox rows must be deleted after sync_channel_social"
    );

    viewer.shutdown().await.expect("shutdown viewer");
    creator.shutdown().await.expect("shutdown creator");
}

#[tokio::test]
async fn w1_p0_2_relay_only_disables_raw_udp_dht_directory() {
    let dir = TempDir::new().expect("dir");
    let id = SigningIdentity::from_seed([0xE1; 32]);
    // Use a custom loopback-syntax relay URL so no external internet connection is made while
    // exercising the `relay_only = true` + `enable_mainline_dht = true` startup path.
    let cfg = NodeConfig {
        data_dir: dir.path().to_path_buf(),
        relay: RelaySetting::Custom(vec!["http://127.0.0.1:3340".to_string()]),
        relay_only: true,
        enable_mdns: true,
        enable_mainline_dht: true,
        public_discovery: false,
        ..NodeConfig::default()
    };
    let node = LocalPeerNode::start(id, cfg).await.expect("start relay_only node");
    assert!(node.relay_only());
    assert!(
        node.bound_sockets().is_empty(),
        "relay_only must clear all direct IPv4/IPv6 UDP sockets"
    );
    assert!(
        !node.has_dht_directory(),
        "relay_only Privacy Mode MUST disable raw-UDP DhtDirectory"
    );
    node.shutdown().await.expect("shutdown relay_only node");
}

#[tokio::test]
async fn zero_server_illegal_content_hardening_badbits_multiframe_phash_ephemeral_thumb_and_disk_purge() {
    use localpeer_proto::{
        MediaKind, PerceptualHash, SafetyLabelEntry, SafetyLabelKind, SafetyLabelTarget,
        opaque_deny_hash_blob,
    };

    let dir_a = TempDir::new().expect("dir_a");
    let dir_b = TempDir::new().expect("dir_b");
    let id_a = SigningIdentity::from_seed([0x71; 32]);
    let id_b = SigningIdentity::from_seed([0x72; 32]);
    let steward = SigningIdentity::from_seed([0x73; 32]);

    let node_a = LocalPeerNode::start(id_a.clone(), offline_config(&dir_a))
        .await
        .expect("start node_a");
    let node_b = LocalPeerNode::start(id_b.clone(), offline_config(&dir_b))
        .await
        .expect("start node_b");

    // 1. Multi-frame visual pHash refusal (`VULN-2`): catches "5s clean GTA 6 intro prepended
    //    before prohibited frame" AND catches re-encoded frames within Hamming distance <= 14!
    let clean_intro_frame = PerceptualHash::from_bytes([0xAA; 16]);
    let prohibited_frame = PerceptualHash::from_bytes([0x0F; 16]);
    // Flip 6 bits across `prohibited_frame` to simulate an AV1/H.264 re-encode (Hamming = 6 <= 14).
    let mut reencoded_bytes = [0x0Fu8; 16];
    reencoded_bytes[0] ^= 0b0000_0111; // 3 bits
    reencoded_bytes[5] ^= 0b0000_0111; // 3 bits
    let reencoded_frame = PerceptualHash::from_bytes(reencoded_bytes);
    assert_eq!(prohibited_frame.hamming_distance(&reencoded_frame), 6);

    let mut policy = LocalSafetyPolicy::default();
    policy.refused_phashes.push(prohibited_frame.to_hex());
    let eval_spliced = policy.evaluate_creation_with_frames(
        &id_a.channel_id(),
        None,
        Some(&clean_intro_frame), // frame 0 ("GTA 6 intro") is clean!
        &[clean_intro_frame, reencoded_frame], // frame 2 matches refused pHash within Hamming <= 14!
        &[],
        true, // even if subscribed, local RefusedContent MUST win!
        false,
    );
    assert!(!eval_spliced.allowed);
    assert!(eval_spliced.refused);

    // 2. Publish two files on `node_a`: a thumbnail and a video file.
    let thumb_path = dir_a.path().join("preview.jpg");
    let video_path = dir_a.path().join("clip.mp4");
    std::fs::write(&thumb_path, b"\xFF\xD8\xFF\xE0ephemeral-unsubscribed-thumb-bytes").unwrap();
    std::fs::write(&video_path, b"0000ftypisom-test-video-payload-to-purge-from-disk").unwrap();
    let published = node_a
        .publish_media_with_thumbnail(
            &video_path,
            Some(&thumb_path),
            "Test Clip".to_string(),
            "Desc".to_string(),
            MediaKind::Video,
            Some("test-clip".to_string()),
            vec![],
            Some(4_000),
        )
        .await
        .expect("publish on node_a");
    let video_blob = published.payload.renditions[0].blob;
    let thumb_blob = published.payload.thumbnail_blob.expect("thumb blob");

    // Connect `node_b` -> `node_a` over loopback QUIC (100% offline).
    let addr_a_str = serde_json::to_string(&node_a.endpoint_addr()).unwrap();
    node_b
        .connect_and_discover_peer(&addr_a_str)
        .await
        .expect("discover node_a");

    // 3. Ephemeral thumbnail read (`pin_permanently = false`) on `node_b` MUST NOT create an
    //    `autopin-<hash>` tag and MUST be garbage-collected by `FsStore`'s 2s GC sweep (`VULN-1`).
    let fetched_thumb = node_b
        .read_blob_bytes_ephemeral(id_a.channel_id(), thumb_blob, 1024 * 1024, false)
        .await
        .expect("read ephemeral thumbnail");
    assert!(fetched_thumb.starts_with(b"\xFF\xD8\xFF"));
    let autopin_thumb_tag = format!("autopin-{}", thumb_blob.to_hex());
    assert!(
        node_b
            .blobs()
            .tags()
            .get(&autopin_thumb_tag)
            .await
            .expect("query tag")
            .is_none(),
        "unsubscribed ephemeral thumbnail read MUST NEVER set an autopin-* tag"
    );

    // 4. Download & pin `video_blob` onto `node_b`, verify it exists on disk and serves HTTP 200 on
    //    `node_b`'s loopback gateway, then refuse via BadBits `OpaqueBlob` + call `purge_refused_blob`!
    let _ = node_b
        .ensure_blob_available(id_a.channel_id(), video_blob)
        .await
        .expect("fetch video_blob to node_b");
    let iroh_video_hash = iroh_blobs::Hash::from_bytes(*video_blob.as_bytes());
    assert!(
        node_b.blobs().blobs().has(iroh_video_hash).await.unwrap(),
        "video_blob should initially be cached in node_b FsStore"
    );

    let http = reqwest::Client::new();
    let gw_url = node_b.http_blob_url(&video_blob);
    let ok_resp = http.get(&gw_url).send().await.expect("gateway before refuse");
    assert_eq!(ok_resp.status(), reqwest::StatusCode::OK);

    // Import an Ed25519-signed BadBits `OpaqueBlob` SafetyLabelList onto `node_b` (`VULN-4`).
    let opaque_pack = SignedEnvelope::sign(
        &steward,
        1_770_000_000,
        SafetyLabelList {
            list_name: "Opaque BadBits Feed".to_string(),
            description: "Zero cleartext hashes".to_string(),
            entries: vec![SafetyLabelEntry {
                target: SafetyLabelTarget::OpaqueBlob(opaque_deny_hash_blob(&video_blob)),
                kind: SafetyLabelKind::RefusedContent,
                reason: "Prohibited hash".to_string(),
            }],
            seq: 1,
        },
    )
    .expect("sign opaque pack");
    let mut policy_b = node_b.load_safety_policy();
    policy_b
        .import_signed_labeler(opaque_pack)
        .expect("import opaque labeler");
    node_b
        .save_safety_policy(&policy_b)
        .expect("save policy_b");
    assert!(
        node_b.is_blob_locally_refused(&video_blob),
        "OpaqueBlob BadBits entry must refuse matching raw BlobHash"
    );

    // Loopback HTTP 206 gateway MUST immediately return 451 Unavailable For Legal Reasons!
    let blocked_resp = http.get(&gw_url).send().await.expect("gateway after refuse");
    assert_eq!(
        blocked_resp.status(),
        reqwest::StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS
    );
    assert_eq!(
        blocked_resp
            .headers()
            .get(reqwest::header::CACHE_CONTROL)
            .and_then(|v| v.to_str().ok()),
        Some("no-store")
    );

    // Physical disk purge (`VULN-5`): `purge_refused_blob` deletes all tags, scrubs discovery/SQLite,
    // and awaits `FsStore` GC until `blobs.has(iroh_video_hash)` is `false`!
    let (purged_from_disk, _) = node_b
        .purge_refused_blob(video_blob)
        .await
        .expect("purge_refused_blob");
    assert!(
        purged_from_disk,
        "purge_refused_blob must confirm FsStore physically erased the refused blob"
    );
    assert!(
        !node_b.blobs().blobs().has(iroh_video_hash).await.unwrap(),
        "FsStore must hold zero complete bytes for video_blob after purge_refused_blob"
    );
    assert!(
        node_b
            .ensure_blob_available(id_a.channel_id(), video_blob)
            .await
            .is_err(),
        "ensure_blob_available must refuse re-downloading a refused blob"
    );
    assert!(
        node_b
            .read_blob_bytes(id_a.channel_id(), video_blob, 1024 * 1024)
            .await
            .is_err(),
        "read_blob_bytes must refuse a refused blob"
    );
    assert!(
        node_b
            .fetch_live_segment_mesh(id_a.channel_id(), "live-test", 1, video_blob, 1024 * 1024)
            .await
            .is_err(),
        "fetch_live_segment_mesh must refuse a refused blob"
    );

    // 5. Inbound QUIC `BlobsProtocol` (`RequestMode::InterceptLog`) guard: if `node_a` refuses
    //    `video_blob` (even before GC runs), a remote peer trying to fetch `video_blob` from `node_a`
    //    over raw `iroh-blobs` QUIC MUST be rejected with `AbortReason::Permission`!
    let mut policy_a = node_a.load_safety_policy();
    policy_a.refused_blobs.push(video_blob.to_hex());
    node_a.save_safety_policy(&policy_a).unwrap();

    let dir_c = TempDir::new().expect("dir_c");
    let id_c = SigningIdentity::from_seed([0x74; 32]);
    let node_c = LocalPeerNode::start(id_c, offline_config(&dir_c))
        .await
        .expect("start node_c");
    node_c
        .connect_and_discover_peer(&addr_a_str)
        .await
        .expect("node_c discover node_a");
    assert!(
        node_c
            .ensure_blob_available(id_a.channel_id(), video_blob)
            .await
            .is_err(),
        "node_a's QUIC BlobsProtocol interceptor MUST reject inbound peer GetRequests for a refused blob"
    );

    node_c.shutdown().await.expect("shutdown node_c");
    node_b.shutdown().await.expect("shutdown node_b");
    node_a.shutdown().await.expect("shutdown node_a");
}
