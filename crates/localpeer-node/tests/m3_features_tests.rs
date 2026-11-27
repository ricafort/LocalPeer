//! Milestone 3 end-to-end tests: Pkarr 1KB DHT + subscriber republish, XChaCha20-Poly1305
//! MembershipPass encryption, anti-freebooter pHash provenance, 3-tier Lifeboat anti-hijack,
//! and countersigned SignedBoost OBS SSE alerts.

use std::time::{SystemTime, UNIX_EPOCH};

use localpeer_node::{
    LifeboatEvidence, LocalPeerNode, MAX_PKARR_BEP44_BYTES, NodeConfig, ProvenanceRecord,
    ProvenanceRegistry, ProvenanceVerdict, RelaySetting, SyncRecord, build_signed_pkarr_packet,
    decrypt_member_blob, encrypt_member_blob, evaluate_lifeboat_claim, issue_membership_pass,
    unseal_membership_pass, validate_for_subscriber_republish, verify_and_parse_pkarr_packet,
};
use localpeer_proto::{
    BlobHash, LifeboatClaim, LifeboatVerificationTier, PerceptualHash, SignedBoost, SignedEnvelope,
    SigningIdentity,
};
use tempfile::TempDir;

#[test]
fn pkarr_1000_byte_budget_and_subscriber_republish_without_creator_key() {
    let creator = SigningIdentity::from_seed([0x31; 32]);
    let root_blob = BlobHash::of_bytes(b"channel-root-manifest-v1");

    let packet = build_signed_pkarr_packet(
        &creator,
        root_blob,
        Some("ricafort.github.io"),
        Some("https://relay.example.org"),
    )
    .expect("build pkarr packet");
    assert!(packet.encoded_packet().len() <= MAX_PKARR_BEP44_BYTES);

    let wire = packet.serialize();
    let parsed = verify_and_parse_pkarr_packet(&wire).expect("parse pkarr packet");
    assert_eq!(parsed.channel_id, creator.channel_id());
    assert_eq!(parsed.root_manifest_blob, root_blob);
    assert_eq!(parsed.vanity_domain.as_deref(), Some("ricafort.github.io"));
    assert_eq!(
        parsed.relay_url.as_deref(),
        Some("https://relay.example.org")
    );

    // Subscriber auto-pinner validates and republishes the signed packet without creator's secret key.
    let republished = validate_for_subscriber_republish(&wire, &creator.channel_id())
        .expect("subscriber republish");
    assert_eq!(republished.serialize(), wire);

    // Wrong expected creator MUST be rejected.
    let other = SigningIdentity::from_seed([0x32; 32]).channel_id();
    assert!(validate_for_subscriber_republish(&wire, &other).is_err());
}

#[test]
fn xchacha20_membership_pass_encrypts_and_restricts_decryption_to_member() {
    let creator = SigningIdentity::from_seed([0x41; 32]);
    let member = SigningIdentity::from_seed([0x42; 32]);
    let outsider = SigningIdentity::from_seed([0x43; 32]);

    let tier_key = [0x9Au8; 32];
    let plaintext = b"Early-access 4K RTX benchmark master bytes!";
    let encrypted_blob = encrypt_member_blob(&tier_key, [0x01; 24], plaintext).expect("encrypt");
    assert_ne!(&encrypted_blob[24..], plaintext);

    let pass = issue_membership_pass(
        &creator,
        member.channel_id(),
        "pro-tier".to_string(),
        5_000,
        &tier_key,
        [0x02; 24],
        1_000,
    )
    .expect("issue membership pass");

    // Active member unseals the exact tier key and decrypts the blob.
    let unsealed_key = unseal_membership_pass(&member, &pass, 2_500).expect("unseal pass");
    assert_eq!(unsealed_key, tier_key);
    let decrypted = decrypt_member_blob(&unsealed_key, &encrypted_blob).expect("decrypt");
    assert_eq!(decrypted, plaintext);

    // Expired pass MUST fail.
    assert!(unseal_membership_pass(&member, &pass, 5_000).is_err());
    // Outsider MUST NOT unseal another member's pass.
    assert!(unseal_membership_pass(&outsider, &pass, 2_500).is_err());
}

#[test]
fn provenance_collapses_freebooter_rip_and_lifeboat_blocks_tier3_hijackers() {
    let original_creator = SigningIdentity::from_seed([0x51; 32]);
    let ripper = SigningIdentity::from_seed([0x52; 32]);

    let orig_phash = PerceptualHash::from_bytes([0xAA; 16]);
    let mut rip_bytes = [0xAA; 16];
    rip_bytes[0] ^= 0b0000_0111; // 3-bit Hamming distance (re-encoded rip)
    let rip_phash = PerceptualHash::from_bytes(rip_bytes);

    let mut reg = ProvenanceRegistry::new();
    reg.register(ProvenanceRecord {
        creator: original_creator.channel_id(),
        slug: "original-video".to_string(),
        first_seen_at: 1000,
        phash: orig_phash,
    });

    assert_eq!(
        reg.evaluate(&original_creator.channel_id(), &orig_phash, 1500),
        ProvenanceVerdict::Original
    );
    assert_eq!(
        reg.evaluate(&ripper.channel_id(), &rip_phash, 2000),
        ProvenanceVerdict::LikelyFreebooterRip {
            original_creator: original_creator.channel_id(),
            original_slug: "original-video".to_string(),
            hamming_distance: 3,
        }
    );

    // 3-Tier Lifeboat anti-hijack verification.
    let claim = SignedEnvelope::sign(
        &original_creator,
        3000,
        LifeboatClaim {
            youtube_channel_id: "UC29czJJhZSwKqMWJceoVOiA".to_string(),
            verified_vanity_domain: Some("ricafort.github.io".to_string()),
            seq: 1,
        },
    )
    .expect("sign claim");

    let t1 = evaluate_lifeboat_claim(
        &claim,
        &LifeboatEvidence {
            has_pre_ban_bio_witness: true,
            vanity_domain_matches_legacy_channel: false,
            archive_phash_verified: false,
        },
    )
    .unwrap();
    assert_eq!(t1, LifeboatVerificationTier::Tier1PreBanWitness);
    assert!(t1.allows_auto_redirect());

    let t2 = evaluate_lifeboat_claim(
        &claim,
        &LifeboatEvidence {
            has_pre_ban_bio_witness: false,
            vanity_domain_matches_legacy_channel: true,
            archive_phash_verified: true,
        },
    )
    .unwrap();
    assert_eq!(t2, LifeboatVerificationTier::Tier2PostBanDomainAndArchiveProof);
    assert!(t2.allows_auto_redirect());

    let hijacker_claim = SignedEnvelope::sign(
        &ripper,
        3001,
        LifeboatClaim {
            youtube_channel_id: "UC29czJJhZSwKqMWJceoVOiA".to_string(),
            verified_vanity_domain: None,
            seq: 1,
        },
    )
    .expect("sign hijacker claim");
    let t3 = evaluate_lifeboat_claim(
        &hijacker_claim,
        &LifeboatEvidence {
            has_pre_ban_bio_witness: false,
            vanity_domain_matches_legacy_channel: false,
            archive_phash_verified: false,
        },
    )
    .unwrap();
    assert_eq!(t3, LifeboatVerificationTier::Tier3Unverified);
    assert!(!t3.allows_auto_redirect());
}

#[tokio::test]
async fn countersigned_superchat_fires_obs_alert_while_forged_boost_is_dropped() {
    let dir_a = TempDir::new().unwrap();
    let dir_b = TempDir::new().unwrap();
    let creator = SigningIdentity::from_seed([0x61; 32]);
    let viewer = SigningIdentity::from_seed([0x62; 32]);

    let make_cfg = |d: &TempDir| NodeConfig {
        data_dir: d.path().to_path_buf(),
        relay: RelaySetting::Disabled,
        enable_mdns: false,
        enable_mainline_dht: false,
        unknown_key_pow_bits: 0,
        ..NodeConfig::default()
    };

    let node_a = LocalPeerNode::start(creator.clone(), make_cfg(&dir_a))
        .await
        .unwrap();
    let node_b = LocalPeerNode::start(viewer.clone(), make_cfg(&dir_b))
        .await
        .unwrap();

    let mut obs_rx = node_a.subscribe_boost_alerts();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();

    let valid_boost = SignedBoost::issue(
        &creator,
        "live-01".to_string(),
        viewer.channel_id(),
        "Thanks for the open-weights guide!".to_string(),
        "5000 sats".to_string(),
        "bolt12".to_string(),
        BlobHash::of_bytes(b"preimage-1"),
        now,
    )
    .unwrap();

    let mut forged_boost = SignedBoost::issue(
        &viewer,
        "live-01".to_string(),
        viewer.channel_id(),
        "Forged $999 boost".to_string(),
        "999.00 USD".to_string(),
        "stripe".to_string(),
        BlobHash::of_bytes(b"fake-preimage"),
        now,
    )
    .unwrap();
    forged_boost.creation_author = creator.channel_id();

    let (accepted, rejected) = node_b
        .push_records_to_peer(
            node_a.endpoint_addr(),
            vec![
                SyncRecord::SignedBoost(forged_boost),
                SyncRecord::SignedBoost(valid_boost.clone()),
            ],
        )
        .await
        .unwrap();
    assert_eq!(accepted, 1);
    assert_eq!(rejected, 1);

    let fired = tokio::time::timeout(std::time::Duration::from_secs(2), obs_rx.recv())
        .await
        .expect("obs alert timeout")
        .expect("obs alert received");
    assert_eq!(fired.display_amount, "5000 sats");
    assert_eq!(fired.receipt_hash, valid_boost.receipt_hash);

    node_b.shutdown().await.unwrap();
    node_a.shutdown().await.unwrap();
}
