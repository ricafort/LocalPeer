//! Milestone 4 tests: `ChunkedBlobLive` rolling 2s CMAF live streaming + auto-VOD finalization
//! and dual-rail offline Ed25519 release updater verification.

use iroh_blobs::store::fs::FsStore;
use localpeer_node::{ChunkedBlobLive, LiveTransport, verify_release_artifact};
use localpeer_proto::{
    BlobHash, LiveSegmentAnnouncement, ReleaseArtifact, ReleaseManifest, SignedEnvelope,
    SigningIdentity,
};
use tempfile::TempDir;
use tokio::io::AsyncReadExt;

#[tokio::test]
async fn chunked_blob_live_streams_segments_and_finalizes_vod_blob() {
    let dir = TempDir::new().unwrap();
    let blobs = FsStore::load(dir.path().join("blobs")).await.unwrap();
    let live = ChunkedBlobLive::new(blobs.clone());
    let mut rx = live.subscribe_announcements();

    let creator = SigningIdentity::from_seed([0x71; 32]);
    let seg0 = b"CMAF-INIT-AND-SEG0-BYTES|".to_vec();
    let seg1 = b"CMAF-SEG1-2S-BYTES|".to_vec();
    let seg2 = b"CMAF-SEG2-FINAL-BYTES".to_vec();

    for (seq, bytes) in [(0u64, &seg0), (1u64, &seg1), (2u64, &seg2)] {
        let ann = SignedEnvelope::sign(
            &creator,
            1_764_250_000 + seq * 2,
            LiveSegmentAnnouncement {
                stream_slug: "gpu-live-stream".to_string(),
                segment_seq: seq,
                segment_blob: BlobHash::of_bytes(bytes),
                duration_ms: 2000,
                is_final: seq == 2,
            },
        )
        .unwrap();
        let stored = live.publish_segment(ann, bytes.clone()).await.unwrap();
        assert_eq!(stored, BlobHash::of_bytes(bytes));

        let received = rx.recv().await.unwrap();
        assert_eq!(received.payload.segment_seq, seq);
    }

    let vod_hash = live.end_stream("gpu-live-stream").await.unwrap();
    let mut expected_vod = Vec::new();
    expected_vod.extend_from_slice(&seg0);
    expected_vod.extend_from_slice(&seg1);
    expected_vod.extend_from_slice(&seg2);
    assert_eq!(vod_hash, BlobHash::of_bytes(&expected_vod));

    // Read the finalized VOD straight back from `iroh-blobs` to confirm persistence.
    let mut reader = blobs
        .blobs()
        .reader(iroh_blobs::Hash::from_bytes(*vod_hash.as_bytes()));
    let mut actual_vod = Vec::new();
    reader.read_to_end(&mut actual_vod).await.unwrap();
    assert_eq!(actual_vod, expected_vod);

    blobs.shutdown().await.unwrap();
}

#[test]
fn dual_rail_release_updater_verifies_ed25519_and_blake3_and_blocks_tampering() {
    let release_key = SigningIdentity::from_seed([0x81; 32]);
    let attacker_key = SigningIdentity::from_seed([0x82; 32]);
    let binary_bytes = b"LocalPeer-v0.1.0-windows-x86_64-binary-bytes";

    let manifest = ReleaseManifest {
        version: "0.1.0".to_string(),
        notes_md: "Initial sovereign P2P release.".to_string(),
        published_at: 1_764_260_000,
        artifacts: vec![ReleaseArtifact {
            target_triple: "x86_64-pc-windows-msvc".to_string(),
            filename: "LocalPeer-0.1.0-x86_64.msi".to_string(),
            blob_hash: BlobHash::of_bytes(binary_bytes),
            byte_len: binary_bytes.len() as u64,
            https_mirror_url: Some(
                "https://github.com/ricafort/LocalPeer/releases/download/v0.1.0/LocalPeer-0.1.0-x86_64.msi"
                    .to_string(),
            ),
        }],
    };

    let signed = SignedEnvelope::sign(&release_key, 1_764_260_000, manifest.clone()).unwrap();
    let verified = verify_release_artifact(
        &signed,
        &release_key.channel_id(),
        "x86_64-pc-windows-msvc",
        binary_bytes,
    )
    .expect("valid binary passes");
    assert_eq!(verified.filename, "LocalPeer-0.1.0-x86_64.msi");

    // Corrupted/tampered binary bytes MUST fail BLAKE3 verification.
    let mut tampered = binary_bytes.to_vec();
    tampered[0] ^= 0xFF;
    assert!(
        verify_release_artifact(
            &signed,
            &release_key.channel_id(),
            "x86_64-pc-windows-msvc",
            &tampered,
        )
        .is_err()
    );

    // Manifest signed by an untrusted key MUST fail even if bytes match.
    let rogue = SignedEnvelope::sign(&attacker_key, 1_764_260_000, manifest).unwrap();
    assert!(
        verify_release_artifact(
            &rogue,
            &release_key.channel_id(),
            "x86_64-pc-windows-msvc",
            binary_bytes,
        )
        .is_err()
    );
}

#[tokio::test]
async fn three_node_live_mesh_reseeds_segment_after_broadcaster_goes_offline() {
    use localpeer_node::{LocalPeerNode, NodeConfig, RelaySetting};

    let dir_b = TempDir::new().unwrap();
    let dir_va = TempDir::new().unwrap();
    let dir_vb = TempDir::new().unwrap();

    let cfg = |p: &std::path::Path| NodeConfig {
        data_dir: p.to_path_buf(),
        relay: RelaySetting::Disabled,
        enable_mdns: false,
        enable_mainline_dht: false,
        unknown_key_pow_bits: 0,
        ..NodeConfig::default()
    };

    let broadcaster = LocalPeerNode::start(SigningIdentity::from_seed([0x91; 32]), cfg(dir_b.path()))
        .await
        .expect("start broadcaster");
    let viewer_a = LocalPeerNode::start(SigningIdentity::from_seed([0x92; 32]), cfg(dir_va.path()))
        .await
        .expect("start viewer A");
    let viewer_b = LocalPeerNode::start(SigningIdentity::from_seed([0x93; 32]), cfg(dir_vb.path()))
        .await
        .expect("start viewer B");

    let b_ch = broadcaster.channel_id();
    let b_addr = broadcaster.endpoint_addr();
    let va_ch = viewer_a.channel_id();
    let va_addr = viewer_a.endpoint_addr();

    // 1. Broadcaster publishes a 2-second CMAF live segment.
    let seg_bytes = b"LIVE-MESH-CMAF-SEGMENT-0001-PAYLOAD-BYTES-FOR-PEER-TREE".to_vec();
    let ann = broadcaster
        .publish_live_segment("mesh-live-demo", 1, seg_bytes.clone(), 2000, false)
        .await
        .expect("publish live segment");
    let seg_blob = ann.payload.segment_blob;

    // 2. Viewer A registers Broadcaster's address and fetches segment 1 over QUIC via mesh.
    viewer_a.register_live_segment_seeder(b_ch, "mesh-live-demo", seg_blob, b_ch, Some(b_addr));
    let fetched_a = viewer_a
        .fetch_live_segment_mesh(b_ch, "mesh-live-demo", 1, seg_blob, 1024 * 1024)
        .await
        .expect("viewer A fetches live segment from broadcaster");
    assert_eq!(fetched_a, seg_bytes);
    assert!(viewer_a.live_mesh_seeder_count(&b_ch, "mesh-live-demo") >= 1);

    // 3. Broadcaster shuts down completely (simulating home upload saturation / disconnect).
    broadcaster.shutdown().await.expect("shutdown broadcaster");

    // 4. Viewer B knows Viewer A re-seeds this segment and pulls it directly from Viewer A!
    viewer_b.register_live_segment_seeder(b_ch, "mesh-live-demo", seg_blob, va_ch, Some(va_addr));
    let fetched_b = viewer_b
        .fetch_live_segment_mesh(b_ch, "mesh-live-demo", 1, seg_blob, 1024 * 1024)
        .await
        .expect("viewer B fetches live segment from sibling viewer A while broadcaster is offline");
    assert_eq!(fetched_b, seg_bytes);
    assert!(viewer_b.live_mesh_seeder_count(&b_ch, "mesh-live-demo") >= 2);

    viewer_b.shutdown().await.unwrap();
    viewer_a.shutdown().await.unwrap();
}
