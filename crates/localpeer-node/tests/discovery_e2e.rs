//! 100% offline two-node P2P discovery & on-demand blob streaming integration test.
//!
//! Proves:
//! 1. Node A publishes a signed `ChannelProfile` + `CreationManifest` with topic tags.
//! 2. Node B discovers Node A (metadata-only pull + joins `iroh-gossip` global mesh) WITHOUT
//!    downloading the video blob upfront.
//! 3. Node A publishes a second video while connected, and Node B receives it live over `iroh-gossip`.
//! 4. Node B calls `ensure_blob_available` on demand and streams verified bytes over HTTP `206`.

use std::time::Duration;

use localpeer_node::{LocalPeerNode, NodeConfig, RelaySetting};
use localpeer_proto::{MediaKind, SigningIdentity};
use tempfile::TempDir;

#[tokio::test]
async fn p2p_gossip_discovery_metadata_pull_and_ondemand_blob_fetch() {
    let dir_a = TempDir::new().expect("tempdir a");
    let dir_b = TempDir::new().expect("tempdir b");

    let creator_id = SigningIdentity::from_seed([0x41; 32]);
    let viewer_id = SigningIdentity::from_seed([0x42; 32]);

    let node_a = LocalPeerNode::start(
        creator_id,
        NodeConfig {
            data_dir: dir_a.path().to_path_buf(),
            relay: RelaySetting::Disabled,
            enable_mdns: false,
            enable_mainline_dht: false,
            public_discovery: true,
            ..NodeConfig::default()
        },
    )
    .await
    .expect("start node a");

    let node_b = LocalPeerNode::start(
        viewer_id,
        NodeConfig {
            data_dir: dir_b.path().to_path_buf(),
            relay: RelaySetting::Disabled,
            enable_mdns: false,
            enable_mainline_dht: false,
            public_discovery: true,
            ..NodeConfig::default()
        },
    )
    .await
    .expect("start node b");

    // 1. Node A signs its ChannelProfile and publishes Creation #1.
    node_a
        .publish_channel_profile(
            "Alice Labs".to_string(),
            "alicelabs".to_string(),
            "Local AI & Rust builds".to_string(),
        )
        .await
        .expect("publish profile");

    let media_1 = dir_a.path().join("ep1.mp4");
    let bytes_1 = b"LOCALPEER-DISCOVERY-EPISODE-1-PAYLOAD-BYTES-0123456789";
    std::fs::write(&media_1, bytes_1).expect("write ep1");
    let thumb_1 = dir_a.path().join("thumb1.jpg");
    std::fs::write(&thumb_1, b"\xFF\xD8\xFF\xE0FAKE-JPEG-THUMBNAIL-DATA").expect("write thumb");

    let env_1 = node_a
        .publish_media_with_thumbnail(
            &media_1,
            Some(&thumb_1),
            "Building Local AI on 16GB VRAM".to_string(),
            "Zero-cloud inference".to_string(),
            MediaKind::Video,
            Some("local-ai-ep1".to_string()),
            vec!["local-ai".to_string(), "hardware".to_string()],
            Some(502_000),
        )
        .await
        .expect("publish ep1 with thumbnail");
    let blob_1 = env_1.payload.renditions[0].blob;
    let thumb_blob_1 = env_1
        .payload
        .thumbnail_blob
        .expect("thumbnail blob must be attached");

    // 2. Node B discovers Node A (metadata-only pull + joins global gossip mesh).
    let ticket_a = serde_json::to_string(&node_a.endpoint_addr()).expect("serialize ticket");
    let summary = node_b
        .connect_and_discover_peer(&ticket_a)
        .await
        .expect("discover node a");

    assert_eq!(summary.channel_id, node_a.channel_id());
    assert!(summary.handle.as_deref().unwrap_or("").starts_with("@alicelabs#"));
    assert_eq!(summary.creations_discovered, 1);

    // Verify metadata was discovered WITHOUT eagerly downloading ep1's blob yet.
    let iroh_hash_1 = iroh_blobs::Hash::from_bytes(*blob_1.as_bytes());
    assert!(
        !node_b
            .blobs()
            .blobs()
            .has(iroh_hash_1)
            .await
            .expect("check blob")
    );

    // 3. Node B clicks "Watch" -> on-demand blob fetch retrieves & verifies ep1 bytes + thumbnail.
    let fetched_thumb = node_b
        .read_blob_bytes(node_a.channel_id(), thumb_blob_1, 1024 * 1024)
        .await
        .expect("on-demand thumbnail fetch");
    assert!(fetched_thumb.starts_with(b"\xFF\xD8\xFF\xE0"));

    let fetched = node_b
        .ensure_blob_available(node_a.channel_id(), blob_1)
        .await
        .expect("on-demand fetch");
    assert!(fetched);
    assert!(
        node_b
            .blobs()
            .blobs()
            .has(iroh_hash_1)
            .await
            .expect("check blob after fetch")
    );

    // 4. Node A publishes Creation #2 live while Node B is in the global gossip mesh.
    // Give the gossip mesh a brief moment to settle NeighborUp before broadcasting.
    tokio::time::sleep(Duration::from_millis(250)).await;
    let media_2 = dir_a.path().join("ep2.mp4");
    std::fs::write(&media_2, b"LOCALPEER-EP2-GOSSIP-LIVE").expect("write ep2");
    node_a
        .publish_file_with_tags(
            &media_2,
            "Live Gossip Broadcast Episode 2".to_string(),
            "Real-time mesh announcement".to_string(),
            MediaKind::Video,
            Some("gossip-ep2".to_string()),
            vec!["opensource".to_string()],
        )
        .await
        .expect("publish ep2");

    // Wait up to 3s for Node B to receive Creation #2 via live `iroh-gossip`.
    let mut got_ep2 = false;
    for _ in 0..30 {
        if node_b
            .discovered_creations()
            .iter()
            .any(|c| c.payload.slug == "gossip-ep2")
        {
            got_ep2 = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(
        got_ep2,
        "Node B should receive newly published creation live over iroh-gossip"
    );

    node_b.shutdown().await.expect("shutdown b");
    node_a.shutdown().await.expect("shutdown a");
}

#[test]
fn dht_directory_slots_encode_under_1000_bytes_and_map_human_queries() {
    use localpeer_node::{
        MAX_PKARR_BEP44_BYTES, MAX_SLOT_CHANNELS, encode_directory_packet,
        extract_search_keywords, parse_directory_packet, query_to_dht_slots,
    };

    // Packing 15 ChannelIds must cap cleanly at MAX_SLOT_CHANNELS (12) and stay <= 1,000 bytes.
    let channels: Vec<_> = (1u8..=15)
        .map(|i| SigningIdentity::from_seed([i; 32]).channel_id())
        .collect();
    let packet = encode_directory_packet("word:5090", &channels, None).expect("encode slot");
    assert!(packet.encoded_packet().len() <= MAX_PKARR_BEP44_BYTES);

    let decoded = parse_directory_packet(&packet);
    assert_eq!(decoded.len(), MAX_SLOT_CHANNELS);
    assert_eq!(decoded[0], channels[0]);
    assert_eq!(decoded[11], channels[11]);

    // Human-friendly search queries map to handle, sharded topic, and keyword slots without hex IDs.
    assert_eq!(query_to_dht_slots("@alice#vpd4", None), vec!["handle:alice"]);
    let mapped = query_to_dht_slots("WiCi One RTX 5090", Some("local-ai"));
    assert_eq!(&mapped[..4], &["word:wici", "word:one", "word:rtx", "word:5090"]);
    assert!(
        mapped.iter().any(|s| s.starts_with("topic:local-ai:d")),
        "expected rotating daily sharded topic slot in {mapped:?}"
    );
    assert!(mapped.contains(&"topic:local-ai".to_string()));
    assert_eq!(query_to_dht_slots("", None), vec!["global"]);

    let kws = extract_search_keywords("How to build Local AI on RTX 5090 with 4TB VRAM");
    assert!(kws.contains(&"rtx".to_string()));
    assert!(kws.contains(&"5090".to_string()));
    assert!(!kws.contains(&"how".to_string()));
}

#[tokio::test]
async fn cross_peer_social_sync_thread_moderation_analytics_and_edit_delete() {
    let dir_a = TempDir::new().expect("tempdir a");
    let dir_b = TempDir::new().expect("tempdir b");

    let creator = SigningIdentity::from_seed([0x51; 32]);
    let viewer = SigningIdentity::from_seed([0x52; 32]);

    let node_a = LocalPeerNode::start(
        creator,
        NodeConfig {
            data_dir: dir_a.path().to_path_buf(),
            unknown_key_pow_bits: 10,
            relay: RelaySetting::Disabled,
            enable_mdns: false,
            enable_mainline_dht: false,
            ..NodeConfig::default()
        },
    )
    .await
    .expect("start creator");

    let node_b = LocalPeerNode::start(
        viewer,
        NodeConfig {
            data_dir: dir_b.path().to_path_buf(),
            unknown_key_pow_bits: 10,
            relay: RelaySetting::Disabled,
            enable_mdns: false,
            enable_mainline_dht: false,
            ..NodeConfig::default()
        },
    )
    .await
    .expect("start viewer");

    let media = dir_a.path().join("demo.mp4");
    std::fs::write(&media, b"LOCALPEER-DEMO-VIDEO-BYTES-FOR-SOCIAL-SYNC").expect("write media");
    let published = node_a
        .publish_file_with_tags(
            &media,
            "Original Title".to_string(),
            "Original Desc".to_string(),
            MediaKind::Video,
            Some("demo-video".to_string()),
            vec!["opensource".to_string()],
        )
        .await
        .expect("publish");

    // Viewer discovers creator over P2P, then posts a PoW-backed comment and Like over QUIC.
    let ticket_a = serde_json::to_string(&node_a.endpoint_addr()).expect("ticket a");
    node_b
        .connect_and_discover_peer(&ticket_a)
        .await
        .expect("discover a");

    let (comment_env, synced_c) = node_b
        .post_comment_and_sync(
            node_a.channel_id(),
            published.payload.slug.clone(),
            "Awesome zero-server video!".to_string(),
        )
        .await
        .expect("post comment");
    assert!(synced_c, "comment must sync live to creator over QUIC");

    let (_, synced_r) = node_b
        .post_reaction_and_sync(node_a.channel_id(), published.payload.slug.clone(), 1)
        .await
        .expect("post like");
    assert!(synced_r, "like reaction must sync live to creator over QUIC");

    // Creator's Community Inbox and Swarm Analytics immediately reflect Viewer's comment & Like.
    let inbox = node_a
        .store()
        .list_all_comments_for_channel(&node_a.channel_id(), 50)
        .expect("inbox");
    assert_eq!(inbox.len(), 1);
    assert_eq!(inbox[0].payload.body_md, "Awesome zero-server video!");

    let analytics = node_a
        .store()
        .channel_analytics_summary(&node_a.channel_id())
        .expect("analytics");
    assert_eq!(analytics.total_creations, 1);
    assert_eq!(analytics.total_likes, 1);
    assert_eq!(analytics.total_comments, 1);

    // Creator pins & hearts Viewer's comment (thread-scoped, zero channel ban),
    // and replies to Viewer's comment with `parent_id` linking the thread cleanly.
    let (reply_env, synced_reply) = node_a
        .post_comment_and_sync_with_parent(
            node_a.channel_id(),
            published.payload.slug.clone(),
            "Thanks for watching!".to_string(),
            Some(comment_env.payload.comment_id),
        )
        .await
        .expect("post threaded reply");
    assert!(synced_reply);
    assert_eq!(reply_env.payload.parent_id, Some(comment_env.payload.comment_id));

    // Verify local Viewer Library (Watch History, Watch Later toggle, Liked Videos) works cleanly.
    node_b
        .store()
        .record_watch_history(&node_a.channel_id(), &published.payload.slug, 42, 1_795_000_000)
        .expect("record history");
    let history = node_b.store().list_watch_history(10).expect("list history");
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].2, 42);

    assert!(
        node_b
            .store()
            .toggle_watch_later(&node_a.channel_id(), &published.payload.slug, 1_795_000_001)
            .expect("add watch later")
    );
    assert_eq!(node_b.store().list_watch_later().expect("list wl").len(), 1);
    assert!(
        !node_b
            .store()
            .toggle_watch_later(&node_a.channel_id(), &published.payload.slug, 1_795_000_002)
            .expect("remove watch later")
    );
    assert!(node_b.store().list_watch_later().expect("list wl empty").is_empty());

    let liked = node_b
        .store()
        .list_liked_creations(&node_b.channel_id())
        .expect("list liked");
    assert_eq!(liked.len(), 1);

    node_a
        .moderate_comment(
            published.payload.slug.clone(),
            comment_env.payload.comment_id,
            "pin",
        )
        .await
        .expect("pin");
    node_a
        .moderate_comment(
            published.payload.slug.clone(),
            comment_env.payload.comment_id,
            "heart",
        )
        .await
        .expect("heart");

    // Viewer pulls creator's social state and verifies the signed ThreadModerationList landed.
    node_b
        .sync_channel_social(node_a.channel_id())
        .await
        .expect("sync social");
    let mod_list = node_b
        .store()
        .get_thread_moderation(&node_a.channel_id(), &published.payload.slug)
        .expect("get mod")
        .expect("mod list present");
    assert_eq!(
        mod_list.payload.pinned_comment,
        Some(comment_env.payload.comment_id)
    );
    assert!(
        mod_list
            .payload
            .hearted_comments
            .contains(&comment_env.payload.comment_id)
    );

    // Creator edits title & tags, then deletes creation cleanly.
    let updated = node_a
        .update_creation_metadata(
            &published.payload.slug,
            "Updated Title".to_string(),
            "Updated Desc".to_string(),
            vec!["local-ai".to_string()],
            None,
        )
        .await
        .expect("update creation");
    assert_eq!(updated.payload.title, "Updated Title");
    assert!(node_a.delete_creation(&published.payload.slug).expect("delete"));
    assert!(
        node_a
            .store()
            .get_creation(&node_a.channel_id(), &published.payload.slug)
            .expect("get deleted")
            .is_none()
    );

    node_b.shutdown().await.expect("shutdown b");
    node_a.shutdown().await.expect("shutdown a");
}

#[tokio::test]
async fn progressive_p2p_byte_range_streaming_seeks_midfile_without_full_download() {
    let dir_a = TempDir::new().expect("tempdir a");
    let dir_b = TempDir::new().expect("tempdir b");

    let node_a = LocalPeerNode::start(
        SigningIdentity::from_seed([0x61; 32]),
        NodeConfig {
            data_dir: dir_a.path().to_path_buf(),
            relay: RelaySetting::Disabled,
            enable_mdns: false,
            enable_mainline_dht: false,
            ..NodeConfig::default()
        },
    )
    .await
    .expect("start node a");

    let node_b = LocalPeerNode::start(
        SigningIdentity::from_seed([0x62; 32]),
        NodeConfig {
            data_dir: dir_b.path().to_path_buf(),
            relay: RelaySetting::Disabled,
            enable_mdns: false,
            enable_mainline_dht: false,
            ..NodeConfig::default()
        },
    )
    .await
    .expect("start node b");

    // Create a deterministic 512 KiB media payload so every byte offset is uniquely verifiable.
    let total_len: usize = 512 * 1024;
    let payload: Vec<u8> = (0..total_len).map(|i| ((i * 7 + 13) % 251) as u8).collect();
    let media_path = dir_a.path().join("4k-sample.mp4");
    std::fs::write(&media_path, &payload).expect("write 512KiB media");

    let env = node_a
        .publish_file(
            &media_path,
            "4K Progressive Seek Test".to_string(),
            "Tests Bao byte-range seeking".to_string(),
            MediaKind::Video,
            Some("progressive-seek".to_string()),
        )
        .await
        .expect("publish 512KiB media");
    let blob = env.payload.renditions[0].blob;
    let iroh_hash = iroh_blobs::Hash::from_bytes(*blob.as_bytes());

    let ticket_a = serde_json::to_string(&node_a.endpoint_addr()).expect("ticket a");
    node_b
        .connect_and_discover_peer(&ticket_a)
        .await
        .expect("discover a");

    // Prepare progressive stream: prefetches ONLY the first 256 KiB faststart header.
    let fetched = node_b
        .prepare_progressive_stream(node_a.channel_id(), blob, total_len as u64)
        .await
        .expect("prepare progressive stream");
    assert!(fetched);

    // Blob MUST still be Partial (not fully downloaded) after faststart header prefetch.
    let status_after_header = node_b
        .blobs()
        .blobs()
        .status(iroh_hash)
        .await
        .expect("status after header");
    assert!(
        matches!(status_after_header, iroh_blobs::api::blobs::BlobStatus::Partial { .. }),
        "expected Partial blob after 256 KiB header prefetch, got {status_after_header:?}"
    );

    // Seek directly to 75% into the file (bytes 393216..=458751) via Node B's HTTP 206 gateway.
    let start = 393_216usize;
    let end = 458_751usize;
    let client = reqwest::Client::new();
    let resp = client
        .get(node_b.http_blob_url(&blob))
        .header("Range", format!("bytes={start}-{end}"))
        .send()
        .await
        .expect("http 206 seek");

    assert_eq!(resp.status(), reqwest::StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        resp.headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok()),
        Some(format!("bytes {start}-{end}/{total_len}").as_str())
    );
    let body = resp.bytes().await.expect("read seek bytes");
    assert_eq!(body.len(), end - start + 1);
    assert_eq!(body.as_ref(), &payload[start..=end]);

    // Still Partial because bytes 262144..393216 and 458752..524288 were never needed!
    let status_after_seek = node_b
        .blobs()
        .blobs()
        .status(iroh_hash)
        .await
        .expect("status after seek");
    assert!(
        matches!(status_after_seek, iroh_blobs::api::blobs::BlobStatus::Partial { .. }),
        "expected blob to remain Partial after single mid-file seek, got {status_after_seek:?}"
    );

    node_b.shutdown().await.expect("shutdown b");
    node_a.shutdown().await.expect("shutdown a");
}
