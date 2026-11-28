//! Offline tests for the `localpeerd mcp` JSON-RPC 2.0 server.

use localpeer_node::{NodeConfig, RelaySetting};
use localpeerd::LocalDaemon;
use localpeerd::mcp::handle_jsonrpc_line;
use tempfile::TempDir;

#[tokio::test]
async fn mcp_initialize_list_and_call_status_and_sponsor_tools() {
    let dir = TempDir::new().unwrap();
    let daemon = LocalDaemon::start(
        "ricafortlabs".to_string(),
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
    .unwrap();

    let init = handle_jsonrpc_line(&daemon, r#"{"jsonrpc":"2.0","id":1,"method":"initialize"}"#)
        .await
        .expect("init response");
    assert_eq!(init["result"]["serverInfo"]["name"], "localpeerd");

    let list = handle_jsonrpc_line(&daemon, r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#)
        .await
        .expect("list response");
    assert!(list["result"]["tools"].as_array().unwrap().len() >= 9);

    let st = handle_jsonrpc_line(
        &daemon,
        r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"localpeer_status","arguments":{}}}"#,
    )
    .await
    .expect("status tool response");
    let text = st["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("@ricafortlabs#"));

    let sp = handle_jsonrpc_line(
        &daemon,
        r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"localpeer_set_sponsor_slot","arguments":{"sponsor_name":"OpenHW","cta_title":"Dev Kit","cta_url":"https://example.org","expires_at":2500000000}}}"#,
    )
    .await
    .expect("sponsor tool response");
    assert!(sp["result"]["content"][0]["text"].as_str().unwrap().contains("mcp-campaign"));

    let post = handle_jsonrpc_line(
        &daemon,
        r##"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"localpeer_publish_post","arguments":{"title":"v0.4 Devlog","body_md":"# Hello P2P\nZero servers!","tags":["devlog"]}}}"##,
    )
    .await
    .expect("publish post response");
    assert!(post["result"]["content"][0]["text"].as_str().unwrap().contains("article"));

    let analytics = handle_jsonrpc_line(
        &daemon,
        r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"localpeer_analytics","arguments":{}}}"#,
    )
    .await
    .expect("analytics response");
    assert!(analytics["result"]["content"][0]["text"].as_str().unwrap().contains("total_creations"));

    let vault = handle_jsonrpc_line(
        &daemon,
        r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"localpeer_vault_stats","arguments":{}}}"#,
    )
    .await
    .expect("vault response");
    assert!(vault["result"]["content"][0]["text"].as_str().unwrap().contains("auto_pin_budget_bytes"));

    let live = handle_jsonrpc_line(
        &daemon,
        r#"{"jsonrpc":"2.0","id":8,"method":"tools/call","params":{"name":"localpeer_live_status","arguments":{}}}"#,
    )
    .await
    .expect("live status response");
    assert!(live["result"]["content"][0]["text"].as_str().unwrap().contains("tracked_streams_count"));

    daemon.shutdown().await.unwrap();
}
