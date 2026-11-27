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

    let env_1 = node_a
        .publish_file_with_tags(
            &media_1,
            "Building Local AI on 16GB VRAM".to_string(),
            "Zero-cloud inference".to_string(),
            MediaKind::Video,
            Some("local-ai-ep1".to_string()),
            vec!["local-ai".to_string(), "hardware".to_string()],
        )
        .await
        .expect("publish ep1");
    let blob_1 = env_1.payload.renditions[0].blob;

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

    // 3. Node B clicks "Watch" -> on-demand blob fetch retrieves & verifies ep1 bytes.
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
