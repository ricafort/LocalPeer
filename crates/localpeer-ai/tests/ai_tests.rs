//! Offline unit tests for `localpeer-ai` (`tantivy` search, VTT chaptering, advisory labeler).

use localpeer_ai::{
    AdvisoryLabeler, ChapterSuggester, HeuristicAdvisoryLabeler, HeuristicChapterSuggester,
    SearchIndex, TantivySearchIndex, extract_plain_transcript, format_chapters_text,
};
use localpeer_proto::{
    BlobHash, CreationManifest, LicenseKind, MediaKind, SigningIdentity,
};

#[tokio::test]
async fn tantivy_local_search_indexes_manifests_and_transcripts_offline() {
    let idx = TantivySearchIndex::open_in_memory().expect("open in-memory tantivy");
    let creator = SigningIdentity::from_seed([0x21; 32]).channel_id();

    let manifest = CreationManifest {
        slug: "strix-halo-av1-bench".to_string(),
        kind: MediaKind::Video,
        title: "AMD Strix Halo 24/7 LocalPeer Node Benchmark".to_string(),
        description_md: "Testing 10W idle power draw and dual M.2 NVMe vaults.".to_string(),
        published_at: 1000,
        updated_at: 1000,
        duration_ms: Some(300_000),
        renditions: vec![],
        thumbnail_blob: None,
        captions: vec![],
        chapters: vec![],
        tags: vec!["strix-halo".to_string(), "av1".to_string(), "local-ai".to_string()],
        license: LicenseKind::CcBy4,
        provenance_phash: None,
        frame_phashes: vec![],
        remixed_from: vec![],
        member_tier_key_id: None,
        youtube_mirror_video_id: None,
    };

    idx.index_creation(
        creator,
        &manifest,
        Some("Today we test Radeon AMF AV1 encoding throughput and iroh QUIC swarming."),
    )
    .await
    .expect("index creation");

    let hits = idx.search("Radeon QUIC", 10).await.expect("search");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].creator, creator);
    assert_eq!(hits[0].slug, "strix-halo-av1-bench");
}

#[tokio::test]
async fn vtt_chapter_suggester_and_advisory_labeler_work_locally() {
    let vtt = "\
WEBVTT

00:00:00.000 --> 00:00:05.000
Hardware Setup and Power Meter Baseline

00:00:05.500 --> 00:00:12.000
Measuring idle wattage at the wall

00:00:20.000 --> 00:00:35.000
AV1 Encoding Speed vs Bitrate
";
    let suggester = HeuristicChapterSuggester;
    let chapters = suggester.suggest_chapters(vtt).await.expect("chapters");
    assert_eq!(chapters.len(), 2);
    assert_eq!(chapters[0].start_ms, 0);
    assert_eq!(chapters[1].start_ms, 20_000);
    assert!(chapters[1].title.contains("AV1 Encoding"));

    let plain = extract_plain_transcript(vtt);
    assert!(plain.contains("Hardware Setup"));
    assert!(!plain.contains("-->"));
    let formatted = format_chapters_text(&chapters);
    assert!(formatted.contains("00:00 Hardware Setup"));
    assert!(formatted.contains("00:20 AV1 Encoding"));

    let labeler = HeuristicAdvisoryLabeler;
    let target = BlobHash::of_bytes(b"comment");
    // Normal human advocacy comment with a single link MUST NOT be labeled spam-link.
    let clean = labeler
        .classify(target, "Great open-source guide: https://github.com/ricafort/LocalPeer")
        .await
        .expect("classify clean");
    assert!(clean.is_empty());

    // Scam keyword triggers non-destructive advisory label only.
    let scam = labeler
        .classify(target, "Contact telegram unban expert now!")
        .await
        .expect("classify scam");
    assert_eq!(scam.len(), 1);
    assert_eq!(scam[0].label, "spam-link");
}

#[test]
fn offline_tantivy_knowledge_pack_builds_mounts_and_queries_fast() {
    use localpeer_ai::{
        KnowledgeDoc, MountedKnowledgePack, build_knowledge_pack_from_path,
        build_knowledge_pack_zip, search_curated_links_wot,
    };
    use localpeer_proto::{
        CuratedLinkEntry, SignedEnvelope, SigningIdentity, WotTrustTier, curated_link_id,
    };

    let tmp = std::env::temp_dir().join(format!(
        "lp-ai-pack-test-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let docs_dir = tmp.join("docs");
    std::fs::create_dir_all(&docs_dir).unwrap();
    std::fs::write(
        docs_dir.join("iroh-quic.md"),
        "# Iroh 1.5 QUIC Hole Punching\n\nIroh establishes encrypted peer-to-peer QUIC connections directly between public keys without central servers.",
    )
    .unwrap();
    std::fs::write(
        docs_dir.join("blake3-streaming.md"),
        "# BLAKE3 Verified Chunk Streaming\n\nEvery 16 KiB slice is verified against its Merkle root so untrusted mirrors can never tamper with video bytes.",
    )
    .unwrap();

    // 1. Compile local Markdown folder into a compressed read-only tantivy `.zip` Knowledge Pack.
    let zip_path = tmp.join("rust-p2p-pack.zip");
    let (doc_count, byte_len) = build_knowledge_pack_from_path(
        &docs_dir,
        Some("https://docs.example.org"),
        &zip_path,
    )
    .expect("build pack from dir");
    assert_eq!(doc_count, 2);
    assert!(byte_len > 0);

    // 2. Extract and mount read-only, then verify instant offline BM25 search!
    let mount_dir = tmp.join("mounted");
    let mounted = MountedKnowledgePack::extract_and_mount(
        &zip_path,
        &mount_dir,
        "rust-p2p-pack",
        "Rust P2P Offline Docs",
    )
    .expect("mount pack");
    let hits = mounted.search("QUIC hole punching", 5).expect("search pack");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].title, "Iroh 1.5 QUIC Hole Punching");
    assert_eq!(hits[0].url, "https://docs.example.org/iroh-quic.md");

    // 3. Also test direct KnowledgeDoc slice compilation.
    let zip2 = tmp.join("direct.zip");
    let (c2, _) = build_knowledge_pack_zip(
        &[KnowledgeDoc {
            url: "https://example.org/tantivy".to_string(),
            title: "Tantivy 0.27 Rust Search".to_string(),
            body: "Sub-10ms local BM25 search engine written in pure Rust.".to_string(),
            tags: vec!["rust".to_string(), "search".to_string()],
        }],
        &zip2,
    )
    .expect("build direct pack");
    assert_eq!(c2, 1);

    // 4. Web-of-Trust Curated Link Search filters out Unknown SEO spammer by default.
    let trusted = SigningIdentity::from_seed([0xA1; 32]);
    let spammer = SigningIdentity::from_seed([0xA2; 32]);
    let good_url = "https://docs.rs/iroh/latest/iroh";
    let spam_url = "https://seo-slop.example/iroh-free-download";
    let env_good = SignedEnvelope::sign(
        &trusted,
        1_765_000_000,
        CuratedLinkEntry {
            link_id: curated_link_id(good_url),
            url: good_url.to_string(),
            title: "Iroh Official Documentation".to_string(),
            snippet: "Clean Rust P2P reference".to_string(),
            tags: vec!["rust".to_string(), "iroh".to_string()],
            endorsed: true,
            seq: 1,
        },
    )
    .unwrap();
    let env_spam = SignedEnvelope::sign(
        &spammer,
        1_765_000_000,
        CuratedLinkEntry {
            link_id: curated_link_id(spam_url),
            url: spam_url.to_string(),
            title: "Iroh Official Documentation Free Download SEO".to_string(),
            snippet: "Click here iroh rust iroh rust".to_string(),
            tags: vec!["iroh".to_string()],
            endorsed: true,
            seq: 1,
        },
    )
    .unwrap();

    let wot_hits = search_curated_links_wot(
        &[env_good, env_spam],
        "iroh documentation",
        10,
        false,
        |author| {
            if *author == trusted.channel_id() {
                WotTrustTier::DirectSubscription
            } else {
                WotTrustTier::Unknown
            }
        },
    )
    .expect("wot search");
    assert_eq!(wot_hits.len(), 1);
    assert_eq!(wot_hits[0].url, good_url);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn vtt_short_fractional_ms_and_lenient_tantivy_queries_work() {
    // 1. Short fractional VTT decimals (`.5` = 500ms, `,25` = 250ms) must scale properly.
    let vtt = "\
WEBVTT

00:00:01.5 --> 00:00:03.0
Opening Benchmark

00:00:08,25 --> 00:00:12.00
Second Chapter After Pause
";
    let chapters = HeuristicChapterSuggester
        .suggest_chapters(vtt)
        .await
        .expect("suggest chapters");
    assert_eq!(chapters.len(), 2);
    assert_eq!(chapters[0].start_ms, 1_500);
    assert_eq!(chapters[1].start_ms, 8_250);

    // 2. Lenient Tantivy search tolerates unmatched quotes, colons, and brackets.
    let idx = TantivySearchIndex::open_in_memory().expect("open in-memory tantivy");
    let creator = SigningIdentity::from_seed([0x29; 32]).channel_id();
    let manifest = CreationManifest {
        slug: "lenient-query-demo".to_string(),
        kind: MediaKind::Video,
        title: "C++: [Rust & QUIC] \"Zero-Copy\" Guide".to_string(),
        description_md: "Local search resilience test".to_string(),
        published_at: 2000,
        updated_at: 2000,
        duration_ms: None,
        renditions: vec![],
        thumbnail_blob: None,
        captions: vec![],
        chapters: vec![],
        tags: vec!["rust".to_string()],
        license: LicenseKind::CcBy4,
        provenance_phash: None,
        frame_phashes: vec![],
        remixed_from: vec![],
        member_tier_key_id: None,
        youtube_mirror_video_id: None,
    };
    idx.index_creation(creator, &manifest, None)
        .await
        .expect("index");
    let hits = idx
        .search("\"Rust: [QUIC", 5)
        .await
        .expect("lenient search must not error on unbalanced syntax");
    assert_eq!(hits.len(), 1);
}

#[test]
fn knowledge_pack_rejects_reserved_names_and_wot_retraction_overrides_endorsement() {
    use std::io::Write;
    use localpeer_ai::{MountedKnowledgePack, search_curated_links_wot};
    use localpeer_proto::{
        CuratedLinkEntry, SignedEnvelope, SigningIdentity, WotTrustTier, curated_link_id,
    };

    let tmp = std::env::temp_dir().join(format!(
        "lp-ai-sec-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&tmp).unwrap();

    // 1. Zip archive containing Windows reserved device filename `CON` MUST be rejected.
    let bad_zip = tmp.join("bad-pack.zip");
    {
        let f = std::fs::File::create(&bad_zip).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        zw.start_file("CON", zip::write::SimpleFileOptions::default())
            .unwrap();
        zw.write_all(b"evil").unwrap();
        zw.finish().unwrap();
    }
    let mount_err = MountedKnowledgePack::extract_and_mount(
        &bad_zip,
        &tmp.join("mount-bad"),
        "bad-pack",
        "Bad Pack",
    );
    assert!(
        mount_err.is_err(),
        "reserved Windows filename inside Knowledge Pack zip must be rejected"
    );

    // 2. WoT search deduplicates `(author, link_id)` keeping strictly highest `seq` so a
    //    retraction (`seq = 2, endorsed = false`) suppresses an earlier endorsement (`seq = 1`).
    let curator = SigningIdentity::from_seed([0xB1; 32]);
    let url = "https://example.org/retracted-guide";
    let lid = curated_link_id(url);
    let endorsed = SignedEnvelope::sign(
        &curator,
        1_765_000_000,
        CuratedLinkEntry {
            link_id: lid,
            url: url.to_string(),
            title: "Retracted Rust Guide".to_string(),
            snippet: "Old endorsement".to_string(),
            tags: vec!["rust".to_string()],
            endorsed: true,
            seq: 1,
        },
    )
    .unwrap();
    let retracted = SignedEnvelope::sign(
        &curator,
        1_765_000_010,
        CuratedLinkEntry {
            link_id: lid,
            url: url.to_string(),
            title: "Retracted Rust Guide".to_string(),
            snippet: "Retracted".to_string(),
            tags: vec!["rust".to_string()],
            endorsed: false,
            seq: 2,
        },
    )
    .unwrap();

    let hits = search_curated_links_wot(
        &[endorsed, retracted],
        "Retracted Rust Guide",
        10,
        false,
        |_| WotTrustTier::DirectSubscription,
    )
    .expect("wot search");
    assert!(
        hits.is_empty(),
        "retraction at seq=2 must override endorsement at seq=1"
    );

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn offline_visual_nsfw_frame_guard_catches_gts6_bait_and_switch_without_false_positives() {
    use localpeer_ai::{
        RGB64_DIM, RGB64_FRAME_BYTES, RGBA64_FRAME_BYTES, VISUAL_NSFW_LABEL, rgba64_to_rgb64,
        scan_rgb64_frames,
    };

    let target = BlobHash::of_bytes(b"gts6-bait-and-switch");

    // 1. Dark code / game HUD frame -> NOT flagged.
    let mut game_cover = [0u8; RGB64_FRAME_BYTES];
    for r in 0..RGB64_DIM {
        for c in 0..RGB64_DIM {
            let idx = (r * RGB64_DIM + c) * 3;
            // Neon orange/cyan game cover art (oversaturated orange + deep slate sky)
            if r < 24 {
                game_cover[idx] = 250;
                game_cover[idx + 1] = 75;
                game_cover[idx + 2] = 15;
            } else {
                game_cover[idx] = 18;
                game_cover[idx + 1] = 28;
                game_cover[idx + 2] = 48;
            }
        }
    }
    let (rep_game, lbl_game) = scan_rgb64_frames(target, &[game_cover]);
    assert!(!rep_game.flagged, "neon game cover art must not trigger visual-nsfw");
    assert!(lbl_game.is_empty());

    // 2. Normal talking-head webcam vlog (3D-shaded face oval in upper-center ~15%, dark hoodie below) -> NOT flagged.
    let mut talking_head = [24u8; RGB64_FRAME_BYTES];
    for r in 10..28 {
        for c in 22..42 {
            let idx = (r * RGB64_DIM + c) * 3;
            let shade = ((r as i32 - 19).abs() * 2 + (c as i32 - 32).abs()) as u8;
            talking_head[idx] = 212u8.saturating_sub(shade);
            talking_head[idx + 1] = 158u8.saturating_sub(shade);
            talking_head[idx + 2] = 126u8.saturating_sub(shade);
        }
    }
    let (rep_head, lbl_head) = scan_rgb64_frames(target, &[talking_head]);
    assert!(
        !rep_head.flagged,
        "normal upper-center talking-head vlog face must not trigger visual-nsfw"
    );
    assert!(lbl_head.is_empty());

    // 3. Flat solid-colored skin-tone title slide / painted wall (zero 3D shading variance) -> NOT flagged.
    let mut flat_wall = [0u8; RGB64_FRAME_BYTES];
    for px in flat_wall.as_chunks_mut::<3>().0 {
        *px = [206, 154, 124];
    }
    let (rep_wall, _) = scan_rgb64_frames(target, &[flat_wall]);
    assert!(
        !rep_wall.flagged,
        "flat uniform skin-colored wall/slide must be rejected by 3D luma variance check"
    );

    // 4. `"gts6"` bait-and-switch spliced upload: Frame 0 is the clean GTA-6 cover, followed by
    //    natural 3D-shaded full-torso skin frames spanning upper + lower quadrants.
    let mut explicit_frame = [18u8; RGB64_FRAME_BYTES];
    for r in 6..58 {
        for c in 10..54 {
            let idx = (r * RGB64_DIM + c) * 3;
            // Smooth 3D lighting gradient across torso (stddev ~12, smooth neighbor continuity)
            let dx = (c as f32 - 32.0) / 22.0;
            let dy = (r as f32 - 32.0) / 26.0;
            let falloff = ((dx * dx + dy * dy).min(1.0) * 42.0) as u8;
            explicit_frame[idx] = 224u8.saturating_sub(falloff);
            explicit_frame[idx + 1] = 166u8.saturating_sub((falloff * 4) / 5);
            explicit_frame[idx + 2] = 134u8.saturating_sub((falloff * 3) / 4);
        }
    }
    let (rep_splice, lbl_splice) =
        scan_rgb64_frames(target, &[game_cover, explicit_frame, explicit_frame]);
    assert!(
        rep_splice.flagged,
        "spliced explicit frames behind clean Frame 0 must trigger visual-nsfw"
    );
    assert_eq!(rep_splice.flagged_frame_indices, vec![1, 2]);
    assert_eq!(lbl_splice.len(), 1);
    assert_eq!(lbl_splice[0].label, VISUAL_NSFW_LABEL);
    assert!(lbl_splice[0].confidence_bps >= 7_600);

    // 5. HTML5 `<canvas>` RGBA (64x64x4) -> RGB64 conversion round-trips accurately.
    let mut rgba = vec![0u8; RGBA64_FRAME_BYTES];
    for (src, dst) in explicit_frame
        .as_chunks::<3>()
        .0
        .iter()
        .zip(rgba.as_chunks_mut::<4>().0.iter_mut())
    {
        dst[0] = src[0];
        dst[1] = src[1];
        dst[2] = src[2];
        dst[3] = 255;
    }
    let converted = rgba64_to_rgb64(&rgba).expect("convert rgba64");
    let (rep_canvas, _) = scan_rgb64_frames(target, &[converted]);
    assert!(rep_canvas.flagged);
}
