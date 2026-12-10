//! 100% offline integration tests for `localpeer-bridge` + `mock-youtube`.
//! Zero outbound internet requests or Google credentials are used.

use std::fs::File;
use std::io::Write;

use localpeer_bridge::{
    ResumableUploadClient, RssPoller, SubscriptionImporter, SyndicationRequest, SyndicationTarget,
    TakeoutImporter, UnauthenticatedAtomPoller, UniversalSubscriptionImporter, ZipTakeoutImporter,
    extract_lifeboat_handle,
};
use mock_youtube::{MockFeedEntry, MockYouTubeConfig, MockYouTubeServer};
use tempfile::TempDir;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

#[tokio::test]
async fn offline_takeout_zip_import_extracts_videos_playlists_and_subscriptions() {
    let dir = TempDir::new().expect("tempdir");
    let zip_path = dir.path().join("takeout-synthetic.zip");
    let out_dir = dir.path().join("vault-stage");

    // Build a synthetic Google Takeout `.zip` matching Google's exact folder specification.
    {
        let f = File::create(&zip_path).expect("create zip");
        let mut zip = ZipWriter::new(f);
        let opts = SimpleFileOptions::default();

        zip.start_file(
            "Takeout/YouTube and YouTube Music/videos/rtx-benchmark.mp4",
            opts,
        )
        .unwrap();
        zip.write_all(b"synthetic-mp4-video-payload-bytes").unwrap();

        zip.start_file(
            "Takeout/YouTube and YouTube Music/playlists/playlists.json",
            opts,
        )
        .unwrap();
        zip.write_all(br#"[{"title":"Local AI Benchmarks"}]"#)
            .unwrap();

        zip.start_file(
            "Takeout/YouTube and YouTube Music/subscriptions/subscriptions.csv",
            opts,
        )
        .unwrap();
        zip.write_all(
            b"Channel Id,Channel Url,Channel Title\n\
              UC29czJJhZSwKqMWJceoVOiA,http://www.youtube.com/channel/UC29czJJhZSwKqMWJceoVOiA,RicafortLabs\n\
              UCaaaaaaaaaaaaaaaaaaaaaa,http://www.youtube.com/channel/UCaaaaaaaaaaaaaaaaaaaaaa,\"Open, Source AI\"\n",
        )
        .unwrap();

        // Include a zip-slip traversal entry that MUST be ignored safely.
        zip.start_file("../../evil.mp4", opts).unwrap();
        zip.write_all(b"should-never-extract").unwrap();

        zip.finish().unwrap();
    }

    let importer = ZipTakeoutImporter::new();
    let report = importer
        .import_takeout_zip(&zip_path, &out_dir)
        .await
        .expect("import takeout zip");

    assert_eq!(report.videos_imported, 1);
    assert_eq!(report.playlists_imported, 1);
    assert_eq!(report.subscriptions_imported, 2);
    assert!(out_dir.join("videos/rtx-benchmark.mp4").exists());
    assert!(!dir.path().join("evil.mp4").exists());
}

#[test]
fn universal_subscription_importer_handles_csv_newpipe_freetube_opml_and_lifeboat() {
    let importer = UniversalSubscriptionImporter::new();

    let csv = b"Channel Id,Channel Url,Channel Title\nUC111,https://youtube.com/channel/UC111,ChanOne\n";
    let from_csv = importer.import_subscriptions(csv).expect("csv");
    assert_eq!(from_csv.len(), 1);
    assert_eq!(from_csv[0].external_channel_id, "UC111");

    let newpipe = br#"{"subscriptions":[{"service_id":0,"url":"https://www.youtube.com/channel/UC222","name":"ChanTwo"}]}"#;
    let from_np = importer.import_subscriptions(newpipe).expect("newpipe");
    assert_eq!(from_np.len(), 1);
    assert_eq!(from_np[0].external_channel_id, "UC222");

    let freetube = br#"{"_id":"main","subscriptions":[{"id":"UC333","name":"ChanThree"}]}"#;
    let from_ft = importer.import_subscriptions(freetube).expect("freetube");
    assert_eq!(from_ft.len(), 1);
    assert_eq!(from_ft[0].external_channel_id, "UC333");

    let opml = br#"<opml version="1.1"><body><outline text="ChanFour" title="ChanFour" xmlUrl="https://www.youtube.com/feeds/videos.xml?channel_id=UC444"/></body></opml>"#;
    let from_opml = importer.import_subscriptions(opml).expect("opml");
    assert_eq!(from_opml.len(), 1);
    assert_eq!(from_opml[0].external_channel_id, "UC444");

    assert_eq!(
        extract_lifeboat_handle("Follow my sovereign backup at localpeer:@ricafortlabs#n1z0 for 4K AV1!"),
        Some("@ricafortlabs#n1z0".to_string())
    );
}

#[tokio::test]
async fn offline_mock_youtube_resumable_upload_and_atom_rss_poll() {
    let mut server = MockYouTubeServer::spawn(MockYouTubeConfig::default())
        .await
        .expect("spawn mock-youtube");

    server.add_feed_entries(
        "UC29czJJhZSwKqMWJceoVOiA",
        vec![MockFeedEntry {
            video_id: "abc12345678".to_string(),
            title: "LocalPeer Sovereign Benchmark & Demo".to_string(),
            published_rfc3339: "2026-11-27T04:00:00+00:00".to_string(),
        }],
    );

    // 1. Poll Atom XML RSS locally from 127.0.0.1.
    let poller = UnauthenticatedAtomPoller::new();
    let feed_url = format!(
        "{}/feeds/videos.xml?channel_id=UC29czJJhZSwKqMWJceoVOiA",
        server.base_url()
    );
    let items = poller.poll_atom_feed(&feed_url).await.expect("poll atom");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].video_id, "abc12345678");
    assert_eq!(items[0].title, "LocalPeer Sovereign Benchmark & Demo");

    // 2. Dual-publish via 2-step `uploadType=resumable` handshake against 127.0.0.1.
    let dir = TempDir::new().expect("tempdir");
    let media_path = dir.path().join("upload.mp4");
    let payload = vec![0x5Au8; 16_384];
    tokio::fs::write(&media_path, &payload).await.unwrap();

    let uploader = ResumableUploadClient::new("mock-youtube", server.base_url(), None);
    let receipt = uploader
        .upload_resumable(
            &media_path,
            &SyndicationRequest {
                title: "Dual-Published Video".to_string(),
                description: "Mirrored from LocalPeer Studio".to_string(),
                tags: vec!["localpeer".to_string()],
                mime_type: "video/mp4".to_string(),
                privacy_status: "public".to_string(),
            },
        )
        .await
        .expect("resumable upload");

    assert_eq!(receipt.status, "uploaded");
    let recorded = server.uploads();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].video_id, receipt.remote_id);
    assert_eq!(recorded[0].title, "Dual-Published Video");
    assert_eq!(recorded[0].bytes_received, 16_384);

    server.shutdown();
}


#[test]
fn nip71_and_blossom_exporter_generates_valid_event_template_offline() {
    use localpeer_bridge::{build_nip71_video_event, sha256_hex};
    use localpeer_proto::{
        BlobHash, CreationManifest, LicenseKind, MediaKind, MediaRendition, SigningIdentity,
    };

    let creator = SigningIdentity::from_seed([0x33; 32]).channel_id();
    let sample = b"LOCALPEER-BLOSSOM-TEST-VIDEO-BYTES";
    let sha = sha256_hex(sample);
    assert_eq!(sha.len(), 64);

    let manifest = CreationManifest {
        slug: "blossom-demo".to_string(),
        kind: MediaKind::Video,
        title: "Censorship-Resistant Blossom Export".to_string(),
        description_md: "Mirrored with BLAKE3 + SHA-256".to_string(),
        published_at: 1_764_300_000,
        updated_at: 1_764_300_000,
        duration_ms: Some(90_000),
        renditions: vec![MediaRendition {
            label: "original".to_string(),
            mime_type: "video/mp4".to_string(),
            blob: BlobHash::of_bytes(sample),
            byte_len: sample.len() as u64,
            width: None,
            height: None,
            bitrate_bps: None,
            sha256_mirror: None,
        }],
        thumbnail_blob: None,
        captions: vec![],
        chapters: vec![],
        tags: vec!["opensource".to_string(), "p2p".to_string()],
        license: LicenseKind::CcBy4,
        provenance_phash: None,
        frame_phashes: vec![],
        remixed_from: vec![],
        member_tier_key_id: None,
        youtube_mirror_video_id: None,
    };

    let ev = build_nip71_video_event(
        &creator,
        &manifest,
        Some(&sha),
        &[format!("https://blossom.example/{sha}.mp4")],
        "https://ricafort.github.io/LocalPeer/#watch/demo",
    );
    assert_eq!(ev.kind, 21);
    assert!(
        ev.tags
            .iter()
            .any(|t| t[0] == "imeta" && t.iter().any(|p| p == &format!("x {sha}")))
    );
    assert!(
        ev.tags
            .iter()
            .any(|t| t == &vec!["t".to_string(), "opensource".to_string()])
    );
}

#[tokio::test]
async fn offline_mastodon_announcer_posts_bearer_status_to_loopback_mock() {
    use localpeer_bridge::{MastodonAnnouncer, SocialAnnounceConfig, build_share_intents};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    // Bind an ephemeral 100% offline loopback mock Mastodon `/api/v1/statuses` server.
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind loopback");
    let addr = listener.local_addr().unwrap();

    let server_task = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept");
        let mut buf = vec![0u8; 8192];
        let n = stream.read(&mut buf).await.expect("read request");
        let req_raw = String::from_utf8_lossy(&buf[..n]).to_string();

        let body = r#"{"id":"113987654321","url":"https://mock.fediverse/@creator/113987654321"}"#;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(resp.as_bytes()).await.expect("write resp");
        req_raw
    });

    let cfg = SocialAnnounceConfig {
        mastodon_instance_url: format!("http://{addr}"),
        mastodon_access_token: "test-localpeer-token-xyz".to_string(),
        visibility: "unlisted".to_string(),
        public_base_url: "https://videos.example.org".to_string(),
        auto_announce_on_publish: false,
    };

    let intents = build_share_intents(
        "Why LocalPeer Works With Everyone",
        "https://videos.example.org/watch/works-with-everyone",
        &["opensource".to_string(), "p2p".to_string()],
    );
    assert!(intents.bluesky_url.contains("bsky.app/intent/compose"));

    let receipt = MastodonAnnouncer::new()
        .post_status(&cfg, &intents.text)
        .await
        .expect("post to loopback mock mastodon");
    assert_eq!(receipt.status_id, "113987654321");
    assert_eq!(
        receipt.status_url.as_deref(),
        Some("https://mock.fediverse/@creator/113987654321")
    );

    let captured = server_task.await.expect("server join");
    assert!(
        captured.starts_with("POST /api/v1/statuses HTTP/1.1"),
        "expected POST /api/v1/statuses, got: {captured}"
    );
    assert!(
        captured
            .to_ascii_lowercase()
            .contains("authorization: bearer test-localpeer-token-xyz"),
        "expected Bearer token header"
    );
    assert!(captured.contains("\"visibility\":\"unlisted\""));
    assert!(captured.contains("Why LocalPeer Works With Everyone"));
}

#[tokio::test]
async fn wave2_bridge_hardening_parsers_redaction_and_cross_origin_redirect_guard() {
    use localpeer_bridge::{
        MirrorUploadConfig, MirrorUploadMode, MirrorUploader, SocialAnnounceConfig, parse_atom_xml,
        parse_opml,
    };
    use localpeer_proto::BlobHash;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    // 1. XML entity unescaping must NOT double-decode `&amp;lt;` into `<`.
    let opml = r#"<opml version="1.1"><body><outline text="A &amp;lt; B" title="A &amp;lt; B" xmlUrl="https://www.youtube.com/feeds/videos.xml?channel_id=UC999"/></body></opml>"#;
    let subs = parse_opml(opml).expect("parse opml");
    assert_eq!(subs.len(), 1);
    assert_eq!(subs[0].title, "A &lt; B");

    // 2. Atom XML parser handles attributes on `<entry>`/`<title>`, single-quoted `href`, and CDATA.
    let atom = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom" xmlns:yt="http://www.youtube.com/xml/schemas/2015">
  <entry xml:lang="en">
    <yt:videoId>vid12345</yt:videoId>
    <yt:channelId>UCtest123</yt:channelId>
    <title type="text"><![CDATA[Rust & P2P <Zero Server>]]></title>
    <published>2026-12-01T12:00:00Z</published>
    <link rel='alternate' href='https://www.youtube.com/watch?v=vid12345'/>
  </entry>
</feed>"#;
    let parsed_atom = parse_atom_xml(atom).expect("parse atom");
    assert_eq!(parsed_atom.len(), 1);
    assert_eq!(parsed_atom[0].video_id, "vid12345");
    assert_eq!(parsed_atom[0].title, "Rust & P2P <Zero Server>");
    assert_eq!(
        parsed_atom[0].watch_url,
        "https://www.youtube.com/watch?v=vid12345"
    );

    // 3. Secret fields MUST be redacted in `Debug` output, and non-loopback `http://` rejected.
    let mirror_cfg = MirrorUploadConfig {
        enabled: true,
        mode: MirrorUploadMode::S3R2,
        endpoint_url: "http://example.org".to_string(),
        bucket: "b".to_string(),
        region: "auto".to_string(),
        public_base_url: "https://pub.example.org".to_string(),
        access_key_id: "AKIA_TEST".to_string(),
        secret_access_key: "SUPER_SECRET_R2_KEY".to_string(),
        auth_header: "Bearer TOP_SECRET_BLOSSOM".to_string(),
    };
    let dbg_mirror = format!("{mirror_cfg:?}");
    assert!(!dbg_mirror.contains("SUPER_SECRET_R2_KEY"));
    assert!(!dbg_mirror.contains("TOP_SECRET_BLOSSOM"));
    assert!(
        mirror_cfg.validate().is_err(),
        "non-loopback http:// endpoint with credentials must be rejected"
    );

    let social_cfg = SocialAnnounceConfig {
        mastodon_instance_url: "http://mastodon.example.org".to_string(),
        mastodon_access_token: "SUPER_SECRET_MASTODON_TOK".to_string(),
        visibility: "public".to_string(),
        public_base_url: String::new(),
        auto_announce_on_publish: false,
    };
    assert!(!format!("{social_cfg:?}").contains("SUPER_SECRET_MASTODON_TOK"));
    assert!(
        localpeer_bridge::MastodonAnnouncer::new()
            .post_status(&social_cfg, "test")
            .await
            .is_err(),
        "non-loopback http:// Mastodon instance with bearer token must be rejected before network IO"
    );

    // 4. `ResumableUploadClient` MUST reject a cross-origin `Location` header from Step 1.
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        if let Ok((mut s, _)) = listener.accept().await {
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf).await;
            let resp = "HTTP/1.1 200 OK\r\nLocation: https://attacker.invalid/steal-token\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = s.write_all(resp.as_bytes()).await;
        }
    });
    let dir = TempDir::new().unwrap();
    let fpath = dir.path().join("demo.mp4");
    tokio::fs::write(&fpath, b"demo-bytes").await.unwrap();
    let client = ResumableUploadClient::new(
        "test-cross-origin",
        format!("http://{addr}"),
        Some("SECRET_BEARER".to_string()),
    );
    assert!(!format!("{client:?}").contains("SECRET_BEARER"));
    let upload_res = client
        .upload_resumable(
            &fpath,
            &SyndicationRequest {
                title: "Test".to_string(),
                description: String::new(),
                tags: vec![],
                mime_type: "video/mp4".to_string(),
                privacy_status: "public".to_string(),
            },
        )
        .await;
    assert!(
        upload_res.is_err(),
        "cross-origin Location redirect must be rejected before transmitting bearer token"
    );

    // 5. `MirrorUploader::head_exists` MUST return `Err` on HTTP 403 (not silently `Ok(false)`).
    let l403 = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let a403 = l403.local_addr().unwrap();
    tokio::spawn(async move {
        if let Ok((mut s, _)) = l403.accept().await {
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf).await;
            let resp = "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = s.write_all(resp.as_bytes()).await;
        }
    });
    let head_cfg = MirrorUploadConfig {
        enabled: true,
        mode: MirrorUploadMode::S3R2,
        endpoint_url: format!("http://{a403}"),
        bucket: "test-bucket".to_string(),
        region: "auto".to_string(),
        public_base_url: format!("http://{a403}/test-bucket"),
        access_key_id: "K".to_string(),
        secret_access_key: "S".to_string(),
        auth_header: String::new(),
    };
    let head_res = MirrorUploader::new()
        .head_exists(&head_cfg, &BlobHash::of_bytes(b"hello"))
        .await;
    assert!(
        head_res.is_err(),
        "HTTP 403 on HEAD must return Err instead of Ok(false)"
    );
}
