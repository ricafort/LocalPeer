//! 100% offline `v0.5.0` scale integration tests:
//! 1. 3-Node Multi-Peer Bao Chunk Swarming: Creator publishes -> Co-Seeder pins ->
//!    Creator shuts down completely -> New Viewer streams & seeks mid-file from Co-Seeder.
//! 2. Passive Blossom HTTP Mirror Fallback + Zero-Trust BLAKE3 Tamper Rejection:
//!    Creator goes offline -> Tampered mirror is strictly rejected -> Valid loopback
//!    Blossom mirror serves exact BLAKE3-verified bytes and hydrates viewer's local vault.

use std::sync::Arc;

use axum::Router;
use axum::extract::Path;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::get;
use localpeer_node::{
    LocalPeerNode, NodeConfig, RelaySetting, encode_directory_packet, query_to_dht_slots,
    sharded_topic_slot,
};
use localpeer_proto::{MediaKind, SigningIdentity};
use tempfile::TempDir;
use tokio::net::TcpListener;

fn offline_config(dir: &TempDir) -> NodeConfig {
    NodeConfig {
        data_dir: dir.path().to_path_buf(),
        relay: RelaySetting::Disabled,
        enable_mdns: false,
        enable_mainline_dht: false,
        public_discovery: false,
        ..NodeConfig::default()
    }
}

#[tokio::test]
async fn three_node_multi_peer_swarm_streams_after_creator_goes_offline() {
    let dir_a = TempDir::new().expect("tempdir a");
    let dir_b = TempDir::new().expect("tempdir b");
    let dir_c = TempDir::new().expect("tempdir c");

    let creator_id = SigningIdentity::from_seed([0x61; 32]);
    let seeder_id = SigningIdentity::from_seed([0x62; 32]);
    let viewer_id = SigningIdentity::from_seed([0x63; 32]);

    let node_a = LocalPeerNode::start(creator_id, offline_config(&dir_a))
        .await
        .expect("start creator node a");
    let node_b = LocalPeerNode::start(seeder_id, offline_config(&dir_b))
        .await
        .expect("start co-seeder node b");
    let node_c = LocalPeerNode::start(viewer_id, offline_config(&dir_c))
        .await
        .expect("start viewer node c");

    // 1. Creator publishes a deterministic 512 KiB video payload.
    let total_size = 512 * 1024usize;
    let payload: Vec<u8> = (0..total_size)
        .map(|i| ((i.wrapping_mul(31) ^ (i >> 8)) & 0xFF) as u8)
        .collect();
    let media_path = dir_a.path().join("viral-4k.mp4");
    std::fs::write(&media_path, &payload).expect("write viral video");

    let env = node_a
        .publish_media_with_thumbnail(
            &media_path,
            None,
            "Viral Swarm Test".to_string(),
            "Co-seeded across peers".to_string(),
            MediaKind::Video,
            Some("viral-swarm".to_string()),
            vec!["swarm".to_string()],
            Some(120_000),
        )
        .await
        .expect("publish viral video");
    let blob = env.payload.renditions[0].blob;
    let creator_ch = node_a.channel_id();
    let seeder_ch = node_b.channel_id();

    // 2. Co-seeder Node B connects to Creator Node A and pins the full video blob.
    let ticket_a = serde_json::to_string(&node_a.endpoint_addr()).expect("ticket a");
    node_b
        .connect_and_discover_peer(&ticket_a)
        .await
        .expect("seeder discovers creator");
    let fetched_by_b = node_b
        .ensure_blob_available(creator_ch, blob)
        .await
        .expect("seeder fetches blob from creator");
    assert!(fetched_by_b, "seeder should fetch full blob from creator");

    // 3. Creator shuts down completely! Only co-seeder Node B still has the blob.
    node_a.shutdown().await.expect("shutdown creator node a");

    // 4. Viewer Node C learns about co-seeder Node B, registers B as a co-seeder for `blob`,
    //    and streams both the faststart header AND a mid-file HTTP 206 seek seamlessly!
    let ticket_b = serde_json::to_string(&node_b.endpoint_addr()).expect("ticket b");
    node_c
        .connect_and_discover_peer(&ticket_b)
        .await
        .expect("viewer discovers co-seeder");

    node_c
        .register_remote_stream_with_sources(
            creator_ch,
            blob,
            total_size as u64,
            vec![seeder_ch],
            vec![],
        )
        .await;

    let prepared = node_c
        .prepare_progressive_stream(creator_ch, blob, total_size as u64)
        .await
        .expect("viewer must fail over cleanly to co-seeder when creator is offline");
    assert!(prepared);

    let client = reqwest::Client::new();
    let url = node_c.http_blob_url(&blob);

    // Mid-file seek past the initial 256 KiB prefetch window
    let seek_start = 300_000usize;
    let seek_end = 365_535usize;
    let resp = client
        .get(&url)
        .header("Range", format!("bytes={seek_start}-{seek_end}"))
        .send()
        .await
        .expect("mid-file range request");
    assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
    let body = resp.bytes().await.expect("read seek bytes");
    assert_eq!(body.as_ref(), &payload[seek_start..=seek_end]);

    node_c.shutdown().await.expect("shutdown viewer");
    node_b.shutdown().await.expect("shutdown seeder");
}

async fn spawn_mock_blossom(expected_hex: String, body: Vec<u8>) -> String {
    let expected = Arc::new(expected_hex);
    let data = Arc::new(body);
    let app = Router::new().route(
        "/{hash}",
        get(move |Path(hash): Path<String>| {
            let expected = expected.clone();
            let data = data.clone();
            async move {
                if hash == *expected {
                    (StatusCode::OK, (*data).clone()).into_response()
                } else {
                    (StatusCode::NOT_FOUND, "blob not found").into_response()
                }
            }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock blossom");
    let addr = listener.local_addr().expect("mock blossom addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    format!("http://{addr}")
}

#[tokio::test]
async fn passive_blossom_mirror_fallback_verifies_blake3_and_rejects_tampering() {
    let dir_a = TempDir::new().expect("tempdir a");
    let dir_b = TempDir::new().expect("tempdir b");

    let creator_id = SigningIdentity::from_seed([0x71; 32]);
    let viewer_id = SigningIdentity::from_seed([0x72; 32]);

    let node_a = LocalPeerNode::start(creator_id, offline_config(&dir_a))
        .await
        .expect("start creator");
    let node_b = LocalPeerNode::start(viewer_id, offline_config(&dir_b))
        .await
        .expect("start viewer");

    let total_size = 128 * 1024usize;
    let payload: Vec<u8> = (0..total_size)
        .map(|i| ((i.wrapping_mul(17) + 7) & 0xFF) as u8)
        .collect();
    let media_path = dir_a.path().join("archived-vod.mp4");
    std::fs::write(&media_path, &payload).expect("write vod");

    let env = node_a
        .publish_media_with_thumbnail(
            &media_path,
            None,
            "Blossom Fallback VOD".to_string(),
            "Backed by passive HTTP mirror".to_string(),
            MediaKind::Video,
            Some("blossom-vod".to_string()),
            vec!["archive".to_string()],
            Some(60_000),
        )
        .await
        .expect("publish vod");
    let blob = env.payload.renditions[0].blob;
    let blob_hex = blob.to_hex();
    let creator_ch = node_a.channel_id();

    // Shut down creator so zero P2P seeders are reachable.
    node_a.shutdown().await.expect("shutdown creator");

    // 1. Tampered mirror (1 single byte flipped) MUST be rejected by BLAKE3 verification!
    let mut tampered = payload.clone();
    tampered[42_000] ^= 0xFF;
    let bad_mirror = spawn_mock_blossom(blob_hex.clone(), tampered).await;

    node_b
        .register_remote_stream_with_sources(
            creator_ch,
            blob,
            total_size as u64,
            vec![],
            vec![bad_mirror],
        )
        .await;

    let tamper_res = node_b
        .prepare_progressive_stream(creator_ch, blob, total_size as u64)
        .await;
    assert!(
        tamper_res.is_err(),
        "tampered Blossom mirror bytes must be rejected"
    );
    let err_msg = tamper_res.unwrap_err().to_string();
    assert!(
        err_msg.contains("BLAKE3 tamper"),
        "expected BLAKE3 tamper error, got: {err_msg}"
    );

    // 2. Valid mirror serves exact bytes -> verified, imported into viewer's FsStore, and playable!
    let good_mirror = spawn_mock_blossom(blob_hex, payload.clone()).await;
    node_b
        .register_remote_stream_with_sources(
            creator_ch,
            blob,
            total_size as u64,
            vec![],
            vec![good_mirror],
        )
        .await;

    let ok = node_b
        .prepare_progressive_stream(creator_ch, blob, total_size as u64)
        .await
        .expect("valid Blossom mirror should succeed when all P2P peers are offline");
    assert!(ok);

    let client = reqwest::Client::new();
    let resp = client
        .get(node_b.http_blob_url(&blob))
        .header("Range", "bytes=65536-98303")
        .send()
        .await
        .expect("range request after mirror hydration");
    assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
    let slice = resp.bytes().await.expect("read mirror-hydrated slice");
    assert_eq!(slice.as_ref(), &payload[65536..=98303]);

    node_b.shutdown().await.expect("shutdown viewer");
}

#[tokio::test]
async fn sharded_topic_gossip_delivers_tagged_creation_and_dht_shards_rotate() {
    let dir_a = TempDir::new().expect("tempdir a");
    let dir_b = TempDir::new().expect("tempdir b");

    let mut cfg_a = offline_config(&dir_a);
    cfg_a.public_discovery = true;
    let mut cfg_b = offline_config(&dir_b);
    cfg_b.public_discovery = true;

    let node_a = LocalPeerNode::start(SigningIdentity::from_seed([0x81; 32]), cfg_a)
        .await
        .expect("start creator a");
    let node_b = LocalPeerNode::start(SigningIdentity::from_seed([0x82; 32]), cfg_b)
        .await
        .expect("start viewer b");

    // Both nodes join the `#local-ai` sharded gossip room cleanly.
    let norm_a = node_a
        .join_topic_mesh("#Local-AI", vec![])
        .await
        .expect("node a joins #local-ai");
    assert_eq!(norm_a, "local-ai");

    let ticket_a = serde_json::to_string(&node_a.endpoint_addr()).expect("ticket a");
    node_b
        .connect_and_discover_peer(&ticket_a)
        .await
        .expect("node b connects to a");
    let norm_b = node_b
        .join_topic_mesh("local-ai", vec![node_a.endpoint_addr().id])
        .await
        .expect("node b joins #local-ai");
    assert_eq!(norm_b, "local-ai");
    assert_eq!(node_a.subscribed_topics().await, vec!["local-ai".to_string()]);
    assert_eq!(node_b.subscribed_topics().await, vec!["local-ai".to_string()]);

    // Verify rotating 7-day BEP-44 topic shards stay strictly under 1,000 bytes and appear in lookup queries.
    let day0 = sharded_topic_slot("local-ai", 0);
    let day1 = sharded_topic_slot("local-ai", 86_400);
    assert_eq!(day0, "topic:local-ai:d0");
    assert_eq!(day1, "topic:local-ai:d1");
    let pkt = encode_directory_packet(&day0, &[node_a.channel_id(), node_b.channel_id()], None)
        .expect("encode sharded DHT packet");
    assert!(pkt.encoded_packet().len() <= 1000);
    let lookup_slots = query_to_dht_slots("#local-ai", None);
    assert!(
        lookup_slots.iter().any(|s| s.starts_with("topic:local-ai:d")),
        "expected sharded daily slot in query_to_dht_slots, got {lookup_slots:?}"
    );

    // Creator publishes a tagged video; sharded gossip delivers it live to Node B.
    let media_path = dir_a.path().join("rust-ai.mp4");
    std::fs::write(&media_path, b"LOCALPEER-SHARDED-TOPIC-VIDEO-BYTES").expect("write video");
    node_a
        .publish_media_with_thumbnail(
            &media_path,
            None,
            "Sharded Local AI Demo".to_string(),
            "Delivered over #local-ai shard".to_string(),
            MediaKind::Video,
            Some("sharded-ai-demo".to_string()),
            vec!["local-ai".to_string()],
            Some(45_000),
        )
        .await
        .expect("publish tagged video");

    // Wait briefly for gossip propagation.
    let mut found = false;
    for _ in 0..30 {
        if node_b
            .discovered_creations()
            .iter()
            .any(|c| c.payload.slug == "sharded-ai-demo")
        {
            found = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(found, "viewer in #local-ai shard should discover tagged video");

    node_b.shutdown().await.expect("shutdown b");
    node_a.shutdown().await.expect("shutdown a");
}

#[tokio::test]
async fn gateway_enforces_loopback_only_cors_and_sniffs_mp4_content_type() {
    let dir = TempDir::new().expect("tempdir");
    let node = LocalPeerNode::start(SigningIdentity::from_seed([0x91; 32]), offline_config(&dir))
        .await
        .expect("start node");

    // Minimal ISO-BMFF MP4 header (`00 00 00 18 ftyp isom ...`) so MIME sniffer detects `video/mp4`.
    let mut fake_mp4 = vec![0u8; 256];
    fake_mp4[0..12].copy_from_slice(b"\x00\x00\x00\x18ftypisom");
    let mp4_path = dir.path().join("clip.mp4");
    std::fs::write(&mp4_path, &fake_mp4).expect("write mp4");

    let env = node
        .publish_media_with_thumbnail(
            &mp4_path,
            None,
            "CORS MP4 Playback Check".to_string(),
            String::new(),
            MediaKind::Video,
            Some("cors-mp4-check".to_string()),
            vec![],
            Some(3000),
        )
        .await
        .expect("publish mp4");
    let blob = env.payload.renditions[0].blob;
    let url = node.http_blob_url(&blob);

    let client = reqwest::Client::new();

    // 1. Loopback UI origin (`http://127.0.0.1:4785`) MUST receive CORS headers + `video/mp4`.
    let resp = client
        .get(&url)
        .header("Origin", "http://127.0.0.1:4785")
        .header("Range", "bytes=0-63")
        .send()
        .await
        .expect("loopback range request");
    assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        resp.headers()
            .get("access-control-allow-origin")
            .and_then(|v| v.to_str().ok()),
        Some("http://127.0.0.1:4785")
    );
    assert_eq!(
        resp.headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok()),
        Some("video/mp4")
    );

    // 2. Hostile external web origin MUST NOT receive `Access-Control-Allow-Origin`.
    let evil = client
        .get(&url)
        .header("Origin", "https://evil.example")
        .header("Range", "bytes=0-63")
        .send()
        .await
        .expect("evil origin request");
    assert!(
        evil.headers().get("access-control-allow-origin").is_none(),
        "external origins must never receive loopback CORS access"
    );

    node.shutdown().await.expect("shutdown node");
}

#[tokio::test]
async fn progressive_open_ended_range_serves_prefetched_prefix_and_streams_full_video() {
    let dir_a = TempDir::new().expect("tempdir a");
    let dir_b = TempDir::new().expect("tempdir b");

    let node_a = LocalPeerNode::start(SigningIdentity::from_seed([0x92; 32]), offline_config(&dir_a))
        .await
        .expect("start creator");
    let node_b = LocalPeerNode::start(SigningIdentity::from_seed([0x93; 32]), offline_config(&dir_b))
        .await
        .expect("start viewer");

    // 1.5 MiB synthetic faststart MP4 (> 256 KiB prefetch and > 512 KiB progressive window).
    let total_size = 1536 * 1024usize;
    let mut payload: Vec<u8> = (0..total_size)
        .map(|i| ((i.wrapping_mul(29) ^ (i >> 7)) & 0xFF) as u8)
        .collect();
    payload[0..12].copy_from_slice(b"\x00\x00\x00\x18ftypisom");
    let media_path = dir_a.path().join("progressive-multi-window.mp4");
    std::fs::write(&media_path, &payload).expect("write synthetic mp4");

    let env = node_a
        .publish_media_with_thumbnail(
            &media_path,
            None,
            "Multi-Window Progressive Test".to_string(),
            String::new(),
            MediaKind::Video,
            Some("multi-window-prog".to_string()),
            vec![],
            Some(90_000),
        )
        .await
        .expect("publish synthetic mp4");
    let blob = env.payload.renditions[0].blob;
    let creator_ch = node_a.channel_id();

    let ticket_a = serde_json::to_string(&node_a.endpoint_addr()).expect("ticket a");
    node_b
        .connect_and_discover_peer(&ticket_a)
        .await
        .expect("viewer discovers creator");

    // Prefetches initial 256 KiB faststart header (`0..=262143`).
    let prepared = node_b
        .prepare_progressive_stream(creator_ch, blob, total_size as u64)
        .await
        .expect("prepare progressive stream");
    assert!(prepared);

    let client = reqwest::Client::new();
    let url = node_b.http_blob_url(&blob);

    // 1. Open-ended `Range: bytes=0-` MUST immediately return the cached 256 KiB prefix.
    let first_resp = client
        .get(&url)
        .header("Origin", "http://127.0.0.1:4780")
        .header("Range", "bytes=0-")
        .send()
        .await
        .expect("initial open-ended range");
    assert_eq!(first_resp.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(
        first_resp
            .headers()
            .get("content-range")
            .and_then(|v| v.to_str().ok()),
        Some("bytes 0-262143/1572864")
    );
    assert_eq!(
        first_resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok()),
        Some("video/mp4")
    );
    let mut assembled = first_resp.bytes().await.expect("read first window").to_vec();
    assert_eq!(assembled.len(), 262_144);

    // 2. Continue issuing open-ended `Range: bytes=<offset>-` requests (just like Chrome `<video>`)
    //    until EOF — reuses the pooled QUIC connection across every 512 KiB window.
    while assembled.len() < total_size {
        let offset = assembled.len();
        let resp = client
            .get(&url)
            .header("Origin", "http://127.0.0.1:4780")
            .header("Range", format!("bytes={offset}-"))
            .send()
            .await
            .expect("subsequent open-ended range");
        assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
        let chunk = resp.bytes().await.expect("read subsequent window");
        assert!(!chunk.is_empty(), "progressive chunk must not be empty");
        assembled.extend_from_slice(&chunk);
    }

    assert_eq!(assembled.len(), payload.len());
    assert_eq!(assembled, payload);

    node_b.shutdown().await.expect("shutdown viewer");
    node_a.shutdown().await.expect("shutdown creator");
}
