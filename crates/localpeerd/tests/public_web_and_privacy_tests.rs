//! 100% offline integration tests for Privacy Mode (`--relay-only` / `clear_ip_transports`)
//! and the optional read-only public web watch server (`localpeerd --public-web`).

use localpeer_node::{LocalPeerNode, NodeConfig, RelaySetting};
use localpeer_proto::{MediaKind, SigningIdentity};
use localpeerd::public_web::serve_public_web;
use localpeerd::{DaemonRpc, LocalDaemon, PublishRequest};
use tempfile::TempDir;

#[tokio::test]
async fn privacy_mode_relay_only_clears_ip_transports_and_rejects_disabled_relay() {
    // 1. Combining `relay_only: true` with `RelaySetting::Disabled` MUST fail fast cleanly.
    let dir_bad = TempDir::new().unwrap();
    let bad_res = LocalPeerNode::start(
        SigningIdentity::from_seed([0x41; 32]),
        NodeConfig {
            data_dir: dir_bad.path().to_path_buf(),
            relay: RelaySetting::Disabled,
            relay_only: true,
            enable_mdns: false,
            enable_mainline_dht: false,
            ..NodeConfig::default()
        },
    )
    .await;
    assert!(
        bad_res.is_err(),
        "relay_only privacy mode must reject RelaySetting::Disabled"
    );

    // 2. With a custom loopback relay URL + `relay_only: true`, iroh MUST clear all direct IP
    //    transports (`bound_sockets()` is empty) so home IP addresses are never advertised.
    let dir_ok = TempDir::new().unwrap();
    let node = LocalPeerNode::start(
        SigningIdentity::from_seed([0x42; 32]),
        NodeConfig {
            data_dir: dir_ok.path().to_path_buf(),
            relay: RelaySetting::Custom(vec!["http://127.0.0.1:3340".to_string()]),
            relay_only: true,
            enable_mdns: true, // must be ignored automatically when relay_only is true
            enable_mainline_dht: false,
            ..NodeConfig::default()
        },
    )
    .await
    .expect("start relay-only node");

    assert!(node.relay_only());
    assert!(
        node.bound_sockets().is_empty(),
        "relay_only privacy mode must clear all direct IPv4/IPv6 UDP sockets"
    );
    node.shutdown().await.unwrap();
}

#[tokio::test]
async fn public_web_serves_watch_page_opengraph_http206_rss_and_hides_member_blobs() {
    let dir = TempDir::new().unwrap();
    let daemon = LocalDaemon::start(
        "webcreator".to_string(),
        NodeConfig {
            data_dir: dir.path().to_path_buf(),
            relay: RelaySetting::Disabled,
            enable_mdns: false,
            enable_mainline_dht: false,
            unknown_key_pow_bits: 0,
            ..NodeConfig::default()
        },
    )
    .await
    .expect("start daemon");

    // Publish a public video and a separate members-only encrypted video.
    let pub_file = dir.path().join("public-demo.mp4");
    let pub_bytes = b"0123456789ABCDEF-PUBLIC-LOCALPEER-VIDEO";
    std::fs::write(&pub_file, pub_bytes).unwrap();
    let pub_env = daemon
        .publish(PublishRequest {
            file_path: pub_file,
            title: "Instant Web Watch Demo".to_string(),
            description_md: "Plays in Chrome and Safari without installing an app.".to_string(),
            kind: MediaKind::Video,
            slug: Some("instant-web-watch".to_string()),
        })
        .await
        .expect("publish public video");
    let pub_blob = pub_env.payload.renditions[0].blob.to_hex();

    let priv_file = dir.path().join("member-secret.mp4");
    std::fs::write(&priv_file, b"TOP-SECRET-SUPPORTER-BYTES").unwrap();
    let priv_env = daemon
        .node()
        .publish_member_only_media(
            &priv_file,
            None,
            None,
            "Supporters Only Secret".to_string(),
            "Encrypted XChaCha20-Poly1305 episode".to_string(),
            MediaKind::Video,
            vec!["vip".to_string()],
            None,
            vec![],
            "vip".to_string(),
        )
        .await
        .expect("publish member video");
    let priv_slug = priv_env.payload.slug.clone();
    let priv_blob = priv_env.payload.renditions[0].blob.to_hex();

    let (addr, web_handle) = serve_public_web(
        daemon.node(),
        "127.0.0.1:0".parse().unwrap(),
        Some("https://videos.example.org".to_string()),
    )
    .await
    .expect("serve public web");

    let base = format!("http://{addr}");
    let client = reqwest::Client::new();

    // 1. Channel home lists public video and hides members-only video.
    let home = client.get(format!("{base}/")).send().await.unwrap();
    assert_eq!(home.status(), reqwest::StatusCode::OK);
    let home_html = home.text().await.unwrap();
    assert!(home_html.contains("Instant Web Watch Demo"));
    assert!(!home_html.contains("Supporters Only Secret"));

    // 2. Watch page contains HTML5 <video>, OpenGraph tags, and localpeer:// P2P upgrade link.
    let watch = client
        .get(format!("{base}/watch/instant-web-watch"))
        .send()
        .await
        .unwrap();
    assert_eq!(watch.status(), reqwest::StatusCode::OK);
    let watch_html = watch.text().await.unwrap();
    assert!(watch_html.contains("<video controls playsinline"));
    assert!(watch_html.contains("property=\"og:title\" content=\"Instant Web Watch Demo\""));
    assert!(watch_html.contains("https://videos.example.org/watch/instant-web-watch"));
    assert!(watch_html.contains(&format!("localpeer://watch/{}/{pub_blob}", daemon.node().channel_id().to_hex())));

    // 2b. Optional `.html` suffix also resolves cleanly so static-export and `--public-web`
    //     share URLs (`{base}/watch/<slug>.html`) stay 100% interchangeable.
    let watch_html_ext = client
        .get(format!("{base}/watch/instant-web-watch.html"))
        .send()
        .await
        .unwrap();
    assert_eq!(watch_html_ext.status(), reqwest::StatusCode::OK);
    let watch_html_ext_body = watch_html_ext.text().await.unwrap();
    assert!(watch_html_ext_body.contains("Instant Web Watch Demo"));

    // 3. Members-only slug returns 404 on the public web mirror.
    let priv_watch = client
        .get(format!("{base}/watch/{priv_slug}"))
        .send()
        .await
        .unwrap();
    assert_eq!(priv_watch.status(), reqwest::StatusCode::NOT_FOUND);

    // 4. `/media/{pub_blob}` supports HTTP 206 Partial Content byte-range streaming.
    let media_resp = client
        .get(format!("{base}/media/{pub_blob}"))
        .header("Range", "bytes=0-9")
        .send()
        .await
        .unwrap();
    assert_eq!(media_resp.status(), reqwest::StatusCode::PARTIAL_CONTENT);
    assert_eq!(media_resp.bytes().await.unwrap().as_ref(), &pub_bytes[0..=9]);

    // 5. `/media/{priv_blob}` MUST return 404 (never leak encrypted/non-public vault blobs).
    let priv_media = client
        .get(format!("{base}/media/{priv_blob}"))
        .send()
        .await
        .unwrap();
    assert_eq!(priv_media.status(), reqwest::StatusCode::NOT_FOUND);

    // 6. `/rss.xml` serves a valid RSS 2.0 feed of public creations only.
    let rss = client.get(format!("{base}/rss.xml")).send().await.unwrap();
    assert_eq!(rss.status(), reqwest::StatusCode::OK);
    let rss_xml = rss.text().await.unwrap();
    assert!(rss_xml.contains("<rss version=\"2.0\">"));
    assert!(rss_xml.contains("<title>Instant Web Watch Demo</title>"));
    assert!(rss_xml.contains("https://videos.example.org/watch/instant-web-watch"));
    assert!(!rss_xml.contains("Supporters Only Secret"));

    // 7. Read-only Fediverse / PeerTube discovery bridge (`/.well-known/webfinger`,
    //    `/ap/actor.json`, `/ap/outbox.json`) serves public items and hides members-only videos.
    let wf = client
        .get(format!("{base}/.well-known/webfinger"))
        .send()
        .await
        .unwrap();
    assert_eq!(wf.status(), reqwest::StatusCode::OK);
    let wf_json: serde_json::Value = wf.json().await.unwrap();
    assert_eq!(wf_json["subject"], "acct:webcreator@videos.example.org");
    assert_eq!(
        wf_json["links"][0]["href"],
        "https://videos.example.org/ap/actor.json"
    );

    let actor = client
        .get(format!("{base}/ap/actor.json"))
        .send()
        .await
        .unwrap();
    assert_eq!(actor.status(), reqwest::StatusCode::OK);
    let actor_json: serde_json::Value = actor.json().await.unwrap();
    assert_eq!(actor_json["type"], "Person");
    assert_eq!(actor_json["preferredUsername"], "webcreator");
    assert_eq!(
        actor_json["outbox"],
        "https://videos.example.org/ap/outbox.json"
    );

    let outbox = client
        .get(format!("{base}/ap/outbox.json"))
        .send()
        .await
        .unwrap();
    assert_eq!(outbox.status(), reqwest::StatusCode::OK);
    let outbox_text = outbox.text().await.unwrap();
    assert!(outbox_text.contains("\"OrderedCollection\""));
    assert!(outbox_text.contains("Instant Web Watch Demo"));
    assert!(!outbox_text.contains("Supporters Only Secret"));

    web_handle.abort();
    daemon.shutdown().await.unwrap();
}

#[tokio::test]
async fn static_channel_site_export_generates_seo_opengraph_rss_sitemap_zip_and_hides_members() {
    let dir = TempDir::new().unwrap();
    let daemon = LocalDaemon::start(
        "seocreator".to_string(),
        NodeConfig {
            data_dir: dir.path().to_path_buf(),
            relay: RelaySetting::Disabled,
            enable_mdns: false,
            enable_mainline_dht: false,
            unknown_key_pow_bits: 0,
            ..NodeConfig::default()
        },
    )
    .await
    .expect("start daemon");

    let video_file = dir.path().join("ep1.mp4");
    let thumb_file = dir.path().join("ep1.png");
    let vtt_file = dir.path().join("ep1.vtt");
    std::fs::write(&video_file, b"FAKE-MP4-STATIC-BUNDLE-BYTES").unwrap();
    std::fs::write(&thumb_file, b"\x89PNG\r\n\x1a\nFAKEPNG").unwrap();
    std::fs::write(
        &vtt_file,
        "WEBVTT\n\n00:00:00.000 --> 00:00:04.000\nWelcome to quantum sovereign streaming.\n",
    )
    .unwrap();

    daemon
        .node()
        .publish_media_full(
            &video_file,
            Some(&thumb_file),
            Some(&vtt_file),
            "Static SEO Episode".to_string(),
            "Indexable by Google with rich OpenGraph cards.".to_string(),
            MediaKind::Video,
            Some("static-seo-ep".to_string()),
            vec!["seo".to_string()],
            Some(95_000),
            vec![],
        )
        .await
        .expect("publish public media");

    // Also publish an encrypted members-only video — MUST NEVER appear in static export!
    let secret_file = dir.path().join("vip.mp4");
    std::fs::write(&secret_file, b"SECRET-VIP-VIDEO").unwrap();
    daemon
        .node()
        .publish_member_only_media(
            &secret_file,
            None,
            None,
            "VIP Secret Episode".to_string(),
            "Should never leak to static HTML".to_string(),
            MediaKind::Video,
            vec![],
            None,
            vec![],
            "vip".to_string(),
        )
        .await
        .expect("publish member media");

    let export_dir = dir.path().join("exported_site");
    let report = localpeerd::static_export::export_static_channel_site(
        daemon.node(),
        localpeerd::static_export::StaticSiteExportOptions {
            output_dir: export_dir.clone(),
            public_base_url: Some("https://ricafort.github.io/LocalPeer".to_string()),
            bundle_media_max_mb: 10,
            ads_txt: Some("example-network.test, pub-12345, DIRECT".to_string()),
            web_banner_html: Some("<div class=\"ethical-slot\">Creator BYO Web Slot</div>".to_string()),
        },
    )
    .await
    .expect("export static site");

    assert!(export_dir.join("ads.txt").exists());
    assert!(
        std::fs::read_to_string(export_dir.join("ads.txt"))
            .unwrap()
            .contains("example-network.test, pub-12345, DIRECT")
    );
    assert!(
        std::fs::read_to_string(export_dir.join("index.html"))
            .unwrap()
            .contains("Creator BYO Web Slot")
    );

    assert_eq!(report.pages_written, 2); // index.html + watch/static-seo-ep.html
    assert_eq!(report.thumbs_written, 1);
    assert_eq!(report.captions_written, 1);
    assert_eq!(report.media_bundled, 1);

    assert!(export_dir.join(".nojekyll").exists());
    assert!(export_dir.join(".well-known/localpeer.json").exists());

    let index_html = std::fs::read_to_string(export_dir.join("index.html")).unwrap();
    assert!(index_html.contains("Static SEO Episode"));
    assert!(!index_html.contains("VIP Secret Episode"));

    let watch_html = std::fs::read_to_string(export_dir.join("watch/static-seo-ep.html")).unwrap();
    assert!(watch_html.contains("property=\"og:image\" content=\"https://ricafort.github.io/LocalPeer/thumbs/static-seo-ep.png\""));
    assert!(watch_html.contains("Welcome to quantum sovereign streaming."));
    assert!(watch_html.contains("<video controls playsinline"));
    assert!(watch_html.contains("src=\"../media/static-seo-ep.mp4\""));

    let sitemap = std::fs::read_to_string(export_dir.join("sitemap.xml")).unwrap();
    assert!(sitemap.contains("https://ricafort.github.io/LocalPeer/watch/static-seo-ep.html"));

    let rss = std::fs::read_to_string(export_dir.join("rss.xml")).unwrap();
    assert!(rss.contains("<title>Static SEO Episode</title>"));
    assert!(!rss.contains("VIP Secret Episode"));

    let zip_bytes = localpeerd::static_export::zip_directory_to_bytes(&export_dir).unwrap();
    assert!(zip_bytes.starts_with(b"PK\x03\x04"), "must produce valid ZIP archive");

    // Verify installable Mobile PWA files are emitted cleanly for GitHub/Cloudflare Pages.
    assert!(export_dir.join("manifest.webmanifest").exists());
    assert!(export_dir.join("icon.svg").exists());
    assert!(export_dir.join("sw.js").exists());
    let manifest_raw = std::fs::read_to_string(export_dir.join("manifest.webmanifest")).unwrap();
    assert!(manifest_raw.contains("\"display\": \"standalone\""));
    assert!(index_html.contains("rel=\"manifest\" href=\"manifest.webmanifest\""));
    assert!(watch_html.contains("rel=\"manifest\" href=\"../manifest.webmanifest\""));

    // Verify static Fediverse / ActivityPub discovery files are emitted without leaking VIP items.
    assert!(export_dir.join(".well-known/webfinger").exists());
    assert!(export_dir.join("ap/actor.json").exists());
    assert!(export_dir.join("ap/outbox.json").exists());
    let ap_outbox = std::fs::read_to_string(export_dir.join("ap/outbox.json")).unwrap();
    assert!(ap_outbox.contains("Static SEO Episode"));
    assert!(!ap_outbox.contains("VIP Secret Episode"));

    daemon.shutdown().await.unwrap();
}

#[tokio::test]
async fn r2_sigv4_auto_mirror_uploads_public_blobs_skips_members_and_hydrates_offline_viewer() {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use axum::Router;
    use axum::body::Bytes;
    use axum::extract::{Path, State};
    use axum::http::{HeaderMap, StatusCode};
    use axum::response::IntoResponse;
    use axum::routing::put;
    use localpeer_bridge::{MirrorUploadConfig, MirrorUploadMode};
    use localpeer_node::ReplicaStore;

    #[derive(Clone, Default)]
    struct MockR2State {
        objects: Arc<Mutex<HashMap<String, Vec<u8>>>>,
        saw_sigv4: Arc<Mutex<bool>>,
    }

    async fn mock_put(
        State(st): State<MockR2State>,
        Path((bucket, key)): Path<(String, String)>,
        headers: HeaderMap,
        body: Bytes,
    ) -> impl IntoResponse {
        let auth = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        if !auth.starts_with("AWS4-HMAC-SHA256 Credential=TESTKEY/")
            || !auth.contains("/auto/s3/aws4_request")
        {
            return (StatusCode::FORBIDDEN, "missing valid SigV4 header").into_response();
        }
        if headers.get("x-amz-date").is_none() || headers.get("x-amz-content-sha256").is_none() {
            return (StatusCode::BAD_REQUEST, "missing x-amz headers").into_response();
        }
        *st.saw_sigv4.lock().unwrap() = true;
        st.objects
            .lock()
            .unwrap()
            .insert(format!("{bucket}/{key}"), body.to_vec());
        StatusCode::OK.into_response()
    }

    async fn mock_get_or_head(
        State(st): State<MockR2State>,
        Path((bucket, key)): Path<(String, String)>,
    ) -> impl IntoResponse {
        let full = format!("{bucket}/{key}");
        match st.objects.lock().unwrap().get(&full).cloned() {
            Some(bytes) => (StatusCode::OK, bytes).into_response(),
            None => StatusCode::NOT_FOUND.into_response(),
        }
    }

    let mock_state = MockR2State::default();
    let app = Router::new()
        .route("/{bucket}/{key}", put(mock_put).get(mock_get_or_head).head(mock_get_or_head))
        .with_state(mock_state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    // 1. Creator publishes 1 public video + thumbnail AND 1 members-only video.
    let creator_dir = TempDir::new().unwrap();
    let creator_daemon = LocalDaemon::start(
        "r2creator".to_string(),
        NodeConfig {
            data_dir: creator_dir.path().to_path_buf(),
            relay: RelaySetting::Disabled,
            enable_mdns: false,
            enable_mainline_dht: false,
            public_discovery: false,
            ..NodeConfig::default()
        },
    )
    .await
    .unwrap();

    let mut mp4_bytes = vec![0u8; 96 * 1024];
    mp4_bytes[0..12].copy_from_slice(b"\x00\x00\x00\x18ftypisom");
    for (i, b) in mp4_bytes.iter_mut().enumerate().skip(12) {
        *b = ((i.wrapping_mul(37)) & 0xFF) as u8;
    }
    let pub_video = creator_dir.path().join("public-r2.mp4");
    std::fs::write(&pub_video, &mp4_bytes).unwrap();
    let thumb_file = creator_dir.path().join("thumb.png");
    std::fs::write(&thumb_file, b"\x89PNG\r\n\x1a\nMOCKTHUMB").unwrap();

    let pub_env = creator_daemon
        .node()
        .publish_media_full(
            &pub_video,
            Some(&thumb_file),
            None,
            "Always-Online R2 Video".to_string(),
            "Mirrored automatically for 24/7 playback".to_string(),
            MediaKind::Video,
            Some("always-online-r2".to_string()),
            vec!["r2".to_string()],
            Some(30_000),
            vec![],
        )
        .await
        .unwrap();
    let pub_blob = pub_env.payload.renditions[0].blob;
    let creator_ch = creator_daemon.node().channel_id();

    let vip_file = creator_dir.path().join("vip-only.mp4");
    std::fs::write(&vip_file, b"PRIVATE-VIP-PAYLOAD").unwrap();
    let vip_env = creator_daemon
        .node()
        .publish_member_only_media(
            &vip_file,
            None,
            None,
            "VIP Only".to_string(),
            String::new(),
            MediaKind::Video,
            vec![],
            None,
            vec![],
            "gold".to_string(),
        )
        .await
        .unwrap();
    let vip_blob = vip_env.payload.renditions[0].blob;

    // 2. Run 1-click catalog mirror sync against offline 127.0.0.1 mock R2 endpoint.
    let public_mirror_base = format!("http://{addr}/creator-bucket");
    let mirror_cfg = MirrorUploadConfig {
        enabled: true,
        mode: MirrorUploadMode::S3R2,
        endpoint_url: format!("http://{addr}"),
        bucket: "creator-bucket".to_string(),
        region: "auto".to_string(),
        public_base_url: public_mirror_base.clone(),
        access_key_id: "TESTKEY".to_string(),
        secret_access_key: "TESTSECRET".to_string(),
        auth_header: String::new(),
    };

    let report1 = localpeerd::mirror_sync::mirror_all_public_creations(
        creator_daemon.node(),
        &mirror_cfg,
    )
    .await
    .expect("first mirror sync");
    assert_eq!(report1.uploaded, 2, "expected public video + thumbnail uploaded");
    assert_eq!(report1.skipped, 0);
    assert_eq!(report1.failed, 0);
    assert!(*mock_state.saw_sigv4.lock().unwrap());

    // Members-only blob MUST NOT be mirrored to the public bucket.
    assert!(
        !mock_state
            .objects
            .lock()
            .unwrap()
            .contains_key(&format!("creator-bucket/{}", vip_blob.to_hex()))
    );

    // Public mirror URL MUST be auto-advertised in creator's signed ChannelProfile.
    let prof = creator_daemon
        .node()
        .store()
        .get_channel_profile(&creator_ch)
        .await
        .unwrap()
        .unwrap();
    assert!(prof.payload.blossom_mirrors.contains(&public_mirror_base));

    // Re-running mirror sync MUST skip already-uploaded objects via HEAD.
    let report2 = localpeerd::mirror_sync::mirror_all_public_creations(
        creator_daemon.node(),
        &mirror_cfg,
    )
    .await
    .expect("second mirror sync");
    assert_eq!(report2.uploaded, 0);
    assert_eq!(report2.skipped, 2);

    // 3. Creator shuts down completely — a brand-new offline viewer MUST stream the video
    //    from the creator's R2 mirror with full BLAKE3 verification!
    creator_daemon.shutdown().await.unwrap();

    let viewer_dir = TempDir::new().unwrap();
    let viewer_daemon = LocalDaemon::start(
        "r2viewer".to_string(),
        NodeConfig {
            data_dir: viewer_dir.path().to_path_buf(),
            relay: RelaySetting::Disabled,
            enable_mdns: false,
            enable_mainline_dht: false,
            public_discovery: false,
            ..NodeConfig::default()
        },
    )
    .await
    .unwrap();

    viewer_daemon
        .node()
        .register_remote_stream_with_sources(
            creator_ch,
            pub_blob,
            mp4_bytes.len() as u64,
            vec![],
            vec![public_mirror_base],
        )
        .await;
    let prepared = viewer_daemon
        .node()
        .prepare_progressive_stream(creator_ch, pub_blob, mp4_bytes.len() as u64)
        .await
        .expect("viewer must stream from creator R2 mirror when creator laptop is offline");
    assert!(prepared);

    let client = reqwest::Client::new();
    let resp = client
        .get(viewer_daemon.node().http_blob_url(&pub_blob))
        .header("Range", "bytes=0-4095")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
    let body = resp.bytes().await.unwrap();
    assert_eq!(body.as_ref(), &mp4_bytes[0..4096]);

    // Also verify `--public-web` serves the installable Mobile PWA endpoints cleanly.
    let (web_addr, web_handle) = localpeerd::public_web::serve_public_web(
        viewer_daemon.node(),
        "127.0.0.1:0".parse().unwrap(),
        None,
    )
    .await
    .unwrap();
    let mf = client
        .get(format!("http://{web_addr}/manifest.webmanifest"))
        .send()
        .await
        .unwrap();
    assert_eq!(mf.status(), StatusCode::OK);
    assert!(mf.text().await.unwrap().contains("\"standalone\""));
    let sw = client
        .get(format!("http://{web_addr}/sw.js"))
        .send()
        .await
        .unwrap();
    assert_eq!(sw.status(), StatusCode::OK);
    assert!(sw.text().await.unwrap().contains("req.headers.has(\"range\")"));
    web_handle.abort();

    viewer_daemon.shutdown().await.unwrap();
}

#[tokio::test]
async fn in_place_video_replacement_preserves_slug_comments_likes_sponsors_and_streams_v2() {
    use localpeer_node::ReplicaStore;
    use localpeer_proto::{BlobHash, SponsorSlotManifest, SponsorTarget};
    use reqwest::StatusCode;

    let dir = TempDir::new().unwrap();
    let daemon = LocalDaemon::start(
        "qa_creator".to_string(),
        NodeConfig {
            data_dir: dir.path().to_path_buf(),
            relay: RelaySetting::Disabled,
            enable_mdns: false,
            enable_mainline_dht: false,
            unknown_key_pow_bits: 0,
            ..NodeConfig::default()
        },
    )
    .await
    .expect("start daemon");

    let node = daemon.node();
    let ch = node.channel_id();

    // 1. Publish v1 public video with long citation-grade show notes (> 5,000 chars).
    let v1_bytes = b"LOCALPEER-V1-RENDER-WITH-TYPO-AT-0100AM-00000000";
    let v1_file = dir.path().join("cut-v1.mp4");
    std::fs::write(&v1_file, v1_bytes).unwrap();
    let long_citations = "# Sources & Citations\n\n".to_string() + &"- Reference citation entry\n".repeat(300);
    assert!(long_citations.len() > 5_000);

    let v1_env = daemon
        .publish(PublishRequest {
            file_path: v1_file,
            title: "Deep Dive: Pre-YouTube QA Workflow".to_string(),
            description_md: long_citations.clone(),
            kind: MediaKind::Video,
            slug: Some("pre-youtube-qa".to_string()),
        })
        .await
        .expect("publish v1");
    let v1_hash = v1_env.payload.renditions[0].blob;
    assert_eq!(v1_hash, BlobHash::of_bytes(v1_bytes));

    // 2. Attach engagement (comment, like, and slug-targeted sponsor slot) to `pre-youtube-qa`.
    node.post_comment(
        ch,
        "pre-youtube-qa".to_string(),
        "Spotted a tiny typo at 01:12! Great cut otherwise.".to_string(),
        0,
        None,
    )
    .await
    .expect("post comment");
    node.post_reaction(ch, "pre-youtube-qa".to_string(), 1, 0, None)
        .await
        .expect("post like");
    node.publish_sponsor_slot(SponsorSlotManifest {
        campaign_id: "sp-qa-1".to_string(),
        target: SponsorTarget::Slugs(vec!["pre-youtube-qa".to_string()]),
        sponsor_name: "Open Hardware Lab".to_string(),
        clip_blob: None,
        insert_at_chapter_index: None,
        insert_at_ms: None,
        cta_title: "20% off dev kits".to_string(),
        cta_url: "https://example.org/devkit".to_string(),
        promo_code: Some("LOCALPEER20".to_string()),
        active_from: 1,
        expires_at: u64::MAX / 2,
        seq: 1,
    })
    .await
    .expect("publish sponsor");

    // 3. Replace the underlying media file in-place with v2 bytes.
    let v2_bytes = b"LOCALPEER-V2-FIXED-MASTER-RENDER-CLEAN-111111111111111111111";
    let v2_file = dir.path().join("cut-v2-fixed.mp4");
    std::fs::write(&v2_file, v2_bytes).unwrap();
    let v2_env = node
        .replace_creation_media("pre-youtube-qa", &v2_file, Some(123_000), None)
        .await
        .expect("replace public video in-place");

    assert_eq!(v2_env.payload.slug, "pre-youtube-qa");
    assert_eq!(v2_env.payload.description_md, long_citations);
    assert_eq!(v2_env.payload.renditions[0].blob, BlobHash::of_bytes(v2_bytes));
    assert_eq!(v2_env.payload.renditions[0].byte_len, v2_bytes.len() as u64);
    assert_eq!(v2_env.payload.duration_ms, Some(123_000));
    assert!(v2_env.payload.updated_at >= v1_env.payload.updated_at);

    // 4. Verify comments, likes, and sponsor slot are 100% preserved under the unchanged slug.
    let comments = node
        .store()
        .list_comments(&ch, "pre-youtube-qa")
        .await
        .unwrap();
    assert_eq!(comments.len(), 1);
    let (likes, dislikes) = node.store().reaction_tally(&ch, "pre-youtube-qa").unwrap();
    assert_eq!((likes, dislikes), (1, 0));
    let sponsors = node.store().list_all_sponsor_slots(&ch).await.unwrap();
    assert_eq!(sponsors.len(), 1);

    // 5. Verify local HTTP 206 gateway streams the exact v2 bytes.
    let client = reqwest::Client::new();
    let resp = client
        .get(node.http_blob_url(&v2_env.payload.renditions[0].blob))
        .header("Range", "bytes=0-19")
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::PARTIAL_CONTENT);
    assert_eq!(resp.bytes().await.unwrap().as_ref(), &v2_bytes[0..20]);

    // 6. Verify members-only encrypted video replacement re-encrypts v2 cleanly and keeps its tier.
    let mv1_file = dir.path().join("member-v1.mp4");
    std::fs::write(&mv1_file, b"MEMBER-V1-SECRET").unwrap();
    let mv1 = node
        .publish_member_only_media(
            &mv1_file,
            None,
            None,
            "Supporter Bonus Cut".to_string(),
            "Encrypted bonus episode".to_string(),
            MediaKind::Video,
            vec!["supporter".to_string()],
            None,
            vec![],
            "supporter".to_string(),
        )
        .await
        .expect("publish member v1");
    let mv2_file = dir.path().join("member-v2.mp4");
    let mv2_plain = b"MEMBER-V2-FIXED-SECRET-CONTENT";
    std::fs::write(&mv2_file, mv2_plain).unwrap();
    let mv2 = node
        .replace_creation_media(&mv1.payload.slug, &mv2_file, None, None)
        .await
        .expect("replace member video in-place");
    assert_eq!(mv2.payload.member_tier_key_id.as_deref(), Some("supporter"));
    assert_ne!(mv2.payload.renditions[0].blob, mv1.payload.renditions[0].blob);
    assert_ne!(
        mv2.payload.renditions[0].blob,
        BlobHash::of_bytes(mv2_plain),
        "members-only replacement MUST stay XChaCha20-Poly1305 encrypted, never plaintext"
    );

    daemon.shutdown().await.unwrap();
}

#[tokio::test]
async fn zero_server_safety_suite_enforces_family_pin_labelers_direct_sub_bypass_and_blob_refusal() {
    use localpeer_node::SAFETY_POLICY_FILENAME;
    use localpeer_proto::{
        BlobHash, SafetyLabelEntry, SafetyLabelKind, SafetyLabelList, SafetyLabelTarget,
        SignedEnvelope,
    };

    let dir = TempDir::new().unwrap();
    let daemon = LocalDaemon::start(
        "family_viewer".to_string(),
        NodeConfig {
            data_dir: dir.path().to_path_buf(),
            relay: RelaySetting::Disabled,
            enable_mdns: false,
            enable_mainline_dht: false,
            ..NodeConfig::default()
        },
    )
    .await
    .expect("start viewer daemon");

    let node = daemon.node();
    let allowed_ch = SigningIdentity::from_seed([0x71; 32]).channel_id();
    let unknown_ch = SigningIdentity::from_seed([0x72; 32]).channel_id();
    let steward = SigningIdentity::from_seed([0x73; 32]);
    let refused_blob = BlobHash::of_bytes(b"CLIENT-REFUSED-ILLEGAL-OR-UNWANTED-BYTES");
    let normal_blob = BlobHash::of_bytes(b"NORMAL-PUBLIC-VIDEO-BYTES");

    // 1. Enable Family PIN Mode and verify plaintext PIN is NEVER persisted on disk.
    let mut policy = node.load_safety_policy();
    policy
        .enable_family_mode("7391", vec![allowed_ch.to_hex()], true, true)
        .expect("enable family mode");
    node.save_safety_policy(&policy).expect("save policy");

    let disk_raw = std::fs::read_to_string(dir.path().join(SAFETY_POLICY_FILENAME)).unwrap();
    assert!(
        !disk_raw.contains("7391"),
        "safety_policy.json MUST store only salted iterated BLAKE3 digest, never plaintext PIN"
    );

    // Non-allowlisted channel is filtered out; allowlisted channel is permitted.
    let reloaded = node.load_safety_policy();
    let blocked_eval = reloaded.evaluate_creation(
        &unknown_ch,
        Some(&normal_blob),
        None,
        &[],
        false,
        false,
    );
    assert!(!blocked_eval.allowed);
    let ok_eval = reloaded.evaluate_creation(
        &allowed_ch,
        Some(&normal_blob),
        None,
        &[],
        false,
        false,
    );
    assert!(ok_eval.allowed);

    // Wrong PIN MUST fail unlock; right PIN unlocks cleanly.
    let mut unlock_attempt = reloaded;
    assert!(unlock_attempt.disable_family_mode("0000").is_err());
    assert!(unlock_attempt.family_mode_enabled);
    unlock_attempt
        .disable_family_mode("7391")
        .expect("unlock with correct PIN");
    assert!(!unlock_attempt.family_mode_enabled);

    // 2. Opt-in signed SafetyLabelList: verify Ed25519 signature, reject tampered list.
    let label_list = SafetyLabelList {
        list_name: "Community Safety Pack".to_string(),
        description: "Opt-in NSFW, scam & refusal hashes".to_string(),
        entries: vec![
            SafetyLabelEntry {
                target: SafetyLabelTarget::Channel(unknown_ch),
                kind: SafetyLabelKind::ScamPhishing,
                reason: "Confirmed phishing domain".to_string(),
            },
            SafetyLabelEntry {
                target: SafetyLabelTarget::Blob(refused_blob),
                kind: SafetyLabelKind::RefusedContent,
                reason: "Refused content hash".to_string(),
            },
        ],
        seq: 1,
    };
    let signed = SignedEnvelope::sign(&steward, 1_765_000_000, label_list).expect("sign");
    let mut forged = signed.clone();
    forged.payload.list_name = "Forged List".to_string();
    assert!(unlock_attempt.import_signed_labeler(forged).is_err());
    unlock_attempt
        .import_signed_labeler(signed)
        .expect("import verified labeler");
    node.save_safety_policy(&unlock_attempt).expect("persist");

    // 3. Safe Mode blurs unsubscribed labeled channel, whereas direct subscription ALWAYS bypasses blurs.
    let unsub_eval = unlock_attempt.evaluate_creation(
        &unknown_ch,
        Some(&normal_blob),
        None,
        &[],
        false,
        false,
    );
    assert!(unsub_eval.allowed);
    assert!(unsub_eval.blurred);
    assert!(unsub_eval.labels.contains(&"scam_phishing".to_string()));

    let direct_sub_eval = unlock_attempt.evaluate_creation(
        &unknown_ch,
        Some(&normal_blob),
        None,
        &[],
        true, // direct subscription bypasses advisory blur!
        false,
    );
    assert!(direct_sub_eval.allowed);
    assert!(!direct_sub_eval.blurred);
    assert!(direct_sub_eval.labels.is_empty());

    // 4. Refused BLAKE3 hash is blocked both in evaluation AND in `prepare_progressive_stream`.
    assert!(node.is_blob_locally_refused(&refused_blob));
    let refused_eval = unlock_attempt.evaluate_creation(
        &allowed_ch,
        Some(&refused_blob),
        None,
        &[],
        true,
        false,
    );
    assert!(!refused_eval.allowed);
    assert!(refused_eval.refused);
    let stream_err = node
        .prepare_progressive_stream(allowed_ch, refused_blob, 1024)
        .await;
    assert!(
        stream_err.is_err(),
        "locally refused BLAKE3 hash MUST be rejected before downloading or streaming"
    );

    daemon.shutdown().await.unwrap();
}

#[tokio::test]
async fn zero_server_multi_device_sync_lpsync_p2p_pairing_and_subkey_revocation() {
    use localpeer_node::{
        ReplicaStore, decode_pairing_code, encode_pairing_code, is_device_authorized,
    };
    use localpeer_proto::DeviceSubKeyRole;

    let host_dir = TempDir::new().unwrap();
    let laptop_dir = TempDir::new().unwrap();
    let backup_dir = TempDir::new().unwrap();

    let host = LocalDaemon::start(
        "desktop_host".to_string(),
        NodeConfig {
            data_dir: host_dir.path().to_path_buf(),
            relay: RelaySetting::Disabled,
            enable_mdns: false,
            enable_mainline_dht: false,
            ..NodeConfig::default()
        },
    )
    .await
    .expect("start host");

    let laptop = LocalDaemon::start(
        "secondary_laptop".to_string(),
        NodeConfig {
            data_dir: laptop_dir.path().to_path_buf(),
            relay: RelaySetting::Disabled,
            enable_mdns: false,
            enable_mainline_dht: false,
            ..NodeConfig::default()
        },
    )
    .await
    .expect("start laptop");

    let backup_node = LocalDaemon::start(
        "backup_restore".to_string(),
        NodeConfig {
            data_dir: backup_dir.path().to_path_buf(),
            relay: RelaySetting::Disabled,
            enable_mdns: false,
            enable_mainline_dht: false,
            ..NodeConfig::default()
        },
    )
    .await
    .expect("start backup restore node");

    let fav_creator = SigningIdentity::from_seed([0x91; 32]).channel_id();
    let muted_spammer = SigningIdentity::from_seed([0x92; 32]).channel_id();

    // 1. Seed host library: subscription, playlist + item, watch-later, watch history, muted channel,
    //    and an authorized revocable Viewer Sub-Key for the laptop.
    host.node()
        .store()
        .subscribe(fav_creator, true)
        .await
        .expect("sub");
    host.node()
        .store()
        .create_playlist(
            "pl-rust-1",
            &host.node().channel_id(),
            "Rust P2P Talks",
            "Offline favorite talks",
            1_765_000_000,
        )
        .expect("create playlist");
    host.node()
        .store()
        .add_playlist_item("pl-rust-1", &fav_creator, "iroh-deep-dive", 1_765_000_010)
        .expect("add playlist item");
    host.node()
        .store()
        .toggle_watch_later(&fav_creator, "iroh-deep-dive", 1_765_000_020)
        .expect("watch later");
    host.node()
        .store()
        .record_watch_history(&fav_creator, "iroh-deep-dive", 245, 1_765_000_030)
        .expect("watch history");

    let mut sp = host.node().load_safety_policy();
    sp.muted_channels.push(muted_spammer.to_hex());
    host.node().save_safety_policy(&sp).expect("save safety");

    let grant = host
        .node()
        .authorize_device_subkey(
            laptop.node().channel_id(),
            "Travel Laptop".to_string(),
            DeviceSubKeyRole::ViewerSync,
            365,
        )
        .expect("authorize laptop subkey");
    assert_eq!(grant.payload.seq, 1);
    assert!(is_device_authorized(
        &host.node().list_device_subkeys(),
        &host.node().channel_id(),
        &laptop.node().channel_id(),
        grant.payload.issued_at + 10
    ));

    // 2. Test `.lpsync` encrypted export/import (rejects wrong passphrase; merges cleanly on right passphrase).
    let bundle = host
        .node()
        .export_encrypted_sync_bundle("my-strong-sync-pass")
        .await
        .expect("export .lpsync");
    assert!(
        backup_node
            .node()
            .import_encrypted_sync_bundle(&bundle, "wrong-pass")
            .await
            .is_err(),
        "wrong passphrase MUST fail XChaCha20-Poly1305 authentication"
    );
    let imp = backup_node
        .node()
        .import_encrypted_sync_bundle(&bundle, "my-strong-sync-pass")
        .await
        .expect("import .lpsync");
    assert_eq!(imp.subscriptions_merged, 1);
    assert_eq!(imp.playlists_merged, 1);
    assert_eq!(imp.watch_later_merged, 1);
    assert_eq!(imp.watch_history_merged, 1);
    assert_eq!(imp.device_grants_merged, 1);
    assert!(imp.safety_policy_merged);
    // Root identity MUST stay distinct (never overwrote backup_node's own identity).
    assert_ne!(backup_node.node().channel_id(), host.node().channel_id());

    // 3. Test live 60-second ephemeral P2P pairing over iroh 1.5 QUIC (100% offline loopback).
    let offer = host
        .node()
        .create_ephemeral_pairing_offer("Travel Laptop".to_string(), DeviceSubKeyRole::ViewerSync)
        .await
        .expect("create pairing offer");
    assert_eq!(offer.sas_code.len(), 4);

    // Wrong 4-digit SAS MUST reject pairing before fetching.
    let bad_sas = if offer.sas_code == "0000" { "9999" } else { "0000" };
    assert!(
        laptop
            .node()
            .redeem_ephemeral_pairing_code(&offer.pairing_code, Some(bad_sas))
            .await
            .is_err()
    );

    // Expired pairing token MUST be rejected immediately.
    let mut expired_payload = decode_pairing_code(&offer.pairing_code).unwrap();
    expired_payload.expires_at = 1;
    let expired_code = encode_pairing_code(&expired_payload).unwrap();
    assert!(
        laptop
            .node()
            .redeem_ephemeral_pairing_code(&expired_code, None)
            .await
            .is_err()
    );

    // Valid code + matching 4-digit SAS fetches encrypted blob over iroh-blobs and merges cleanly!
    let paired = laptop
        .node()
        .redeem_ephemeral_pairing_code(&offer.pairing_code, Some(&offer.sas_code))
        .await
        .expect("redeem live P2P pairing code");
    assert_eq!(paired.sas_code, offer.sas_code);
    assert_eq!(paired.import_report.subscriptions_merged, 1);
    assert_eq!(paired.import_report.playlists_merged, 1);
    assert!(
        laptop
            .node()
            .load_safety_policy()
            .muted_channels
            .contains(&muted_spammer.to_hex())
    );

    // 4. Revoke the lost laptop sub-key (`seq = 2, revoked = true`) without rotating root identity.
    let revoked = host
        .node()
        .revoke_device_subkey(laptop.node().channel_id())
        .expect("revoke laptop");
    assert_eq!(revoked.payload.seq, 2);
    assert!(revoked.payload.revoked);
    assert!(!is_device_authorized(
        &host.node().list_device_subkeys(),
        &host.node().channel_id(),
        &laptop.node().channel_id(),
        revoked.payload.issued_at + 1
    ));

    host.shutdown().await.unwrap();
    laptop.shutdown().await.unwrap();
    backup_node.shutdown().await.unwrap();
}

#[tokio::test]
async fn v060_wot_curated_links_and_swarm_seeded_knowledge_pack_p2p_sync() {
    use localpeer_ai::{
        KnowledgeDoc, MountedKnowledgePack, build_knowledge_pack_zip, search_curated_links_wot,
    };
    use localpeer_node::{ReplicaStore, resolve_wot_tier, search_pack_mount_dir};

    let curator_dir = TempDir::new().unwrap();
    let viewer_dir = TempDir::new().unwrap();
    let spammer_dir = TempDir::new().unwrap();

    let curator = LocalDaemon::start(
        "rust_curator".to_string(),
        NodeConfig {
            data_dir: curator_dir.path().to_path_buf(),
            relay: RelaySetting::Disabled,
            enable_mdns: false,
            enable_mainline_dht: false,
            ..NodeConfig::default()
        },
    )
    .await
    .expect("start curator");

    let viewer = LocalDaemon::start(
        "offline_viewer".to_string(),
        NodeConfig {
            data_dir: viewer_dir.path().to_path_buf(),
            relay: RelaySetting::Disabled,
            enable_mdns: false,
            enable_mainline_dht: false,
            ..NodeConfig::default()
        },
    )
    .await
    .expect("start viewer");

    let spammer = LocalDaemon::start(
        "seo_spammer".to_string(),
        NodeConfig {
            data_dir: spammer_dir.path().to_path_buf(),
            relay: RelaySetting::Disabled,
            enable_mdns: false,
            enable_mainline_dht: false,
            ..NodeConfig::default()
        },
    )
    .await
    .expect("start spammer");

    // 1. Curator endorses a high-signal link; spammer endorses SEO slop; viewer subscribes ONLY to curator.
    let good_link = curator
        .node()
        .endorse_curated_link(
            "https://docs.rs/iroh-blobs/latest/iroh_blobs/",
            "iroh-blobs BLAKE3 Streaming Guide".to_string(),
            "Zero-server verified 16 KiB chunk streaming".to_string(),
            vec!["rust".to_string(), "p2p".to_string()],
        )
        .expect("curator endorse");
    let bad_link = spammer
        .node()
        .endorse_curated_link(
            "https://phishing-slop.example/iroh-blobs",
            "iroh-blobs BLAKE3 Streaming Guide Free Crypto".to_string(),
            "SEO spam link".to_string(),
            vec!["rust".to_string()],
        )
        .expect("spammer endorse");

    viewer
        .node()
        .store()
        .subscribe(curator.node().channel_id(), true)
        .await
        .expect("viewer subscribe curator");
    let merged = viewer
        .node()
        .import_curated_links(vec![good_link.clone(), bad_link])
        .expect("import links");
    assert_eq!(merged, 2);

    let viewer_ch = viewer.node().channel_id();
    let (direct_subs, two_hop) = viewer.node().wot_follow_graph().await;
    let links = viewer.node().list_curated_links();
    let wot_hits = search_curated_links_wot(&links, "BLAKE3 streaming", 10, false, |author| {
        resolve_wot_tier(&viewer_ch, &direct_subs, &two_hop, author)
    })
    .expect("wot search");
    assert_eq!(wot_hits.len(), 1);
    assert_eq!(wot_hits[0].url, good_link.payload.url);
    assert_eq!(wot_hits[0].trust_tier, "Subscribed (1-Hop)");

    // 2. Curator builds an offline tantivy Knowledge Pack and publishes its BLAKE3 shard over iroh-blobs.
    let build_zip = curator_dir.path().join("rust-docs.zip");
    let (doc_count, _) = build_knowledge_pack_zip(
        &[
            KnowledgeDoc {
                url: "https://docs.rs/tantivy/latest/tantivy/".to_string(),
                title: "Tantivy Full-Text Search in Rust".to_string(),
                body: "BM25 ranking, MmapDirectory read-only shards, and sub-10ms local query execution.".to_string(),
                tags: vec!["rust".to_string(), "search".to_string()],
            },
            KnowledgeDoc {
                url: "https://docs.rs/ed25519-dalek/latest/".to_string(),
                title: "Ed25519 Cryptographic Signatures".to_string(),
                body: "Fast deterministic public-key signatures for sovereign channel identities.".to_string(),
                tags: vec!["crypto".to_string(), "rust".to_string()],
            },
        ],
        &build_zip,
    )
    .expect("build pack zip");

    let pack_manifest = curator
        .node()
        .publish_search_pack(
            "rust-engineering-2026".to_string(),
            "Rust Engineering Offline Pack".to_string(),
            "Curated offline Rust & P2P docs".to_string(),
            vec!["rust".to_string(), "p2p".to_string()],
            "MIT OR Apache-2.0".to_string(),
            doc_count,
            &build_zip,
        )
        .await
        .expect("publish search pack");

    // 3. Viewer installs the signed SearchPackManifest directly from Curator over iroh 1.5 P2P QUIC!
    let curator_ticket = serde_json::to_string(&curator.node().endpoint_addr()).unwrap();
    let installed_zip = viewer
        .node()
        .install_search_pack(pack_manifest.clone(), Some(&curator_ticket))
        .await
        .expect("install search pack over P2P");
    assert!(installed_zip.exists());

    // 4. Shut down Curator completely — Viewer queries the mounted pack 100% OFFLINE!
    curator.shutdown().await.unwrap();
    spammer.shutdown().await.unwrap();

    let mount_dir = search_pack_mount_dir(viewer.node().data_dir(), &pack_manifest.payload);
    let mounted = MountedKnowledgePack::extract_and_mount(
        &installed_zip,
        &mount_dir,
        &pack_manifest.payload.pack_slug,
        &pack_manifest.payload.title,
    )
    .expect("mount installed pack");
    let hits = mounted.search("MmapDirectory BM25", 5).expect("query offline");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].title, "Tantivy Full-Text Search in Rust");

    viewer.shutdown().await.unwrap();
}

#[tokio::test]
async fn v061_honest_three_tier_view_analytics_direct_p2p_swarm_pow_and_public_web() {
    use reqwest::StatusCode;

    let creator_dir = TempDir::new().unwrap();
    let viewer_dir = TempDir::new().unwrap();

    let creator = LocalDaemon::start(
        "views_creator".to_string(),
        NodeConfig {
            data_dir: creator_dir.path().to_path_buf(),
            relay: RelaySetting::Disabled,
            enable_mdns: false,
            enable_mainline_dht: false,
            unknown_key_pow_bits: 10, // fast deterministic PoW in tests
            ..NodeConfig::default()
        },
    )
    .await
    .expect("start creator");

    let viewer = LocalDaemon::start(
        "views_viewer".to_string(),
        NodeConfig {
            data_dir: viewer_dir.path().to_path_buf(),
            relay: RelaySetting::Disabled,
            enable_mdns: false,
            enable_mainline_dht: false,
            unknown_key_pow_bits: 10,
            ..NodeConfig::default()
        },
    )
    .await
    .expect("start viewer");

    // 1. Creator publishes a synthetic 64 KiB public video.
    let video_bytes = vec![0x42u8; 64 * 1024];
    let video_path = creator_dir.path().join("honest-views-demo.mp4");
    std::fs::write(&video_path, &video_bytes).unwrap();
    let pub_env = creator
        .publish(PublishRequest {
            file_path: video_path,
            title: "Honest 3-Tier P2P Views Demo".to_string(),
            description_md: "Testing Direct P2P + Unlinkable Swarm + Web Portal plays.".to_string(),
            kind: MediaKind::Video,
            slug: Some("honest-views-demo".to_string()),
        })
        .await
        .expect("publish video");
    let creator_ch = creator.node().channel_id();
    let blob = pub_env.payload.renditions[0].blob;

    // 2. Tier 1 (Direct P2P Stream via iroh-blobs EventSender):
    //    Viewer subscribes + auto-pins the 64 KiB video directly from Creator over QUIC.
    viewer
        .node()
        .subscribe_and_sync(creator_ch, creator.node().endpoint_addr(), true)
        .await
        .expect("viewer streams from creator over iroh-blobs");

    // Wait briefly for the async iroh-blobs provider TransferCompleted telemetry event.
    let mut direct_ok = false;
    for _ in 0..30 {
        let stats = creator
            .node()
            .store()
            .video_view_stats(&creator_ch, "honest-views-demo")
            .unwrap();
        if stats.direct_p2p_streams >= 1 && stats.outbound_bytes_seeded >= video_bytes.len() as u64 {
            direct_ok = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(
        direct_ok,
        "Creator iroh-blobs EventSender MUST record >= 1 Direct P2P Stream and exact outbound bytes seeded"
    );

    // 3. Tier 2 (Unlinkable 30s Swarm View Receipt):
    //    Viewer registers creator address and emits a 35s ViewReceipt; verify unlinkable pubkey,
    //    delivery to Creator, deduplication on repeat, AND opt-out under `watch_privately`.
    let creator_ticket = serde_json::to_string(&creator.node().endpoint_addr()).unwrap();
    let _ = viewer.node().connect_and_discover_peer(&creator_ticket).await;

    let emitted = viewer
        .node()
        .emit_view_receipt_and_sync(creator_ch, "honest-views-demo".to_string(), 35, Some(120_000))
        .await
        .expect("emit view receipt")
        .expect("must emit when >= 30s and not private");
    assert!(emitted.1, "ViewReceipt must deliver to online creator over LOCALPEER_SYNC_ALPN");
    assert_ne!(
        emitted.0.author,
        viewer.node().channel_id(),
        "ViewReceipt MUST be signed by an unlinkable per-video key, NEVER the viewer's real ChannelId"
    );

    // Repeat emission from the same viewer MUST deduplicate cleanly to 1 swarm view!
    let _ = viewer
        .node()
        .emit_view_receipt_and_sync(creator_ch, "honest-views-demo".to_string(), 90, Some(120_000))
        .await
        .expect("repeat emit");

    // Enabling `watch_privately` MUST suppress ViewReceipt emission completely.
    let mut sp = viewer.node().load_safety_policy();
    sp.watch_privately = true;
    viewer.node().save_safety_policy(&sp).unwrap();
    let suppressed = viewer
        .node()
        .emit_view_receipt_and_sync(creator_ch, "honest-views-demo".to_string(), 60, Some(120_000))
        .await
        .expect("private emit check");
    assert!(suppressed.is_none());

    // 4. Tier 3 (Web Portal Play via `--public-web`):
    let (web_addr, web_handle) = serve_public_web(
        creator.node(),
        "127.0.0.1:0".parse().unwrap(),
        None,
    )
    .await
    .expect("serve public web");
    let client = reqwest::Client::new();
    let media_url = format!("http://{web_addr}/media/{}", blob.to_hex());
    let r1 = client
        .get(&media_url)
        .header("Range", "bytes=0-1023")
        .header("User-Agent", "TestBrowser/1.0")
        .send()
        .await
        .unwrap();
    assert_eq!(r1.status(), StatusCode::PARTIAL_CONTENT);
    // Second initial request from same visitor same day deduplicates cleanly to 1!
    let _ = client
        .get(&media_url)
        .header("Range", "bytes=0-1023")
        .header("User-Agent", "TestBrowser/1.0")
        .send()
        .await
        .unwrap();
    web_handle.abort();

    // 5. Verify Creator's final Honest 3-Tier View Analytics & Channel Summary!
    let final_stats = creator
        .node()
        .store()
        .video_view_stats(&creator_ch, "honest-views-demo")
        .unwrap();
    assert_eq!(final_stats.direct_p2p_streams, 1);
    assert_eq!(final_stats.swarm_views, 1);
    assert_eq!(final_stats.web_portal_views, 1);
    assert_eq!(final_stats.total_views, 2); // max(1 P2P, 1 Swarm) + 1 Web = 2 (no double-counting!)

    let summary = creator
        .node()
        .store()
        .channel_analytics_summary(&creator_ch)
        .unwrap();
    assert_eq!(summary.total_views, 2);
    assert!(summary.total_outbound_bytes_seeded >= video_bytes.len() as u64);

    viewer.shutdown().await.unwrap();
    creator.shutdown().await.unwrap();
}

#[tokio::test]
async fn seedbox_onboarding_and_health_json_satisfy_app_store_usability_gates() {
    let dir = TempDir::new().unwrap();
    let daemon = LocalDaemon::start(
        "seedbox".to_string(),
        NodeConfig {
            data_dir: dir.path().to_path_buf(),
            relay: RelaySetting::Disabled,
            enable_mdns: false,
            enable_mainline_dht: false,
            unknown_key_pow_bits: 0,
            ..NodeConfig::default()
        },
    )
    .await
    .expect("start fresh seedbox");

    let ch_hex = daemon.node().channel_id().to_hex();
    let (addr, web_handle) = serve_public_web(
        daemon.node(),
        "127.0.0.1:0".parse().unwrap(),
        None,
    )
    .await
    .expect("serve public web");

    let client = reqwest::Client::new();

    // 1. Fresh seedbox with 0 videos MUST present a clear zero-SSH onboarding page with its Node ID.
    let home_resp = client.get(format!("http://{addr}/")).send().await.unwrap();
    assert_eq!(home_resp.status(), reqwest::StatusCode::OK);
    let home_html = home_resp.text().await.unwrap();
    assert!(home_html.contains("Seedbox Online"));
    assert!(home_html.contains(&ch_hex));
    assert!(home_html.contains("LOCALPEER_MIRROR_CHANNELS"));
    assert!(!home_html.contains("LP1-"), "never expose private recovery keys");

    // 2. `/health` returns read-only JSON operational telemetry for Docker/Umbrel/CasaOS.
    let health_resp = client
        .get(format!("http://{addr}/health"))
        .send()
        .await
        .unwrap();
    assert_eq!(health_resp.status(), reqwest::StatusCode::OK);
    assert_eq!(
        health_resp
            .headers()
            .get("x-content-type-options")
            .and_then(|v| v.to_str().ok()),
        Some("nosniff")
    );
    let health_json: serde_json::Value = health_resp.json().await.unwrap();
    assert_eq!(health_json["status"], "ok");
    assert_eq!(health_json["service"], "localpeerd");
    assert_eq!(health_json["channel_id"], ch_hex);
    web_handle.abort();
    daemon.shutdown().await.unwrap();
}

#[tokio::test]
async fn channel_profile_persists_across_daemon_restart() {
    use localpeer_node::ReplicaStore;
    use localpeer_proto::PaymentMethod;

    let dir = TempDir::new().unwrap();
    let make_cfg = || NodeConfig {
        data_dir: dir.path().to_path_buf(),
        relay: RelaySetting::Disabled,
        enable_mdns: false,
        enable_mainline_dht: false,
        unknown_key_pow_bits: 0,
        ..NodeConfig::default()
    };

    // First boot with default CLI slug `"creator"`, then customize name/slug/bio/tip link.
    let daemon1 = LocalDaemon::start("creator".to_string(), make_cfg())
        .await
        .expect("start daemon1");
    daemon1
        .node()
        .publish_channel_profile_full(
            "LocalPeer Official".to_string(),
            "localpeerofficial".to_string(),
            "Sovereign P2P demos & walkthroughs".to_string(),
            None,
            None,
            vec![PaymentMethod::FiatLink {
                label: "Ko-fi".to_string(),
                url: "https://ko-fi.com/localpeer".to_string(),
            }],
        )
        .await
        .expect("save customized profile");
    let ch_id = daemon1.node().channel_id();
    daemon1.shutdown().await.unwrap();

    // Restart with the default CLI slug `"creator"` again (simulating app restart / upgrade).
    let daemon2 = LocalDaemon::start("creator".to_string(), make_cfg())
        .await
        .expect("restart daemon2");
    let saved = daemon2
        .node()
        .store()
        .get_channel_profile(&ch_id)
        .await
        .expect("read profile")
        .expect("profile must exist after restart");
    assert_eq!(saved.payload.display_name, "LocalPeer Official");
    assert_eq!(saved.payload.slug, "localpeerofficial");
    assert_eq!(saved.payload.bio, "Sovereign P2P demos & walkthroughs");
    assert_eq!(saved.payload.payment_links.len(), 1);

    let st = daemon2.status().await.expect("status");
    assert!(
        st.handle.starts_with("@localpeerofficial#"),
        "DaemonStatus.handle must reflect saved slug after restart, got {}",
        st.handle
    );
    daemon2.shutdown().await.unwrap();
}

#[tokio::test]
async fn customization_settings_and_profile_survive_privacy_toggle_and_restart() {
    use localpeer_node::ReplicaStore;
    use localpeer_proto::PaymentMethod;

    let dir = TempDir::new().unwrap();
    let make_cfg = || NodeConfig {
        data_dir: dir.path().to_path_buf(),
        relay: RelaySetting::Disabled,
        enable_mdns: false,
        enable_mainline_dht: false,
        unknown_key_pow_bits: 0,
        public_discovery: true,
        ..NodeConfig::default()
    };

    let d1 = LocalDaemon::start("creator".to_string(), make_cfg())
        .await
        .expect("start d1");
    d1.node()
        .publish_channel_profile_full(
            "Demo User 2".to_string(),
            "demouser2".to_string(),
            "My custom bio stays intact!".to_string(),
            None,
            None,
            vec![PaymentMethod::FiatLink {
                label: "Ko-fi".to_string(),
                url: "https://ko-fi.com/demouser2".to_string(),
            }],
        )
        .await
        .expect("publish profile");
    d1.node()
        .set_channel_vanity_domain(Some("github.com/ricafort/LocalPeer".to_string()))
        .await
        .expect("set vanity domain");
    d1.node()
        .set_blossom_mirrors(vec!["https://cdn.example.org/blobs".to_string()])
        .await
        .expect("set blossom mirror");
    d1.node()
        .set_public_discovery(false)
        .await
        .expect("persist public_discovery=false");
    d1.node()
        .join_topic_mesh("#local-ai", vec![])
        .await
        .expect("join #local-ai");
    d1.node()
        .update_vault_settings(42 * 1024 * 1024 * 1024, false)
        .await
        .expect("update vault settings");
    let ch_id = d1.node().channel_id();
    d1.shutdown().await.unwrap();

    // Restart with default NodeConfig values and verify EVERY customization persisted!
    let d2 = LocalDaemon::start("creator".to_string(), make_cfg())
        .await
        .expect("restart d2");
    let saved = d2
        .node()
        .store()
        .get_channel_profile(&ch_id)
        .await
        .unwrap()
        .expect("profile persisted");
    assert_eq!(saved.payload.display_name, "Demo User 2");
    assert_eq!(saved.payload.slug, "demouser2");
    assert_eq!(saved.payload.bio, "My custom bio stays intact!");
    assert_eq!(saved.payload.payment_links.len(), 1);
    assert_eq!(
        saved.payload.vanity_domain.as_deref(),
        Some("github.com/ricafort/LocalPeer")
    );
    assert_eq!(
        saved.payload.blossom_mirrors,
        vec!["https://cdn.example.org/blobs".to_string()]
    );
    assert!(
        !d2.node().is_public_discovery_enabled(),
        "public_discovery=false must persist across restarts"
    );
    assert!(
        d2.node()
            .subscribed_topics()
            .await
            .contains(&"local-ai".to_string()),
        "subscribed #topic shards must persist across restarts"
    );
    assert_eq!(d2.node().vault_settings(), (42 * 1024 * 1024 * 1024, false));
    d2.shutdown().await.unwrap();
}

#[tokio::test]
async fn privacy_mode_sanitizes_ip_addrs_and_outbox_retries_views_likes_comments_and_subs() {
    use localpeer_node::ReplicaStore;

    // 1. Verify `relay_only` sanitizes IP addresses off cached `EndpointAddr`s while preserving relays.
    let dir_priv = TempDir::new().unwrap();
    let priv_node = LocalPeerNode::start(
        SigningIdentity::from_seed([0x61; 32]),
        NodeConfig {
            data_dir: dir_priv.path().to_path_buf(),
            relay: RelaySetting::Custom(vec!["http://127.0.0.1:3340".to_string()]),
            relay_only: true,
            enable_mdns: false,
            enable_mainline_dht: false,
            ..NodeConfig::default()
        },
    )
    .await
    .expect("start privacy mode node");
    let dummy_id = SigningIdentity::from_seed([0x62; 32]).channel_id();
    let mixed_ticket = serde_json::json!({
        "id": dummy_id.to_hex(),
        "addrs": [
            { "Ip": "192.168.1.50:12345" },
            { "Relay": "http://127.0.0.1:3340/" }
        ]
    })
    .to_string();
    let (_, mixed) = localpeer_node::node::parse_peer_target(&mixed_ticket).expect("parse mixed ticket");
    let sanitized = priv_node.sanitize_peer_addr(mixed);
    assert!(
        sanitized.addrs.iter().all(|a| !a.is_ip()),
        "relay_only must strip direct IP addresses before dialing"
    );
    assert!(
        sanitized.addrs.iter().any(|a| a.is_relay()),
        "relay_only must preserve RelayUrl transport addresses"
    );
    priv_node.shutdown().await.unwrap();

    // 2. Durable outbox retry: Viewer posts Subscription, Like, Comment, and 30s ViewReceipt while
    //    Creator is temporarily unreachable (simulating Privacy Mode cold DHT / sleeping creator),
    //    then flushes automatically once Creator is reachable and Creator analytics reflect ALL 4!
    let dir_c = TempDir::new().unwrap();
    let dir_v = TempDir::new().unwrap();

    let creator1 = LocalDaemon::start(
        "outboxcreator".to_string(),
        NodeConfig {
            data_dir: dir_c.path().to_path_buf(),
            relay: RelaySetting::Disabled,
            enable_mdns: false,
            enable_mainline_dht: false,
            unknown_key_pow_bits: 0,
            ..NodeConfig::default()
        },
    )
    .await
    .expect("start creator1");
    let media_file = dir_c.path().join("outbox-demo.mp4");
    std::fs::write(&media_file, vec![0x77u8; 4096]).unwrap();
    creator1
        .publish(PublishRequest {
            file_path: media_file,
            title: "Outbox Resilience Demo".to_string(),
            description_md: "Tests durable retry of views, likes, comments & subs".to_string(),
            kind: MediaKind::Video,
            slug: Some("outbox-demo".to_string()),
        })
        .await
        .expect("publish video");
    let creator_ch = creator1.node().channel_id();
    // Shut down Creator so immediate pushes fail and MUST queue in Viewer's durable SQLite outbox.
    creator1.shutdown().await.unwrap();

    let viewer = LocalDaemon::start(
        "outboxviewer".to_string(),
        NodeConfig {
            data_dir: dir_v.path().to_path_buf(),
            relay: RelaySetting::Disabled,
            enable_mdns: false,
            enable_mainline_dht: false,
            unknown_key_pow_bits: 0,
            ..NodeConfig::default()
        },
    )
    .await
    .expect("start viewer");

    let (_, sub_ok) = viewer
        .node()
        .publish_subscription_receipt(creator_ch, true)
        .await
        .expect("queue sub");
    let (_, like_ok) = viewer
        .node()
        .post_reaction_and_sync(creator_ch, "outbox-demo".to_string(), 1)
        .await
        .expect("queue like");
    let (_, cmt_ok) = viewer
        .node()
        .post_comment_and_sync(creator_ch, "outbox-demo".to_string(), "Great video!".to_string())
        .await
        .expect("queue comment");
    let view_res = viewer
        .node()
        .emit_view_receipt_and_sync(creator_ch, "outbox-demo".to_string(), 45, Some(120_000))
        .await
        .expect("queue view")
        .expect("view qualified");
    assert!(!sub_ok && !like_ok && !cmt_ok && !view_res.1);
    assert_eq!(
        viewer
            .node()
            .store()
            .list_pending_social_pushes(50)
            .unwrap()
            .len(),
        4,
        "all 4 offline social actions must be durably queued in pending_social_outbox"
    );

    // Creator wakes up online!
    let creator2 = LocalDaemon::start(
        "outboxcreator".to_string(),
        NodeConfig {
            data_dir: dir_c.path().to_path_buf(),
            relay: RelaySetting::Disabled,
            enable_mdns: false,
            enable_mainline_dht: false,
            unknown_key_pow_bits: 0,
            ..NodeConfig::default()
        },
    )
    .await
    .expect("restart creator2");

    // Viewer discovers/reconnects to Creator and flushes its pending social outbox.
    viewer
        .node()
        .subscribe_and_sync(creator_ch, creator2.node().endpoint_addr(), false)
        .await
        .expect("reconnect to creator2");
    let delivered = viewer.node().flush_pending_social_outbox().await;
    assert_eq!(delivered, 4, "all 4 queued records must deliver to creator2");
    assert!(
        viewer
            .node()
            .store()
            .list_pending_social_pushes(50)
            .unwrap()
            .is_empty(),
        "outbox must be cleared after delivery"
    );

    // Creator's Dashboard & Analytics MUST reflect ALL 4 (1 view, 1 like, 1 comment, 1 subscriber)!
    let summary = creator2
        .node()
        .store()
        .channel_analytics_summary(&creator_ch)
        .unwrap();
    assert_eq!(summary.total_subscribers, 1);
    assert_eq!(summary.total_likes, 1);
    assert_eq!(summary.total_comments, 1);
    assert_eq!(summary.total_swarm_views, 1);
    assert_eq!(summary.total_views, 1);
    assert_eq!(
        creator2
            .node()
            .store()
            .list_comments(&creator_ch, "outbox-demo")
            .await
            .unwrap()
            .len(),
        1
    );

    viewer.shutdown().await.unwrap();
    creator2.shutdown().await.unwrap();
}

#[tokio::test]
async fn wave2_public_web_csp_ap_items_head_plays_and_gateway_image_mime() {
    let dir = TempDir::new().unwrap();
    let daemon = LocalDaemon::start(
        "wave2web".to_string(),
        NodeConfig {
            data_dir: dir.path().to_path_buf(),
            relay: RelaySetting::Disabled,
            enable_mdns: false,
            enable_mainline_dht: false,
            unknown_key_pow_bits: 0,
            ..NodeConfig::default()
        },
    )
    .await
    .expect("start daemon");

    let video_path = dir.path().join("clip.mp4");
    let png_path = dir.path().join("thumb.png");
    let html_path = dir.path().join("not-html.bin");
    std::fs::write(&video_path, b"\x00\x00\x00\x18ftypisomWAVE2VIDEO").unwrap();
    std::fs::write(&png_path, b"\x89PNG\r\n\x1a\nFAKEPNGPAYLOAD").unwrap();
    std::fs::write(&html_path, b"<html><script>alert(1)</script></html>").unwrap();

    let pub_env = daemon
        .node()
        .publish_media_full(
            &video_path,
            Some(&png_path),
            None,
            "Wave 2 Public Web Test".to_string(),
            "Hardened CSP + AP Note + MIME sniffing".to_string(),
            MediaKind::Video,
            Some("wave2-demo".to_string()),
            vec!["security".to_string()],
            Some(12_000),
            vec![],
        )
        .await
        .expect("publish public video");
    let video_blob = pub_env.payload.renditions[0].blob;
    let thumb_blob = pub_env.payload.thumbnail_blob.expect("thumb blob");

    // Store raw HTML bytes as a blob and verify gateway NEVER sniffs `text/html`.
    let html_env = daemon
        .publish(PublishRequest {
            file_path: html_path,
            title: "Raw Bundle".to_string(),
            description_md: String::new(),
            kind: MediaKind::AssetBundle,
            slug: Some("raw-html-bundle".to_string()),
        })
        .await
        .expect("publish html bytes");
    let html_blob = html_env.payload.renditions[0].blob;

    let client = reqwest::Client::new();

    // 1. Gateway image MIME sniffing returns `image/png`, never `text/html`.
    let png_resp = client
        .get(daemon.node().http_blob_url(&thumb_blob))
        .send()
        .await
        .unwrap();
    assert_eq!(
        png_resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("image/png")
    );
    let html_resp = client
        .get(daemon.node().http_blob_url(&html_blob))
        .send()
        .await
        .unwrap();
    assert_eq!(
        html_resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok()),
        Some("application/octet-stream"),
        "gateway MUST NEVER sniff untrusted blobs as text/html or image/svg+xml"
    );

    // 2. Hostile `public_base_url` with attribute injection MUST be rejected cleanly.
    let (addr, web_handle) = serve_public_web(
        daemon.node(),
        "127.0.0.1:0".parse().unwrap(),
        Some("https://evil.test\" onclick=\"alert(1)".to_string()),
    )
    .await
    .expect("serve public web");
    let base = format!("http://{addr}");

    let home = client.get(format!("{base}/")).send().await.unwrap();
    let csp = home
        .headers()
        .get("content-security-policy")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    assert!(
        csp.contains("script-src 'self'"),
        "expected script-src 'self' CSP for /sw-register.js, got: {csp}"
    );
    let home_html = home.text().await.unwrap();
    assert!(!home_html.contains("onclick=\"alert(1)"));
    assert!(home_html.contains("<script src=\"/sw-register.js\" defer></script>"));

    let sw_reg = client
        .get(format!("{base}/sw-register.js"))
        .send()
        .await
        .unwrap();
    assert_eq!(sw_reg.status(), reqwest::StatusCode::OK);
    assert!(sw_reg.text().await.unwrap().contains("serviceWorker"));

    // 3. `/ap/items/wave2-demo` resolves the ActivityPub Note referenced by `/ap/outbox.json`.
    let ap_item = client
        .get(format!("{base}/ap/items/wave2-demo"))
        .send()
        .await
        .unwrap();
    assert_eq!(ap_item.status(), reqwest::StatusCode::OK);
    let ap_json: serde_json::Value = ap_item.json().await.unwrap();
    assert_eq!(ap_json["type"], "Note");
    assert_eq!(ap_json["id"], "/ap/items/wave2-demo");

    // 4. `HEAD /media/<blob>` MUST NOT increment Web Portal play counts; `GET` increments by 1.
    let head_resp = client
        .head(format!("{base}/media/{}", video_blob.to_hex()))
        .send()
        .await
        .unwrap();
    assert_eq!(head_resp.status(), reqwest::StatusCode::OK);
    let stats_after_head = daemon
        .node()
        .store()
        .video_view_stats(&daemon.node().channel_id(), "wave2-demo")
        .unwrap();
    assert_eq!(
        stats_after_head.web_portal_views, 0,
        "HEAD probes must never inflate Web Portal play counts"
    );

    let get_resp = client
        .get(format!("{base}/media/{}", video_blob.to_hex()))
        .header("Range", "bytes=0-15")
        .send()
        .await
        .unwrap();
    assert_eq!(get_resp.status(), reqwest::StatusCode::PARTIAL_CONTENT);
    let stats_after_get = daemon
        .node()
        .store()
        .video_view_stats(&daemon.node().channel_id(), "wave2-demo")
        .unwrap();
    assert_eq!(stats_after_get.web_portal_views, 1);

    // 5. Static export signs ONLY pure hostname (`ricafort.github.io`) in `.well-known/localpeer.json`
    //    and emits `ap/items/wave2-demo.json`.
    let export_dir = dir.path().join("wave2_export");
    localpeerd::static_export::export_static_channel_site(
        daemon.node(),
        localpeerd::static_export::StaticSiteExportOptions {
            output_dir: export_dir.clone(),
            public_base_url: Some("https://ricafort.github.io/LocalPeer".to_string()),
            bundle_media_max_mb: 0,
            ads_txt: None,
            web_banner_html: None,
        },
    )
    .await
    .expect("static export");
    let wk_raw = std::fs::read_to_string(export_dir.join(".well-known/localpeer.json")).unwrap();
    assert!(
        wk_raw.contains("\"ricafort.github.io\""),
        "expected pure hostname in domain proof, got: {wk_raw}"
    );
    assert!(
        !wk_raw.contains("ricafort.github.io/LocalPeer"),
        "domain proof must not include subpath"
    );
    assert!(export_dir.join("ap/items/wave2-demo.json").exists());

    web_handle.abort();
    daemon.shutdown().await.unwrap();
}

#[tokio::test]
async fn public_web_serves_zero_install_live_watch_sse_and_allowlists_live_segments() {
    use futures_util::StreamExt;

    let dir = TempDir::new().unwrap();
    let daemon = LocalDaemon::start(
        "liveweb".to_string(),
        NodeConfig {
            data_dir: dir.path().to_path_buf(),
            relay: RelaySetting::Disabled,
            enable_mdns: false,
            enable_mainline_dht: false,
            unknown_key_pow_bits: 0,
            ..NodeConfig::default()
        },
    )
    .await
    .expect("start daemon");

    let (addr, web_handle) = serve_public_web(
        daemon.node(),
        "127.0.0.1:0".parse().unwrap(),
        None,
    )
    .await
    .expect("serve public web");

    // Start a live stream and publish segment 0 before opening the web page.
    let slug = "zero-install-live";
    let seg0 = b"\x1A\x45\xDF\xA3PUBLIC-WEB-LIVE-SEG0";
    let env0 = daemon
        .node()
        .publish_live_segment(slug, 0, seg0.to_vec(), 1000, false)
        .await
        .expect("publish seg 0");
    let seg0_hex = env0.payload.segment_blob.to_hex();

    let base = format!("http://{addr}");
    let client = reqwest::Client::new();

    // 1. `/health` reports `active_live_streams: 1` and `/` renders a LIVE NOW link.
    let health: serde_json::Value = client
        .get(format!("{base}/health"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(health["active_live_streams"].as_u64(), Some(1));

    let home_html = client.get(format!("{base}/")).send().await.unwrap().text().await.unwrap();
    assert!(home_html.contains("/live/zero-install-live"), "home missing live link: {home_html}");

    // 2. `/live/{slug}` serves hardened HTML5 player with strict `script-src 'self'` CSP.
    let live_resp = client.get(format!("{base}/live/{slug}")).send().await.unwrap();
    assert_eq!(live_resp.status(), reqwest::StatusCode::OK);
    let csp = live_resp
        .headers()
        .get("content-security-policy")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    assert!(csp.contains("script-src 'self'"));
    let live_html = live_resp.text().await.unwrap();
    assert!(live_html.contains("id=\"public-live-player\""));
    assert!(!live_html.to_ascii_lowercase().contains("onclick="));

    let js_resp = client.get(format!("{base}/live-player.js")).send().await.unwrap();
    assert_eq!(js_resp.status(), reqwest::StatusCode::OK);
    assert!(
        js_resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .starts_with("application/javascript")
    );

    // 3. `/media/{seg0_hex}` streams the live segment via the allowlist; unknown blob stays 404.
    let seg_resp = client.get(format!("{base}/media/{seg0_hex}")).send().await.unwrap();
    assert_eq!(seg_resp.status(), reqwest::StatusCode::OK);
    assert_eq!(seg_resp.bytes().await.unwrap().as_ref(), seg0);

    let fake_hex = "fe".repeat(32);
    let fake_resp = client.get(format!("{base}/media/{fake_hex}")).send().await.unwrap();
    assert_eq!(fake_resp.status(), reqwest::StatusCode::NOT_FOUND);

    // 4. `/live-events/{slug}` pushes snapshot and real-time segment event.
    let sse_resp = client
        .get(format!("{base}/live-events/{slug}"))
        .send()
        .await
        .unwrap();
    assert_eq!(sse_resp.status(), reqwest::StatusCode::OK);
    let mut stream = sse_resp.bytes_stream();
    let snap = tokio::time::timeout(std::time::Duration::from_secs(3), stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(String::from_utf8_lossy(&snap).contains("event: snapshot"));

    daemon
        .node()
        .publish_live_segment(slug, 1, b"\x1A\x45\xDF\xA3PUBLIC-WEB-LIVE-SEG1".to_vec(), 1000, false)
        .await
        .expect("publish seg 1");
    let seg1_ev = tokio::time::timeout(std::time::Duration::from_secs(3), stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let seg1_txt = String::from_utf8_lossy(&seg1_ev);
    assert!(seg1_txt.contains("event: segment"), "got: {seg1_txt}");
    assert!(seg1_txt.contains("\"seq\":1"), "got: {seg1_txt}");

    web_handle.abort();
    daemon.shutdown().await.unwrap();
}
