//! Comprehensive deterministic tests for `localpeer-proto`.

use localpeer_proto::{
    AdvisoryLabel, BlobHash, CaptionTrack, ChannelId, ChannelProfile, ChannelRoutingMode,
    ChapterSegment, CommentEntry, CreationManifest, CreationRef, DisputeNotice, LicenseKind,
    LifeboatClaim, LifeboatVerificationTier, LiveSegmentAnnouncement, LookalikeAssessment,
    LookalikeInput, MediaKind, MediaRendition, MembershipPass, PaymentMethod, PerceptualHash,
    ProtoError, ReactionEntry, SignedBoost, SignedEnvelope, SigningIdentity, SponsorSlotManifest,
    SponsorTarget, ThreadModerationList, VanityDomainProof, assess_lookalike, canonical_cbor_bytes,
    compute_pow, derive_tag, format_dns_txt_record, format_handle, leading_zero_bits,
    parse_dns_txt_record, parse_handle, verify_handle_matches, verify_pow,
};

fn test_identity(seed_byte: u8) -> SigningIdentity {
    SigningIdentity::from_seed([seed_byte; 32])
}

#[test]
fn signed_envelope_verifies_and_rejects_tampering() {
    let creator = test_identity(0x11);
    let manifest = CreationManifest {
        slug: "local-llm-power-tuning-2026".to_string(),
        kind: MediaKind::Video,
        title: "Tuning Local LLM Throughput".to_string(),
        description_md: "Zero cloud APIs required.".to_string(),
        published_at: 1_764_210_000,
        updated_at: 1_764_210_000,
        duration_ms: Some(642_500),
        renditions: vec![MediaRendition {
            label: "1080p-av1".to_string(),
            mime_type: "video/mp4".to_string(),
            blob: BlobHash::of_bytes(b"mock-video-bytes"),
            byte_len: 16,
            width: Some(1920),
            height: Some(1080),
            bitrate_bps: Some(4_500_000),
            sha256_mirror: None,
        }],
        thumbnail_blob: Some(BlobHash::of_bytes(b"thumb")),
        captions: vec![CaptionTrack {
            lang: "en".to_string(),
            label: "English".to_string(),
            vtt_blob: BlobHash::of_bytes(b"WEBVTT"),
        }],
        chapters: vec![ChapterSegment {
            start_ms: 0,
            end_ms: 135_000,
            title: "Test Hardware".to_string(),
        }],
        tags: vec!["local-ai".to_string(), "opensource".to_string()],
        license: LicenseKind::CcBy4,
        provenance_phash: Some(PerceptualHash::from_bytes([0xAB; 16])),
        frame_phashes: vec![],
        remixed_from: vec![CreationRef {
            creator: test_identity(0x22).channel_id(),
            slug: "upstream-benchmark".to_string(),
            blob: BlobHash::of_bytes(b"upstream"),
        }],
        member_tier_key_id: None,
        youtube_mirror_video_id: None,
    };

    let mut env = SignedEnvelope::sign(&creator, 1_764_210_000, manifest).expect("sign");
    assert!(env.verify().is_ok());
    assert_eq!(env.author, creator.channel_id());

    // Round-trip through canonical CBOR and confirm hash & verification stay identical.
    let encoded = canonical_cbor_bytes(&env).expect("encode");
    let decoded: SignedEnvelope<CreationManifest> =
        ciborium::from_reader(encoded.as_slice()).expect("decode");
    assert_eq!(decoded, env);
    assert!(decoded.verify().is_ok());
    assert_eq!(
        decoded.content_hash().expect("hash"),
        env.content_hash().expect("hash")
    );

    // Mutating any field must invalidate the Ed25519 signature.
    env.payload.title.push('!');
    assert_eq!(env.verify(), Err(ProtoError::InvalidSignature));
}

#[test]
fn domain_separation_prevents_cross_type_replay() {
    let id = test_identity(0x33);
    let label = AdvisoryLabel {
        target_hash: BlobHash::of_bytes(b"target"),
        label: "spam-link".to_string(),
        confidence_bps: 8500,
    };
    let env_label = SignedEnvelope::sign(&id, 100, label).expect("sign label");

    // Reusing the raw signature on a different SignablePayload type MUST fail even with same author/time.
    let fake_proof = SignedEnvelope {
        version: env_label.version,
        author: env_label.author,
        created_at: env_label.created_at,
        payload: VanityDomainProof {
            domain: "example.com".to_string(),
            seq: 1,
        },
        signature: env_label.signature,
    };
    assert_eq!(fake_proof.verify(), Err(ProtoError::InvalidSignature));
}

#[test]
fn crockford_handle_derivation_and_dns_vanity_parsing() {
    // Craft a ChannelId whose top 20 bits are 0b10101_00001_11111_00000 => indices [21, 1, 31, 0] => "n1z0"
    // Bit layout: raw[0] = 10101_000, raw[1] = 01_11111_0, raw[2] = 0000_xxxx (low 4 bits ignored).
    let mut raw = [0u8; 32];
    raw[0] = 0b1010_1000;
    raw[1] = 0b0111_1110;
    raw[2] = 0b0000_1111; // bottom 4 bits ignored by 20-bit prefix
    let cid = ChannelId::from_bytes(raw);
    assert_eq!(derive_tag(&cid), "n1z0");

    let formatted = format_handle("RicafortLabs", &cid).expect("format handle");
    assert_eq!(formatted, "@ricafortlabs#n1z0");

    let parsed = parse_handle(&formatted).expect("parse handle");
    assert!(verify_handle_matches(&parsed, &cid));

    // Crockford confusion-tolerance: 'I'/'L' map to '1' and 'O' maps to '0'.
    let typo_parsed = parse_handle("@ricafortlabs#nIzO").expect("crockford normalization");
    assert!(verify_handle_matches(&typo_parsed, &cid));

    // DNS TXT record round-trip.
    let txt = format_dns_txt_record(&cid);
    assert_eq!(parse_dns_txt_record(&txt).expect("parse txt"), cid);
    assert!(parse_dns_txt_record("id=deadbeef").is_err());
}

#[test]
fn blake3_micro_pow_mines_verifies_and_rejects_underwork() {
    let author = test_identity(0x44);
    let comment = CommentEntry {
        creation_author: test_identity(0x11).channel_id(),
        creation_slug: "bench-01".to_string(),
        comment_id: BlobHash::of_bytes(b"comment-1"),
        parent_id: None,
        body_md: "Great open-source benchmarks! https://example.org".to_string(),
        timestamp_ref_ms: Some(42_000),
        deleted: false,
        seq: 1,
        pow: None,
    };

    let author_id = author.channel_id();
    let binding = comment
        .pow_binding_bytes(&author_id)
        .expect("binding bytes");
    // 12 bits takes < 2ms in debug mode while exercising real leading-zero verification.
    let stamp = compute_pow(&binding, 12).expect("mine pow");
    assert!(verify_pow(&binding, &stamp, 12).is_ok());
    assert!(verify_pow(&binding, &stamp, 24).is_err());

    // Attaching the PoW stamp does NOT alter pow_binding_bytes(&author_id).
    let mut stamped = comment;
    stamped.pow = Some(stamp);
    let binding_after = stamped
        .pow_binding_bytes(&author_id)
        .expect("binding after");
    assert_eq!(binding, binding_after);
    assert!(verify_pow(&binding_after, stamped.pow.as_ref().unwrap(), 12).is_ok());

    let signed = SignedEnvelope::sign(&author, 1_764_210_500, stamped).expect("sign comment");
    assert!(signed.verify().is_ok());
    assert_eq!(leading_zero_bits(&[0x00, 0x0f, 0xff, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]), 12);
}

#[test]
fn reaction_validation_and_sponsor_slot_matching() {
    let voter = test_identity(0x55);
    let bad_reaction = ReactionEntry {
        creation_author: test_identity(0x11).channel_id(),
        creation_slug: "video-1".to_string(),
        vote: 2,
        seq: 1,
        pow: None,
    };
    assert_eq!(
        bad_reaction.validate_vote(),
        Err(ProtoError::InvalidReactionVote(2))
    );

    let dislike = ReactionEntry {
        vote: -1,
        ..bad_reaction
    };
    assert!(dislike.validate_vote().is_ok());
    assert!(SignedEnvelope::sign(&voter, 200, dislike).expect("sign").verify().is_ok());

    let slot = SponsorSlotManifest {
        campaign_id: "nov-2026".to_string(),
        target: SponsorTarget::AllCatalog,
        sponsor_name: "OpenHardware Co".to_string(),
        clip_blob: Some(BlobHash::of_bytes(b"sponsor-clip")),
        insert_at_chapter_index: Some(1),
        insert_at_ms: Some(135_000),
        cta_title: "20% off dev kits".to_string(),
        cta_url: "https://example.org/devkit".to_string(),
        promo_code: Some("LOCALPEER20".to_string()),
        active_from: 1000,
        expires_at: 2000,
        seq: 1,
    };
    assert!(!slot.matches_creation("any-video", 999));
    assert!(slot.matches_creation("any-video", 1500));
    assert!(!slot.matches_creation("any-video", 2000));
}

#[test]
fn signed_boost_countersig_prevents_spoofing() {
    let creator = test_identity(0x11);
    let viewer = test_identity(0x66);
    let imposter = test_identity(0x77);

    let mut boost = SignedBoost::issue(
        &creator,
        "live-stream-1".to_string(),
        viewer.channel_id(),
        "Keep building sovereign tools!".to_string(),
        "10.00 USD".to_string(),
        "bolt12".to_string(),
        BlobHash::of_bytes(b"bolt12-preimage"),
        1_764_220_000,
    )
    .expect("issue boost");
    assert!(boost.verify_countersig().is_ok());

    // Tampering with amount must fail countersig verification.
    boost.display_amount = "1000.00 USD".to_string();
    assert_eq!(boost.verify_countersig(), Err(ProtoError::InvalidSignature));

    // A viewer trying to forge a countersig claiming to be `creator` MUST fail.
    let mut forged = SignedBoost::issue(
        &imposter,
        "live-stream-1".to_string(),
        viewer.channel_id(),
        "Fake $500 boost".to_string(),
        "500.00 USD".to_string(),
        "stripe".to_string(),
        BlobHash::of_bytes(b"fake"),
        1_764_220_001,
    )
    .expect("issue imposter");
    forged.creation_author = creator.channel_id();
    assert_eq!(forged.verify_countersig(), Err(ProtoError::InvalidSignature));
}

#[test]
fn lookalike_shield_flags_newer_low_seeder_impersonator_only() {
    let established = test_identity(0x11).channel_id();
    let impersonator = test_identity(0x99).channel_id();
    let av_a = PerceptualHash::from_bytes([0b1010_1010; 16]);
    let mut av_b_bytes = [0b1010_1010; 16];
    av_b_bytes[0] ^= 0b0000_0011; // 2-bit Hamming distance (near-identical recompressed avatar)
    let av_b = PerceptualHash::from_bytes(av_b_bytes);
    assert_eq!(av_a.hamming_distance(&av_b), 2);

    let assessment = assess_lookalike(&LookalikeInput {
        candidate_id: impersonator,
        candidate_slug: "ricafortlabs".to_string(),
        candidate_avatar: Some(av_b),
        candidate_in_wot: false,
        candidate_seeders: 2,
        candidate_first_seen: 2000,
        established_id: established,
        established_slug: "ricafortlabs".to_string(),
        established_avatar: Some(av_a),
        established_seeders: 500,
        established_first_seen: 1000,
    });
    assert!(matches!(
        assessment,
        LookalikeAssessment::UnverifiedLookalike { .. }
    ));

    // Same channel or WoT-followed channel is never flagged.
    let clear = assess_lookalike(&LookalikeInput {
        candidate_id: established,
        candidate_slug: "ricafortlabs".to_string(),
        candidate_avatar: Some(av_a),
        candidate_in_wot: false,
        candidate_seeders: 500,
        candidate_first_seen: 1000,
        established_id: established,
        established_slug: "ricafortlabs".to_string(),
        established_avatar: Some(av_a),
        established_seeders: 500,
        established_first_seen: 1000,
    });
    assert_eq!(clear, LookalikeAssessment::Clear);
}

#[test]
fn remaining_wire_schemas_sign_and_verify() {
    let creator = test_identity(0x12);
    let member = test_identity(0x13);

    let profile = ChannelProfile {
        display_name: "RicafortLabs".to_string(),
        slug: "ricafortlabs".to_string(),
        vanity_domain: Some("ricafort.github.io".to_string()),
        bio: "Local AI & hardware benchmarks.".to_string(),
        avatar_blob: None,
        avatar_phash: None,
        banner_blob: None,
        topics: vec!["local-ai".to_string()],
        blossom_mirrors: vec![],
        payment_links: vec![
            PaymentMethod::Bolt12Offer {
                offer: "lno1example".to_string(),
            },
            PaymentMethod::FiatLink {
                label: "Ko-fi".to_string(),
                url: "https://ko-fi.com/example".to_string(),
            },
        ],
        seq: 1,
    };
    assert!(SignedEnvelope::sign(&creator, 10, profile).unwrap().verify().is_ok());

    let mod_list = ThreadModerationList {
        creation_slug: "bench-01".to_string(),
        pinned_comment: Some(BlobHash::of_bytes(b"c1")),
        hearted_comments: vec![BlobHash::of_bytes(b"c1")],
        hidden_comments: vec![BlobHash::of_bytes(b"spam")],
        seq: 1,
    };
    assert!(SignedEnvelope::sign(&creator, 11, mod_list).unwrap().verify().is_ok());

    let pass = MembershipPass {
        creator: creator.channel_id(),
        member: member.channel_id(),
        tier_id: "pro".to_string(),
        valid_until: 5000,
        encrypted_tier_key: vec![1, 2, 3, 4],
    };
    assert!(pass.is_active_at(4999));
    assert!(!pass.is_active_at(5000));
    assert!(SignedEnvelope::sign(&creator, 12, pass).unwrap().verify().is_ok());

    let dispute = DisputeNotice {
        target_blob: BlobHash::of_bytes(b"blob"),
        target_slug: "bench-01".to_string(),
        claimant_name: "Original Creator".to_string(),
        claimant_contact: "mailto:legal@example.org".to_string(),
        claim_summary: "Unlicensed audio stem at 01:12".to_string(),
        evidence_url: None,
        target_creator: None,
        pow: None,
    };
    assert!(SignedEnvelope::sign(&member, 13, dispute).unwrap().verify().is_ok());

    let seg = LiveSegmentAnnouncement {
        stream_slug: "live-01".to_string(),
        segment_seq: 0,
        segment_blob: BlobHash::of_bytes(b"cmaf-seg-0"),
        duration_ms: 2000,
        is_final: false,
    };
    assert!(SignedEnvelope::sign(&creator, 14, seg).unwrap().verify().is_ok());

    let lifeboat = LifeboatClaim {
        youtube_channel_id: "UC29czJJhZSwKqMWJceoVOiA".to_string(),
        verified_vanity_domain: Some("ricafort.github.io".to_string()),
        seq: 1,
    };
    assert!(SignedEnvelope::sign(&creator, 15, lifeboat).unwrap().verify().is_ok());
    assert_eq!(ChannelRoutingMode::default(), ChannelRoutingMode::PreferLocalPeer);
    assert!(LifeboatVerificationTier::Tier1PreBanWitness.allows_auto_redirect());
    assert!(LifeboatVerificationTier::Tier2PostBanDomainAndArchiveProof.allows_auto_redirect());
    assert!(!LifeboatVerificationTier::Tier3Unverified.allows_auto_redirect());
}

#[test]
fn recovery_key_roundtrip_detects_typos_and_passphrase_enforces_12_words() {
    use localpeer_proto::{
        decode_recovery_key, derive_identity_from_passphrase, encode_recovery_key,
    };

    let orig = test_identity(0x7B);
    let encoded = encode_recovery_key(&orig);
    assert!(encoded.starts_with("LP1-"));

    // Exact roundtrip (plus lowercase/whitespace tolerance).
    let decoded = decode_recovery_key(&encoded.to_lowercase().replace('-', " ")).expect("decode");
    assert_eq!(decoded.channel_id(), orig.channel_id());
    assert_eq!(decoded.to_seed_bytes(), orig.to_seed_bytes());

    // Single-character corruption MUST fail the 16-bit BLAKE3 checksum.
    let mut bad = encoded.clone();
    let replacement = if bad.ends_with('Z') { '0' } else { 'Z' };
    bad.pop();
    bad.push(replacement);
    assert!(decode_recovery_key(&bad).is_err());

    // Passphrase KDF rejects short phrases (< 12 words) and is deterministic for >= 12 words.
    assert!(derive_identity_from_passphrase("too short phrase").is_err());
    let p1 = derive_identity_from_passphrase(
        "obsidian harbor velvet compass quantum timber granite lantern meadow river falcon beacon",
    )
    .expect("12-word phrase");
    let p2 = derive_identity_from_passphrase(
        "  OBSIDIAN  harbor velvet compass quantum timber granite lantern meadow river falcon beacon ",
    )
    .expect("normalized 12-word phrase");
    assert_eq!(p1.channel_id(), p2.channel_id());
}

#[test]
fn subscribe_entry_signs_verifies_and_binds_micro_pow() {
    use localpeer_proto::{SubscribeEntry, compute_pow, verify_pow};

    let creator = test_identity(0x51);
    let viewer = test_identity(0x52);

    let mut entry = SubscribeEntry {
        creator: creator.channel_id(),
        active: true,
        seq: 100,
        pow: None,
    };
    let viewer_id = viewer.channel_id();
    let binding = entry
        .pow_binding_bytes(&viewer_id)
        .expect("pow binding bytes");
    let stamp = compute_pow(&binding, 12).expect("mine 12-bit pow");
    entry.pow = Some(stamp);

    let env = SignedEnvelope::sign(&viewer, 1_760_000_000, entry).expect("sign subscribe entry");
    env.verify().expect("verify subscribe entry");
    let verified_binding = env
        .payload
        .pow_binding_bytes(&env.author)
        .expect("binding");
    verify_pow(&verified_binding, &env.payload.pow.expect("pow"), 12).expect("valid pow");

    // Flipping active status MUST break both the Ed25519 signature and PoW binding.
    let mut tampered = env.clone();
    tampered.payload.active = false;
    assert!(tampered.verify().is_err());
    let tampered_binding = tampered
        .payload
        .pow_binding_bytes(&tampered.author)
        .expect("tampered binding");
    assert!(verify_pow(&tampered_binding, &tampered.payload.pow.expect("pow"), 12).is_err());
}

#[test]
fn safety_label_list_family_pin_kdf_owner_badge_and_wot_ranking() {
    use localpeer_proto::{
        SafetyLabelEntry, SafetyLabelKind, SafetyLabelList, SafetyLabelTarget, WotScoreInput,
        compute_wot_discover_score, hash_family_pin, is_channel_owner_comment, verify_family_pin,
    };

    let steward = test_identity(0x61);
    let creator = test_identity(0x62);
    let impersonator = test_identity(0x63);

    // 1. Ed25519-signed SafetyLabelList verifies cleanly and rejects tampering.
    let list = SafetyLabelList {
        list_name: "Open Family Safe Pack".to_string(),
        description: "Opt-in community advisory labels".to_string(),
        entries: vec![SafetyLabelEntry {
            target: SafetyLabelTarget::Channel(impersonator.channel_id()),
            kind: SafetyLabelKind::Impersonator,
            reason: "Poses as verified channel".to_string(),
        }],
        seq: 1,
    };
    let env = SignedEnvelope::sign(&steward, 1_765_000_000, list).expect("sign label list");
    env.verify().expect("verify label list");
    let mut bad = env.clone();
    bad.payload.list_name = "Tampered Pack".to_string();
    assert!(bad.verify().is_err());

    // 2. Family PIN salted 65,536-round BLAKE3 KDF verifies exact PIN and rejects wrong PIN/salt.
    let salt = [0x9Au8; 16];
    let digest = hash_family_pin(&salt, "4829");
    assert!(verify_family_pin(&salt, &digest, "4829"));
    assert!(!verify_family_pin(&salt, &digest, "4828"));
    let other_salt = [0x9Bu8; 16];
    assert!(!verify_family_pin(&other_salt, &digest, "4829"));

    // 3. Cryptographic `✓ Channel Owner` badge matches ONLY the exact Ed25519 creator key.
    assert!(is_channel_owner_comment(
        &creator.channel_id(),
        &creator.channel_id()
    ));
    assert!(!is_channel_owner_comment(
        &impersonator.channel_id(),
        &creator.channel_id()
    ));

    // 4. Web-of-Trust ranking prioritizes direct subscriptions (never penalized) > verified domain > unverified noise.
    let sub_with_label = compute_wot_discover_score(WotScoreInput {
        is_self: false,
        is_subscribed: true,
        has_verified_domain: false,
        active_peer_count: 1,
        has_advisory_label: true, // direct subscription MUST bypass advisory penalty
        published_at: 1_765_000_000,
    });
    let verified_unsub = compute_wot_discover_score(WotScoreInput {
        is_self: false,
        is_subscribed: false,
        has_verified_domain: true,
        active_peer_count: 2,
        has_advisory_label: false,
        published_at: 1_765_000_000,
    });
    let flagged_unsub = compute_wot_discover_score(WotScoreInput {
        is_self: false,
        is_subscribed: false,
        has_verified_domain: false,
        active_peer_count: 0,
        has_advisory_label: true,
        published_at: 1_765_000_000,
    });
    assert!(sub_with_label > verified_unsub);
    assert!(verified_unsub > flagged_unsub);
}

#[test]
fn device_subkey_grant_signs_revokes_and_pairing_sas_is_deterministic() {
    use localpeer_proto::{
        DeviceSubKeyGrant, DeviceSubKeyRole, compute_pairing_sas_digits, derive_sync_bundle_key,
        is_device_grant_active,
    };

    let root = test_identity(0x81);
    let laptop = test_identity(0x82);
    let fake_signer = test_identity(0x83);

    // 1. Active grant passes verification; forged signer or revoked grant fails.
    let active_grant = DeviceSubKeyGrant {
        root_channel: root.channel_id(),
        device_key: laptop.channel_id(),
        device_name: "MacBook Pro".to_string(),
        role: DeviceSubKeyRole::ViewerSync,
        issued_at: 1_765_000_000,
        expires_at: 1_796_536_000,
        revoked: false,
        seq: 1,
    };
    let env_ok = SignedEnvelope::sign(&root, 1_765_000_000, active_grant.clone()).unwrap();
    assert!(is_device_grant_active(&env_ok, 1_765_000_010));
    assert!(!is_device_grant_active(&env_ok, 1_800_000_000)); // expired

    let env_forged = SignedEnvelope::sign(&fake_signer, 1_765_000_000, active_grant).unwrap();
    assert!(!is_device_grant_active(&env_forged, 1_765_000_010));

    let revoked_grant = DeviceSubKeyGrant {
        root_channel: root.channel_id(),
        device_key: laptop.channel_id(),
        device_name: "MacBook Pro".to_string(),
        role: DeviceSubKeyRole::ViewerSync,
        issued_at: 1_765_000_100,
        expires_at: 1_796_536_000,
        revoked: true,
        seq: 2,
    };
    let env_revoked = SignedEnvelope::sign(&root, 1_765_000_100, revoked_grant).unwrap();
    assert!(!is_device_grant_active(&env_revoked, 1_765_000_110));

    // 2. `.lpsync` KDF and 4-digit visual SAS code are deterministic & sensitive to inputs.
    let salt = [0x44u8; 16];
    let k1 = derive_sync_bundle_key(&salt, "correct-horse");
    let k2 = derive_sync_bundle_key(&salt, "correct-horse");
    let k3 = derive_sync_bundle_key(&salt, "wrong-horse");
    assert_eq!(k1, k2);
    assert_ne!(k1, k3);

    let blob_hash = BlobHash::of_bytes(b"encrypted-lpsync-bytes");
    let secret = [0x77u8; 32];
    let sas_a = compute_pairing_sas_digits(&root.channel_id(), blob_hash.as_bytes(), &secret);
    let sas_b = compute_pairing_sas_digits(&root.channel_id(), blob_hash.as_bytes(), &secret);
    assert_eq!(sas_a, sas_b);
    assert_eq!(sas_a.len(), 4);
    assert!(sas_a.chars().all(|c| c.is_ascii_digit()));
}

#[test]
fn curated_link_canonicalization_and_wot_search_scoring() {
    use localpeer_proto::{
        CuratedLinkEntry, SearchPackManifest, WotTrustTier, canonicalize_curated_url,
        curated_link_id, score_curated_link, wot_trust_weight,
    };

    // 1. Canonical URL validation rejects dangerous schemes and strips fragments / trailing slash.
    assert!(canonicalize_curated_url("javascript:alert(1)").is_err());
    assert!(canonicalize_curated_url("file:///etc/passwd").is_err());
    let u1 = canonicalize_curated_url("https://docs.rs/iroh/latest/iroh/#overview").unwrap();
    let u2 = canonicalize_curated_url("https://docs.rs/iroh/latest/iroh/").unwrap();
    assert_eq!(u1, u2);
    assert_eq!(curated_link_id(&u1), curated_link_id(&u2));

    // 2. Web-of-Trust scoring blocks Unknown SEO spam by default (weight 0.0 -> None).
    assert_eq!(wot_trust_weight(WotTrustTier::Unknown), 0.0);
    assert!(score_curated_link(99.0, WotTrustTier::Unknown, false).is_none());
    assert!(score_curated_link(99.0, WotTrustTier::Unknown, true).is_some());
    assert!(
        score_curated_link(1.0, WotTrustTier::DirectSubscription, false).unwrap()
            > score_curated_link(1.0, WotTrustTier::TwoHopEndorsed { endorser_count: 2 }, false)
                .unwrap()
    );

    // 3. CuratedLinkEntry and SearchPackManifest sign & verify cleanly.
    let curator = test_identity(0x88);
    let link = CuratedLinkEntry {
        link_id: curated_link_id(&u1),
        url: u1,
        title: "Iroh 1.5 Official Rust Docs".to_string(),
        snippet: "Direct QUIC P2P networking in Rust".to_string(),
        tags: vec!["rust".to_string(), "p2p".to_string()],
        endorsed: true,
        seq: 1,
    };
    let link_env = SignedEnvelope::sign(&curator, 1_765_000_000, link).unwrap();
    link_env.verify().unwrap();

    let pack = SearchPackManifest {
        pack_slug: "rust-docs-2026".to_string(),
        title: "Rust Offline Docs".to_string(),
        description: "Compiled tantivy shard".to_string(),
        topics: vec!["rust".to_string()],
        doc_count: 100,
        archive_blob: BlobHash::of_bytes(b"synthetic-zip"),
        byte_len: 13,
        published_at: 1_765_000_000,
        source_license: "MIT OR Apache-2.0".to_string(),
    };
    let pack_env = SignedEnvelope::sign(&curator, 1_765_000_000, pack).unwrap();
    pack_env.verify().unwrap();
}

#[test]
fn unlinkable_view_receipt_deduplicates_same_video_and_hides_identity_across_videos() {
    use localpeer_proto::{
        ViewReceipt, compute_pow, derive_unlinkable_view_identity,
        direct_stream_view_threshold_bytes, qualifies_for_view_receipt, verify_pow,
    };

    let creator = test_identity(0x91);
    let viewer = test_identity(0x92);
    let viewer_seed = viewer.to_seed_bytes();

    // 1. Same (viewer, creator, slug) derives identical key for clean deduplication,
    //    NEVER matches viewer's real ChannelId, and is completely unlinkable across videos!
    let k_v1_a = derive_unlinkable_view_identity(&viewer_seed, &creator.channel_id(), "ep-1", 0);
    let k_v1_b = derive_unlinkable_view_identity(&viewer_seed, &creator.channel_id(), "ep-1", 0);
    let k_v2 = derive_unlinkable_view_identity(&viewer_seed, &creator.channel_id(), "ep-2", 0);
    assert_eq!(k_v1_a.channel_id(), k_v1_b.channel_id());
    assert_ne!(k_v1_a.channel_id(), viewer.channel_id());
    assert_ne!(k_v1_a.channel_id(), k_v2.channel_id());

    // 2. Thresholds: 30s for standard video, >= 50% (min 3s) for short clip, min(2 MiB, 20%) for P2P.
    assert!(!qualifies_for_view_receipt(29, Some(300_000)));
    assert!(qualifies_for_view_receipt(30, Some(300_000)));
    assert!(!qualifies_for_view_receipt(4, Some(20_000)));
    assert!(qualifies_for_view_receipt(10, Some(20_000)));
    assert_eq!(direct_stream_view_threshold_bytes(100 * 1024 * 1024), 2 * 1024 * 1024);
    assert_eq!(direct_stream_view_threshold_bytes(100_000), 20_000);

    // 3. ViewReceipt signs, verifies, and binds BLAKE3 micro-PoW cleanly.
    let mut receipt = ViewReceipt {
        creation_author: creator.channel_id(),
        creation_slug: "ep-1".to_string(),
        epoch_bucket: 0,
        watch_secs: 35,
        pow: None,
    };
    let binding = receipt.pow_binding_bytes(&k_v1_a.channel_id()).unwrap();
    let stamp = compute_pow(&binding, 10).unwrap();
    receipt.pow = Some(stamp);
    let env = SignedEnvelope::sign(&k_v1_a, 1_765_000_000, receipt).unwrap();
    env.verify().unwrap();
    verify_pow(
        &env.payload.pow_binding_bytes(&env.author).unwrap(),
        env.payload.pow.as_ref().unwrap(),
        10,
    )
    .unwrap();
}

#[test]
fn wave1_pow_binds_author_and_blocks_sybil_replay_across_keys() {
    use localpeer_proto::{CommentEntry, ReactionEntry, SubscribeEntry, compute_pow, verify_pow};

    let creator = test_identity(0xA1).channel_id();
    let alice = test_identity(0xA2).channel_id();
    let sybil = test_identity(0xA3).channel_id();

    let comment = CommentEntry {
        creation_author: creator,
        creation_slug: "ep-pow".to_string(),
        comment_id: BlobHash::of_bytes(b"c-sybil"),
        parent_id: None,
        body_md: "Legit comment".to_string(),
        timestamp_ref_ms: None,
        deleted: false,
        seq: 1,
        pow: None,
    };
    let c_bind_alice = comment.pow_binding_bytes(&alice).unwrap();
    let c_bind_sybil = comment.pow_binding_bytes(&sybil).unwrap();
    assert_ne!(c_bind_alice, c_bind_sybil);
    let c_stamp = compute_pow(&c_bind_alice, 12).unwrap();
    assert!(verify_pow(&c_bind_alice, &c_stamp, 12).is_ok());
    assert!(verify_pow(&c_bind_sybil, &c_stamp, 12).is_err());

    let reaction = ReactionEntry {
        creation_author: creator,
        creation_slug: "ep-pow".to_string(),
        vote: 1,
        seq: 1,
        pow: None,
    };
    let r_bind_alice = reaction.pow_binding_bytes(&alice).unwrap();
    let r_bind_sybil = reaction.pow_binding_bytes(&sybil).unwrap();
    assert_ne!(r_bind_alice, r_bind_sybil);
    let r_stamp = compute_pow(&r_bind_alice, 12).unwrap();
    assert!(verify_pow(&r_bind_sybil, &r_stamp, 12).is_err());

    let sub = SubscribeEntry {
        creator,
        active: true,
        seq: 1,
        pow: None,
    };
    let s_bind_alice = sub.pow_binding_bytes(&alice).unwrap();
    let s_bind_sybil = sub.pow_binding_bytes(&sybil).unwrap();
    assert_ne!(s_bind_alice, s_bind_sybil);
    let s_stamp = compute_pow(&s_bind_alice, 12).unwrap();
    assert!(verify_pow(&s_bind_sybil, &s_stamp, 12).is_err());
}

#[test]
fn wave1_crockford_tag_rejects_multibyte_utf8_and_curated_url_hardens_scheme_host() {
    use localpeer_proto::{canonicalize_curated_url, parse_handle};

    // Multi-byte UTF-8 string whose byte len is 4 (`š` is 2 bytes + `aa` = 4 bytes, 3 chars).
    assert!(parse_handle("@alice#šaa").is_err());

    // URL canonicalization lowercases scheme & host, strips `#fragment`, and rejects injection.
    assert_eq!(
        canonicalize_curated_url("HTTPS://Example.ORG/Path/Page#frag").unwrap(),
        "https://example.org/Path/Page"
    );
    assert!(canonicalize_curated_url("https://user:pass@example.org/").is_err());
    assert!(canonicalize_curated_url("https://example.org/a\"b").is_err());
    assert!(canonicalize_curated_url("https://example.org/a<b>c").is_err());
    assert!(canonicalize_curated_url("javascript:alert(1)").is_err());
}

#[test]
fn badbits_opaque_deny_hashes_and_class1a_search_deterrence_are_exact() {
    use localpeer_proto::{
        PerceptualHash, SafetyLabelEntry, SafetyLabelKind, SafetyLabelList, SafetyLabelTarget,
        class1a_deterrence_helplines, is_prohibited_class1a_search_query,
        official_illegal_content_hotlines, opaque_deny_hash_blob, opaque_deny_hash_channel,
        opaque_deny_hash_phash,
    };

    // 1. BadBits double-hashing is deterministic, domain-separated, and never leaks raw bytes.
    let raw_bytes = [0x42u8; 32];
    let blob = BlobHash::from_bytes(raw_bytes);
    let channel = ChannelId::from_bytes(raw_bytes);
    let phash = PerceptualHash::from_bytes([0x42u8; 16]);

    let ob1 = opaque_deny_hash_blob(&blob);
    let ob2 = opaque_deny_hash_blob(&blob);
    let oc = opaque_deny_hash_channel(&channel);
    let op = opaque_deny_hash_phash(&phash);

    assert_eq!(ob1, ob2);
    assert_ne!(ob1, blob, "opaque hash must never equal raw BlobHash");
    assert_ne!(
        ob1, oc,
        "domain separation must distinguish OpaqueBlob from OpaqueChannel even for identical 32-byte inputs"
    );

    // 2. Signed SafetyLabelList containing opaque BadBits targets round-trips & verifies via CBOR.
    let steward = test_identity(0x95);
    let list = SafetyLabelList {
        list_name: "Opaque Illegal-Content Deny Feed".to_string(),
        description: "BadBits double-hashed refusal feed".to_string(),
        entries: vec![
            SafetyLabelEntry {
                target: SafetyLabelTarget::OpaqueBlob(ob1),
                kind: SafetyLabelKind::RefusedContent,
                reason: "Statutory Class 1A hash".to_string(),
            },
            SafetyLabelEntry {
                target: SafetyLabelTarget::OpaqueChannel(oc),
                kind: SafetyLabelKind::RefusedContent,
                reason: "Repeated illegal distribution key".to_string(),
            },
            SafetyLabelEntry {
                target: SafetyLabelTarget::OpaquePerceptualHash(op),
                kind: SafetyLabelKind::RefusedContent,
                reason: "Opaque frame dHash".to_string(),
            },
        ],
        seq: 7,
    };
    let signed = SignedEnvelope::sign(&steward, 1_770_000_000, list).expect("sign opaque list");
    signed.verify().expect("verify opaque list");
    let cbor_bytes = localpeer_proto::canonical_cbor_bytes(&signed).expect("canonical cbor");
    let raw_blob_slice = blob.as_bytes().as_slice();
    assert!(
        !cbor_bytes
            .windows(raw_blob_slice.len())
            .any(|w| w == raw_blob_slice),
        "serialized opaque SafetyLabelList MUST NEVER expose the raw 32-byte illegal BlobHash on the wire"
    );

    // 3. Class 1A search deterrence blocks explicit CSAM terms with zero false positives on tech/family queries.
    for blocked in [
        "child porn",
        "Child Pornography download",
        "pthc videos",
        "kiddie-porn",
        "child sexual abuse",
        "hurtcore",
    ] {
        assert!(
            is_prohibited_class1a_search_query(blocked),
            "expected Class 1A search block for `{blocked}`"
        );
    }
    for clean in [
        "rust child process spawn",
        "linux cp command tutorial",
        "kid friendly indie game",
        "gta 6 trailer breakdown",
        "localpeer p2p architecture",
    ] {
        assert!(
            !is_prohibited_class1a_search_query(clean),
            "must NEVER false-positive on normal query `{clean}`"
        );
    }

    // 4. Statutory hotlines include Australia eSafety, ACCCE, NCMEC, and IWF.
    let hotlines = official_illegal_content_hotlines();
    assert!(hotlines.iter().any(|h| h.url.contains("esafety.gov.au")));
    assert!(hotlines.iter().any(|h| h.url.contains("accce.gov.au")));
    assert!(hotlines.iter().any(|h| h.url.contains("cybertip.org")));
    assert!(hotlines.iter().any(|h| h.url.contains("iwf.org.uk")));
    assert!(!class1a_deterrence_helplines().is_empty());
}

#[test]
fn dispute_notice_pow_binds_author_and_target_creator_and_keeps_legacy_cbor_compat() {
    let creator = SigningIdentity::from_seed([0x61; 32]);
    let claimant = SigningIdentity::from_seed([0x62; 32]);

    let mut dispute_pow = DisputeNotice {
        target_blob: BlobHash::of_bytes(b"disputed-video-blob"),
        target_slug: "claimed-upload".to_string(),
        claimant_name: "Rights Holder".to_string(),
        claimant_contact: "mailto:claims@example.org".to_string(),
        claim_summary: "Contains original music stem without permission".to_string(),
        evidence_url: Some("https://example.org/proof".to_string()),
        target_creator: Some(creator.channel_id()),
        pow: None,
    };
    let binding = dispute_pow.pow_binding_bytes(&claimant.channel_id()).unwrap();
    let stamp = compute_pow(&binding, 8).unwrap();
    assert!(verify_pow(&binding, &stamp, 8).is_ok());

    // PoW must bind both signer author and target_creator (replay across keys/targets fails).
    let wrong_author_binding = dispute_pow.pow_binding_bytes(&creator.channel_id()).unwrap();
    assert_ne!(binding, wrong_author_binding);
    let mut swapped_target = dispute_pow.clone();
    swapped_target.target_creator = Some(claimant.channel_id());
    let wrong_target_binding = swapped_target
        .pow_binding_bytes(&claimant.channel_id())
        .unwrap();
    assert_ne!(binding, wrong_target_binding);

    dispute_pow.pow = Some(stamp);
    let signed_dispute = SignedEnvelope::sign(&claimant, 16, dispute_pow).unwrap();
    assert!(signed_dispute.verify().is_ok());

    // Legacy CBOR wire compatibility: `None` optional fields round-trip cleanly.
    let legacy_dispute = DisputeNotice {
        target_blob: BlobHash::of_bytes(b"legacy-blob"),
        target_slug: "legacy".to_string(),
        claimant_name: "Legacy".to_string(),
        claimant_contact: "mailto:legacy@example.org".to_string(),
        claim_summary: "Legacy notice".to_string(),
        evidence_url: None,
        target_creator: None,
        pow: None,
    };
    let legacy_cbor = canonical_cbor_bytes(&legacy_dispute).unwrap();
    let decoded_legacy: DisputeNotice = ciborium::from_reader(legacy_cbor.as_slice()).unwrap();
    assert_eq!(decoded_legacy, legacy_dispute);
    assert_eq!(decoded_legacy.target_creator, None);
    assert_eq!(decoded_legacy.pow, None);
}
