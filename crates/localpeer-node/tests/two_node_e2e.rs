//! End-to-end two-node P2P integration test for Milestone 1B (100% offline).
//!
//! Verifies the complete Milestone 1B exit gate from `SPEC.md` §7:
//! 1. Node A (creator) publishes a synthetic 64 KiB video file + hot-swappable `SponsorSlotManifest`.
//! 2. Node B (subscriber) subscribes to Node A with `auto_pin = true`, syncs signed manifests
//!    over `iroh 1.5` QUIC (`LOCALPEER_SYNC_ALPN`), and auto-pins the video blob via `iroh-blobs`.
//! 3. Node B streams a mid-file byte range (`Range: bytes=1024-4095`) from its local `127.0.0.1`
//!    HTTP `206 Partial Content` gateway and asserts exact `206` status, `Content-Range`, and
//!    byte-for-byte payload equality.
//! 4. Node B resolves Node A's active `SponsorSlotManifest` dynamically against the video slug.
//! 5. Node B mines a real BLAKE3 micro-PoW stamp, signs a `CommentEntry` and Like (`+1`)
//!    `ReactionEntry`, and pushes them over QUIC back to Node A.
//! 6. Node A confirms both landed in SQLite (`likes=1, dislikes=0`), AND confirms that an
//!    under-worked PoW comment and a forged `SignedBoost` are strictly rejected BEFORE storage.

use std::time::{SystemTime, UNIX_EPOCH};

use localpeer_node::{LocalPeerNode, NodeConfig, RelaySetting, ReplicaStore, SyncRecord};
use localpeer_proto::{
    BlobHash, CommentEntry, MediaKind, SignedBoost, SignedEnvelope, SigningIdentity,
    SponsorSlotManifest, SponsorTarget,
};
use tempfile::TempDir;

fn offline_config(dir: &TempDir, pow_bits: u8) -> NodeConfig {
    NodeConfig {
        data_dir: dir.path().to_path_buf(),
        auto_pin_budget_bytes: 64 * 1024 * 1024,
        unknown_key_pow_bits: pow_bits,
        http_gateway_port: 0,
        auto_pin_enabled: true,
        // Strictly offline localhost QUIC: zero external relay or internet access required.
        relay: RelaySetting::Disabled,
        enable_mdns: false,
        enable_mainline_dht: false,
        ..NodeConfig::default()
    }
}

#[tokio::test]
async fn two_node_publish_autopin_http206_sponsor_and_pow_social_sync() {
    let dir_a = TempDir::new().expect("tempdir a");
    let dir_b = TempDir::new().expect("tempdir b");

    let creator_id = SigningIdentity::from_seed([0xA1; 32]);
    let viewer_id = SigningIdentity::from_seed([0xB2; 32]);
    let imposter_id = SigningIdentity::from_seed([0xC3; 32]);

    // Use 12-bit PoW in tests so mining takes ~2ms in debug builds while exercising real verification.
    let node_a = LocalPeerNode::start(creator_id.clone(), offline_config(&dir_a, 12))
        .await
        .expect("start node A");
    let node_b = LocalPeerNode::start(viewer_id.clone(), offline_config(&dir_b, 12))
        .await
        .expect("start node B");

    // 1. Node A creates and publishes a deterministic 64 KiB synthetic video file.
    let video_bytes: Vec<u8> = (0..65_536u32).map(|i| (i % 251) as u8).collect();
    let video_path = dir_a.path().join("demo_benchmark.mp4");
    tokio::fs::write(&video_path, &video_bytes)
        .await
        .expect("write video fixture");

    let published = node_a
        .publish_file(
            &video_path,
            "RTX Local LLM Benchmark".to_string(),
            "Zero cloud APIs required.".to_string(),
            MediaKind::Video,
            Some("rtx-local-llm-bench".to_string()),
        )
        .await
        .expect("node A publish");
    let video_blob = published.payload.renditions[0].blob;
    assert_eq!(video_blob, BlobHash::of_bytes(&video_bytes));

    // 2. Node A publishes a hot-swappable SponsorSlotManifest targeting its entire catalog.
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    node_a
        .publish_sponsor_slot(SponsorSlotManifest {
            campaign_id: "nov-2026-openhw".to_string(),
            target: SponsorTarget::AllCatalog,
            sponsor_name: "OpenHardware Lab".to_string(),
            clip_blob: None,
            insert_at_chapter_index: Some(0),
            insert_at_ms: Some(15_000),
            cta_title: "20% off RISC-V dev kits".to_string(),
            cta_url: "https://example.org/openhw".to_string(),
            promo_code: Some("LOCALPEER".to_string()),
            active_from: now.saturating_sub(60),
            expires_at: now + 3600,
            seq: 1,
        })
        .await
        .expect("node A publish sponsor");

    // 3. Node B subscribes to Node A with auto_pin=true and syncs over direct QUIC.
    let summary = node_b
        .subscribe_and_sync(node_a.channel_id(), node_a.endpoint_addr(), true)
        .await
        .expect("node B subscribe_and_sync");
    assert_eq!(summary.records_ingested, 2);
    assert_eq!(summary.blobs_pinned, 1);
    assert_eq!(summary.blobs_evicted, 0);

    // Verify Node B persisted the creation manifest and active sponsor slot.
    let b_creations = node_b
        .store()
        .list_creations(&node_a.channel_id())
        .await
        .expect("list creations on B");
    assert_eq!(b_creations.len(), 1);
    assert_eq!(b_creations[0].payload.slug, "rtx-local-llm-bench");

    let active_sponsors = node_b
        .store()
        .active_sponsor_slots(&node_a.channel_id(), "rtx-local-llm-bench", now)
        .await
        .expect("active sponsors on B");
    assert_eq!(active_sponsors.len(), 1);
    assert_eq!(active_sponsors[0].payload.sponsor_name, "OpenHardware Lab");

    // 4. Node B streams a mid-file byte range via its loopback HTTP 206 Partial Content gateway.
    let client = reqwest::Client::new();
    let blob_url = node_b.http_blob_url(&video_blob);
    let resp = client
        .get(&blob_url)
        .header("Range", "bytes=1024-4095")
        .send()
        .await
        .expect("http 206 request");
    assert_eq!(resp.status(), reqwest::StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        resp.headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok()),
        Some("bytes 1024-4095/65536")
    );
    let slice_bytes = resp.bytes().await.expect("read range body");
    assert_eq!(slice_bytes.len(), 3072);
    assert_eq!(&slice_bytes[..], &video_bytes[1024..=4095]);

    // 5. Node B posts a PoW-verified comment & Like (+1) reaction back to Node A over QUIC.
    node_b
        .post_comment(
            node_a.channel_id(),
            "rtx-local-llm-bench".to_string(),
            "Awesome local-first benchmark! https://example.org/open-weights".to_string(),
            12,
            Some(node_a.endpoint_addr()),
        )
        .await
        .expect("node B post_comment");

    node_b
        .post_reaction(
            node_a.channel_id(),
            "rtx-local-llm-bench".to_string(),
            1,
            12,
            Some(node_a.endpoint_addr()),
        )
        .await
        .expect("node B post_reaction");

    // 6. Verify Node A stored Node B's PoW-verified comment and reaction tally.
    let a_comments = node_a
        .store()
        .list_comments(&node_a.channel_id(), "rtx-local-llm-bench")
        .await
        .expect("list comments on A");
    assert_eq!(a_comments.len(), 1);
    assert_eq!(a_comments[0].author, viewer_id.channel_id());
    assert!(a_comments[0].payload.body_md.contains("open-weights"));

    let (likes, dislikes) = node_a
        .store()
        .reaction_tally(&node_a.channel_id(), "rtx-local-llm-bench")
        .expect("reaction tally on A");
    assert_eq!((likes, dislikes), (1, 0));

    // 7. Security checks: Node A MUST reject an under-worked PoW comment and a forged SignedBoost.
    let no_pow_comment = SignedEnvelope::sign(
        &imposter_id,
        now,
        CommentEntry {
            creation_author: node_a.channel_id(),
            creation_slug: "rtx-local-llm-bench".to_string(),
            comment_id: BlobHash::of_bytes(b"spam-no-pow"),
            parent_id: None,
            body_md: "Free crypto spam without PoW".to_string(),
            timestamp_ref_ms: None,
            deleted: false,
            seq: 1,
            pow: None,
        },
    )
    .expect("sign no-pow comment");

    let mut forged_boost = SignedBoost::issue(
        &imposter_id,
        "rtx-local-llm-bench".to_string(),
        imposter_id.channel_id(),
        "Fake $500 SuperChat!".to_string(),
        "500.00 USD".to_string(),
        "stripe".to_string(),
        BlobHash::of_bytes(b"forged-receipt"),
        now,
    )
    .expect("issue imposter boost");
    forged_boost.creation_author = node_a.channel_id();

    let (accepted, rejected) = node_b
        .push_records_to_peer(
            node_a.endpoint_addr(),
            vec![
                SyncRecord::Comment(no_pow_comment),
                SyncRecord::SignedBoost(forged_boost),
            ],
        )
        .await
        .expect("push invalid records");
    assert_eq!(accepted, 0);
    assert_eq!(rejected, 2);

    // Confirm SQLite on Node A stayed clean (still only the 1 valid comment).
    let a_comments_after = node_a
        .store()
        .list_comments(&node_a.channel_id(), "rtx-local-llm-bench")
        .await
        .expect("list comments after attack");
    assert_eq!(a_comments_after.len(), 1);

    // 8. Verified public subscriber receipt sync (with BLAKE3 Micro-PoW), anti-Sybil rejection,
    // and clean unsubscribe decrement across peers.
    let mut sub_entry = localpeer_proto::SubscribeEntry {
        creator: node_a.channel_id(),
        active: true,
        seq: 100,
        pow: None,
    };
    let sub_binding = sub_entry
        .pow_binding_bytes(&viewer_id.channel_id())
        .expect("sub pow binding");
    sub_entry.pow = Some(localpeer_proto::compute_pow(&sub_binding, 12).expect("mine sub pow"));
    let signed_sub = SignedEnvelope::sign(&viewer_id, now, sub_entry).expect("sign sub");

    let no_pow_sub = SignedEnvelope::sign(
        &imposter_id,
        now,
        localpeer_proto::SubscribeEntry {
            creator: node_a.channel_id(),
            active: true,
            seq: 1,
            pow: None,
        },
    )
    .expect("sign imposter no-pow sub");

    let (sub_acc, sub_rej) = node_b
        .push_records_to_peer(
            node_a.endpoint_addr(),
            vec![
                SyncRecord::Subscription(signed_sub),
                SyncRecord::Subscription(no_pow_sub),
            ],
        )
        .await
        .expect("push subscription receipts");
    assert_eq!(sub_acc, 1);
    assert_eq!(sub_rej, 1);
    assert_eq!(
        node_a
            .store()
            .count_subscribers(&node_a.channel_id())
            .expect("count subs on A"),
        1
    );
    let subs_list = node_a
        .store()
        .list_subscribers(&node_a.channel_id(), 10)
        .expect("list subs on A");
    assert_eq!(subs_list.len(), 1);
    assert_eq!(subs_list[0].0, viewer_id.channel_id());

    // Unsubscribe receipt cleanly decrements verified subscriber count back to 0.
    let mut unsub_entry = localpeer_proto::SubscribeEntry {
        creator: node_a.channel_id(),
        active: false,
        seq: 101,
        pow: None,
    };
    let unsub_binding = unsub_entry
        .pow_binding_bytes(&viewer_id.channel_id())
        .expect("unsub binding");
    unsub_entry.pow =
        Some(localpeer_proto::compute_pow(&unsub_binding, 12).expect("mine unsub pow"));
    let signed_unsub = SignedEnvelope::sign(&viewer_id, now + 1, unsub_entry).expect("sign unsub");
    let (u_acc, u_rej) = node_b
        .push_records_to_peer(
            node_a.endpoint_addr(),
            vec![SyncRecord::Subscription(signed_unsub)],
        )
        .await
        .expect("push unsub receipt");
    assert_eq!((u_acc, u_rej), (1, 0));
    assert_eq!(
        node_a
            .store()
            .count_subscribers(&node_a.channel_id())
            .expect("count subs after unsub"),
        0
    );

    node_b.shutdown().await.expect("shutdown B");
    node_a.shutdown().await.expect("shutdown A");
}
