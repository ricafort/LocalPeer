//! 100% offline `v0.8.0` Phase 1 integration tests:
//! 1. `LPENC1` chunked streaming `XChaCha20-Poly1305` member media encryption (multi-chunk,
//!    0-byte edge case, legacy v1 compatibility, header/chunk-swap/truncation rejection, and
//!    two-node P2P random-access byte-range streaming).
//! 2. Real P2P `DisputeNotice` delivery over `LOCALPEER_SYNC_ALPN` with BLAKE3 micro-PoW
//!    anti-spam enforcement and strict `target_creator` scoping.

use localpeer_node::{
    LPENC1_DEFAULT_CHUNK_SIZE, LPENC1_HEADER_LEN, LPENC1_TAG_LEN,
    LocalPeerNode, Lpenc1Header, NodeConfig, NodeError, RelaySetting, SyncRecord,
    decrypt_member_blob, encrypt_file_to_lpenc1, encrypt_member_blob,
};
use localpeer_proto::{
    BlobHash, DisputeNotice, MediaKind, SignedEnvelope, SigningIdentity,
};
use tempfile::TempDir;

#[tokio::test]
async fn lpenc1_streaming_crypto_roundtrip_legacy_compat_and_tamper_rejection() {
    let dir = TempDir::new().unwrap();
    let key = [0x5Au8; 32];
    let base_nonce = [0x33u8; 16];

    // 1. Multi-chunk file (600 KiB across 3 chunks at 256 KiB chunk size).
    let raw_len = 600 * 1024usize;
    let plaintext: Vec<u8> = (0..raw_len).map(|i| (i.wrapping_mul(37) % 251) as u8).collect();
    let in_path = dir.path().join("member-600k.bin");
    let out_path = dir.path().join("member-600k.lpenc1");
    std::fs::write(&in_path, &plaintext).unwrap();

    let hdr = encrypt_file_to_lpenc1(&in_path, &out_path, &key, base_nonce, LPENC1_DEFAULT_CHUNK_SIZE)
        .await
        .expect("encrypt 600k to LPENC1");
    assert_eq!(hdr.plaintext_len, raw_len as u64);
    assert_eq!(hdr.chunk_count(), 3);

    let sealed = std::fs::read(&out_path).unwrap();
    assert_eq!(sealed.len() as u64, hdr.expected_sealed_len().unwrap());

    // Backward-compatible `decrypt_member_blob` handles `LPENC1` seamlessly.
    let decrypted = decrypt_member_blob(&key, &sealed).expect("decrypt LPENC1 via unified helper");
    assert_eq!(decrypted, plaintext);

    // 2. 0-byte edge case still emits 1 authenticated chunk so header tampering is caught.
    let empty_in = dir.path().join("empty.bin");
    let empty_out = dir.path().join("empty.lpenc1");
    std::fs::write(&empty_in, b"").unwrap();
    let empty_hdr = encrypt_file_to_lpenc1(
        &empty_in,
        &empty_out,
        &key,
        [0x77u8; 16],
        LPENC1_DEFAULT_CHUNK_SIZE,
    )
    .await
    .expect("encrypt 0-byte LPENC1");
    assert_eq!(empty_hdr.chunk_count(), 1);
    let empty_sealed = std::fs::read(&empty_out).unwrap();
    assert_eq!(empty_sealed.len(), LPENC1_HEADER_LEN + LPENC1_TAG_LEN);
    assert!(decrypt_member_blob(&key, &empty_sealed).unwrap().is_empty());

    // 3. Legacy single-shot blob still decrypts cleanly.
    let legacy_pt = b"legacy single-shot XChaCha20 payload";
    let legacy_ct = encrypt_member_blob(&key, [0x11u8; 24], legacy_pt).unwrap();
    assert_eq!(decrypt_member_blob(&key, &legacy_ct).unwrap(), legacy_pt);

    // 4. Tampering with header byte MUST fail closed.
    let mut bad_hdr = sealed.clone();
    bad_hdr[18] ^= 0x01; // flip bit in base_nonce
    assert!(decrypt_member_blob(&key, &bad_hdr).is_err());

    // 5. Swapping chunk 0 and chunk 1 MUST fail (index + is_final bound in nonce & AAD).
    let mut swapped = sealed.clone();
    let stride = LPENC1_DEFAULT_CHUNK_SIZE as usize + LPENC1_TAG_LEN;
    let c0_start = LPENC1_HEADER_LEN;
    let c1_start = LPENC1_HEADER_LEN + stride;
    let c0_copy = swapped[c0_start..c0_start + stride].to_vec();
    let c1_copy = swapped[c1_start..c1_start + stride].to_vec();
    swapped[c0_start..c0_start + stride].copy_from_slice(&c1_copy);
    swapped[c1_start..c1_start + stride].copy_from_slice(&c0_copy);
    assert!(decrypt_member_blob(&key, &swapped).is_err());

    // 6. Truncating final chunk MUST fail.
    let truncated = &sealed[..sealed.len() - 1];
    assert!(decrypt_member_blob(&key, truncated).is_err());

    // Sanity check chunk header math.
    let parsed = Lpenc1Header::parse(&sealed[..LPENC1_HEADER_LEN]).unwrap();
    assert_eq!(parsed, hdr);
    assert_eq!(parsed.chunk_plaintext_len(2), Some(88 * 1024));
}

#[tokio::test]
async fn two_node_lpenc1_member_range_streaming_and_p2p_dispute_delivery() {
    let dir_a = TempDir::new().unwrap();
    let dir_b = TempDir::new().unwrap();
    let dir_c = TempDir::new().unwrap();

    let node_a = LocalPeerNode::start(
        SigningIdentity::from_seed([0xA1; 32]),
        NodeConfig {
            data_dir: dir_a.path().to_path_buf(),
            relay: RelaySetting::Disabled,
            enable_mdns: false,
            enable_mainline_dht: false,
            unknown_key_pow_bits: 8,
            ..NodeConfig::default()
        },
    )
    .await
    .expect("start node A");
    let node_b = LocalPeerNode::start(
        SigningIdentity::from_seed([0xB2; 32]),
        NodeConfig {
            data_dir: dir_b.path().to_path_buf(),
            relay: RelaySetting::Disabled,
            enable_mdns: false,
            enable_mainline_dht: false,
            unknown_key_pow_bits: 8,
            ..NodeConfig::default()
        },
    )
    .await
    .expect("start node B");
    let node_c = LocalPeerNode::start(
        SigningIdentity::from_seed([0xC3; 32]),
        NodeConfig {
            data_dir: dir_c.path().to_path_buf(),
            relay: RelaySetting::Disabled,
            enable_mdns: false,
            enable_mainline_dht: false,
            unknown_key_pow_bits: 8,
            ..NodeConfig::default()
        },
    )
    .await
    .expect("start node C");

    let addr_a = node_a.endpoint_addr();
    let addr_a_ticket = serde_json::to_string(&addr_a).unwrap();
    node_b
        .connect_and_discover_peer(&addr_a_ticket)
        .await
        .expect("B discovers A");
    node_c
        .connect_and_discover_peer(&addr_a_ticket)
        .await
        .expect("C discovers A");

    // 1. Node A publishes a 600 KiB multi-chunk LPENC1 members-only video.
    let mut member_bytes = vec![0u8; 600 * 1024];
    // Prefix with MP4 `ftyp` signature so MIME sniffing sees video/mp4.
    member_bytes[4..8].copy_from_slice(b"ftyp");
    for (i, b) in member_bytes.iter_mut().enumerate().skip(16) {
        *b = (i.wrapping_mul(13) % 256) as u8;
    }
    let media_path = dir_a.path().join("vip-600k.mp4");
    std::fs::write(&media_path, &member_bytes).unwrap();

    let env = node_a
        .publish_member_only_media(
            &media_path,
            None,
            None,
            "VIP Multi-Chunk Stream".to_string(),
            "Encrypted with LPENC1".to_string(),
            MediaKind::Video,
            vec!["vip".to_string()],
            None,
            vec![],
            "vip".to_string(),
        )
        .await
        .expect("publish LPENC1 member video");
    let blob = env.payload.renditions[0].blob;

    // Issue pass to Node B only.
    let (_, pass_token) = node_a
        .issue_member_pass_token(node_b.channel_id(), "vip", 30)
        .expect("issue pass to B");
    node_b.import_member_pass_token(&pass_token).expect("B imports pass");

    // Unauthorized Node C MUST fail.
    assert!(
        node_c
            .inspect_member_blob(node_a.channel_id(), blob, "vip")
            .await
            .is_err()
    );

    // Authorized Node B inspects in O(1) RAM and streams a range crossing chunk 0 -> chunk 1 -> chunk 2.
    let info = node_b
        .inspect_member_blob(node_a.channel_id(), blob, "vip")
        .await
        .expect("B inspects LPENC1 blob");
    assert!(info.is_chunked);
    assert_eq!(info.total_len, member_bytes.len() as u64);
    assert_eq!(&info.probe_prefix[4..8], b"ftyp");

    let start = (256 * 1024 - 17) as u64;
    let end = (512 * 1024 + 42) as u64;
    let mut rx = node_b
        .stream_decrypted_member_range(node_a.channel_id(), blob, "vip", start, end)
        .await
        .expect("B streams mid-file cross-chunk range");
    let mut collected = Vec::new();
    while let Some(item) = rx.recv().await {
        collected.extend_from_slice(&item.expect("chunk decrypt ok"));
    }
    assert_eq!(collected, member_bytes[start as usize..=end as usize]);

    // 2. Real P2P DisputeNotice delivery over `LOCALPEER_SYNC_ALPN`:
    //    Node B (unknown claimant with 8-bit PoW) submits a dispute targeting Node A.
    let (dispute_id, _dispute_env, delivered) = node_b
        .submit_dispute_notice(
            node_a.channel_id(),
            blob,
            env.payload.slug.clone(),
            "Original Studio".to_string(),
            "mailto:claims@example.org".to_string(),
            "Claiming licensed soundtrack at 00:45".to_string(),
            Some("https://example.org/evidence".to_string()),
        )
        .await
        .expect("B submits dispute notice");
    assert!(delivered, "dispute notice must deliver live over LOCALPEER_SYNC_ALPN");

    let inbox_a = node_a.list_dispute_notices().expect("list A disputes");
    assert!(
        inbox_a.iter().any(|d| d.dispute_id == dispute_id
            && d.envelope.author == node_b.channel_id()
            && d.envelope.payload.target_creator == Some(node_a.channel_id())),
        "Node A's Studio Inbox must contain Node B's verified DisputeNotice"
    );

    // 3. Unknown key submitting a DisputeNotice WITHOUT PoW MUST be rejected (`InsufficientPow`).
    let no_pow_dispute = SignedEnvelope::sign(
        &SigningIdentity::from_seed([0xD4; 32]),
        1_700_000_000,
        DisputeNotice {
            target_blob: BlobHash::of_bytes(b"spam"),
            target_slug: "spam".to_string(),
            claimant_name: "Spammer".to_string(),
            claimant_contact: "spam@example.org".to_string(),
            claim_summary: "Unverified zero-PoW spam notice".to_string(),
            evidence_url: None,
            target_creator: Some(node_a.channel_id()),
            pow: None,
        },
    )
    .unwrap();
    let err = node_a
        .store()
        .ingest_sync_record(SyncRecord::DisputeNotice(no_pow_dispute), 8)
        .await;
    assert!(matches!(err, Err(NodeError::InsufficientPow)));

    // 4. DisputeNotice addressed to a DIFFERENT target_creator MUST be rejected by Node A's sync handler.
    let wrong_target = SignedEnvelope::sign(
        &SigningIdentity::from_seed([0xD5; 32]),
        1_700_000_001,
        DisputeNotice {
            target_blob: BlobHash::of_bytes(b"other"),
            target_slug: "other".to_string(),
            claimant_name: "Wrong Target".to_string(),
            claimant_contact: "other@example.org".to_string(),
            claim_summary: "Not addressed to Node A".to_string(),
            evidence_url: None,
            target_creator: Some(node_c.channel_id()),
            pow: None,
        },
    )
    .unwrap();
    let (accepted, rejected) = node_b
        .push_records_to_peer(addr_a, vec![SyncRecord::DisputeNotice(wrong_target)])
        .await
        .expect("push wrong-target dispute");
    assert_eq!(accepted, 0);
    assert_eq!(rejected, 1);

    node_a.shutdown().await.unwrap();
    node_b.shutdown().await.unwrap();
    node_c.shutdown().await.unwrap();
}
