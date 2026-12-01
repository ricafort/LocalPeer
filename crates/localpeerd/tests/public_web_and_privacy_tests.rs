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
        },
    )
    .await
    .expect("export static site");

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

    daemon.shutdown().await.unwrap();
}
