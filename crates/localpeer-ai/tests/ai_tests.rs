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
