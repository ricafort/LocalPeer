//! Model Context Protocol (MCP) JSON-RPC 2.0 `stdio` server for `localpeerd`.
//!
//! Why MCP-first (`AGENTS.md` §1.5):
//! Lets coding agents and creator automation pipelines inspect node status, publish local
//! media files, list creations, post comments, and swap `SponsorSlotManifest` campaigns
//! cleanly via standard MCP tools (`initialize`, `tools/list`, `tools/call`) with zero GUI.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use localpeer_node::ReplicaStore;
use localpeer_proto::{ChannelId, MediaKind, SponsorSlotManifest, SponsorTarget};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::{DaemonRpc, LocalDaemon, PublishRequest};

#[derive(Deserialize)]
struct JsonRpcRequest {
    #[allow(dead_code)]
    jsonrpc: Option<String>,
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

/// Runs the newline-delimited JSON-RPC 2.0 MCP server over `stdin`/`stdout`.
pub async fn run_stdio_server(daemon: &LocalDaemon) -> Result<(), Box<dyn std::error::Error>> {
    let stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    let mut lines = BufReader::new(stdin).lines();

    while let Some(line) = lines.next_line().await? {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(resp) = handle_jsonrpc_line(daemon, trimmed).await {
            let mut encoded = serde_json::to_string(&resp)?;
            encoded.push('\n');
            stdout.write_all(encoded.as_bytes()).await?;
            stdout.flush().await?;
        }
    }
    Ok(())
}

/// Processes a single JSON-RPC 2.0 line and returns an optional response (`None` for notifications).
pub async fn handle_jsonrpc_line(daemon: &LocalDaemon, line: &str) -> Option<Value> {
    let req: JsonRpcRequest = match serde_json::from_str(line) {
        Ok(r) => r,
        Err(e) => {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32700, "message": format!("parse error: {e}") }
            }));
        }
    };

    // JSON-RPC notifications omit `id` and expect no reply.
    let id = req.id?;

    let result = match req.method.as_str() {
        "initialize" => Ok(json!({
            "protocolVersion": "2024-11-05",
            "capabilities": { "tools": {} },
            "serverInfo": {
                "name": "localpeerd",
                "version": env!("CARGO_PKG_VERSION")
            }
        })),
        "tools/list" => Ok(json!({
            "tools": [
                {
                    "name": "localpeer_status",
                    "description": "Return channel identity, @slug#tag handle, HTTP 206 gateway URL, and auto-pin budget.",
                    "inputSchema": { "type": "object", "properties": {} }
                },
                {
                    "name": "localpeer_list_creations",
                    "description": "List published creations for this node's channel.",
                    "inputSchema": { "type": "object", "properties": {} }
                },
                {
                    "name": "localpeer_publish",
                    "description": "Hash, sign, and seed a local media file into the LocalPeer vault.",
                    "inputSchema": {
                        "type": "object",
                        "required": ["file_path", "title"],
                        "properties": {
                            "file_path": { "type": "string" },
                            "title": { "type": "string" },
                            "description_md": { "type": "string" }
                        }
                    }
                },
                {
                    "name": "localpeer_post_comment",
                    "description": "Sign (with micro-PoW if required) and store a Markdown comment on a creation.",
                    "inputSchema": {
                        "type": "object",
                        "required": ["creation_slug", "body_md"],
                        "properties": {
                            "creation_author_hex": { "type": "string" },
                            "creation_slug": { "type": "string" },
                            "body_md": { "type": "string" }
                        }
                    }
                },
                {
                    "name": "localpeer_set_sponsor_slot",
                    "description": "Sign and activate a hot-swappable SponsorSlotManifest across the catalog.",
                    "inputSchema": {
                        "type": "object",
                        "required": ["sponsor_name", "cta_title", "cta_url", "expires_at"],
                        "properties": {
                            "campaign_id": { "type": "string" },
                            "sponsor_name": { "type": "string" },
                            "cta_title": { "type": "string" },
                            "cta_url": { "type": "string" },
                            "promo_code": { "type": "string" },
                            "expires_at": { "type": "integer" }
                        }
                    }
                },
                {
                    "name": "localpeer_analytics",
                    "description": "Return verified channel analytics summary, online peer count, and session P2P transfer stats.",
                    "inputSchema": { "type": "object", "properties": {} }
                },
                {
                    "name": "localpeer_vault_stats",
                    "description": "Return local storage vault stats, auto-pin disk budget, and co-seeding toggle status.",
                    "inputSchema": { "type": "object", "properties": {} }
                },
                {
                    "name": "localpeer_live_status",
                    "description": "Return active local live broadcast session and tracked P2P live streams.",
                    "inputSchema": { "type": "object", "properties": {} }
                },
                {
                    "name": "localpeer_publish_post",
                    "description": "Publish a signed Markdown Community Post or Devlog (MediaKind::Article) directly to the channel.",
                    "inputSchema": {
                        "type": "object",
                        "required": ["title", "body_md"],
                        "properties": {
                            "title": { "type": "string" },
                            "body_md": { "type": "string" },
                            "tags": { "type": "array", "items": { "type": "string" } }
                        }
                    }
                }
            ]
        })),
        "tools/call" => dispatch_tool_call(daemon, &req.params).await,
        other => Err((-32601, format!("method not found: {other}"))),
    };

    Some(match result {
        Ok(res) => json!({ "jsonrpc": "2.0", "id": id, "result": res }),
        Err((code, msg)) => json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": msg } }),
    })
}

async fn dispatch_tool_call(daemon: &LocalDaemon, params: &Value) -> Result<Value, (i32, String)> {
    let name = params
        .get("name")
        .and_then(|v| v.as_str())
        .ok_or((-32602, "missing tool 'name'".to_string()))?;
    let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));

    let payload = match name {
        "localpeer_status" => {
            let st = daemon.status().await.map_err(|e| (-32000, e.to_string()))?;
            json!({
                "channel_id": st.channel_id.to_hex(),
                "handle": st.handle,
                "http_gateway_url": st.http_gateway_url,
                "auto_pin_budget_bytes": st.auto_pin_budget_bytes,
            })
        }
        "localpeer_list_creations" => {
            let cid = daemon.node().channel_id();
            let list = daemon
                .node()
                .store()
                .list_creations(&cid)
                .await
                .map_err(|e| (-32000, e.to_string()))?;
            let items: Vec<_> = list
                .into_iter()
                .map(|e| json!({ "slug": e.payload.slug, "title": e.payload.title }))
                .collect();
            json!({ "creations": items })
        }
        "localpeer_publish" => {
            let file_path = args
                .get("file_path")
                .and_then(|v| v.as_str())
                .ok_or((-32602, "missing file_path".to_string()))?;
            let title = args
                .get("title")
                .and_then(|v| v.as_str())
                .ok_or((-32602, "missing title".to_string()))?;
            let description_md = args
                .get("description_md")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let env = daemon
                .publish(PublishRequest {
                    file_path: PathBuf::from(file_path),
                    title: title.to_string(),
                    description_md,
                    kind: MediaKind::Video,
                    slug: None,
                })
                .await
                .map_err(|e| (-32000, e.to_string()))?;
            json!({
                "slug": env.payload.slug,
                "blob": env.payload.renditions[0].blob.to_hex(),
            })
        }
        "localpeer_post_comment" => {
            let slug = args
                .get("creation_slug")
                .and_then(|v| v.as_str())
                .ok_or((-32602, "missing creation_slug".to_string()))?;
            let body_md = args
                .get("body_md")
                .and_then(|v| v.as_str())
                .ok_or((-32602, "missing body_md".to_string()))?;
            let author = match args.get("creation_author_hex").and_then(|v| v.as_str()) {
                Some(hex) => ChannelId::from_hex(hex).map_err(|e| (-32602, e.to_string()))?,
                None => daemon.node().channel_id(),
            };
            let env = daemon
                .post_comment(author, slug.to_string(), body_md.to_string())
                .await
                .map_err(|e| (-32000, e.to_string()))?;
            json!({ "comment_id": env.payload.comment_id.to_hex() })
        }
        "localpeer_set_sponsor_slot" => {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let campaign_id = args
                .get("campaign_id")
                .and_then(|v| v.as_str())
                .unwrap_or("mcp-campaign")
                .to_string();
            let sponsor_name = args
                .get("sponsor_name")
                .and_then(|v| v.as_str())
                .ok_or((-32602, "missing sponsor_name".to_string()))?
                .to_string();
            let cta_title = args
                .get("cta_title")
                .and_then(|v| v.as_str())
                .ok_or((-32602, "missing cta_title".to_string()))?
                .to_string();
            let cta_url = args
                .get("cta_url")
                .and_then(|v| v.as_str())
                .ok_or((-32602, "missing cta_url".to_string()))?
                .to_string();
            let promo_code = args
                .get("promo_code")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let expires_at = args
                .get("expires_at")
                .and_then(|v| v.as_u64())
                .ok_or((-32602, "missing expires_at".to_string()))?;

            let env = daemon
                .set_sponsor_slot(SponsorSlotManifest {
                    campaign_id,
                    target: SponsorTarget::AllCatalog,
                    sponsor_name,
                    clip_blob: None,
                    insert_at_chapter_index: None,
                    insert_at_ms: None,
                    cta_title,
                    cta_url,
                    promo_code,
                    active_from: now.saturating_sub(5),
                    expires_at,
                    seq: now,
                })
                .await
                .map_err(|e| (-32000, e.to_string()))?;
            json!({ "campaign_id": env.payload.campaign_id, "expires_at": env.payload.expires_at })
        }
        "localpeer_analytics" => {
            let cid = daemon.node().channel_id();
            let summary = daemon
                .node()
                .store()
                .channel_analytics_summary(&cid)
                .unwrap_or_default();
            let peers = daemon.node().discovered_peers();
            let online_peers = peers.iter().filter(|p| p.online).count();
            let (blobs_fetched, bytes_fetched) = daemon.node().session_transfer_stats();
            json!({
                "summary": summary,
                "online_peer_count": online_peers,
                "total_peers_seen": peers.len(),
                "session_blobs_fetched": blobs_fetched,
                "session_bytes_fetched": bytes_fetched,
            })
        }
        "localpeer_vault_stats" => {
            let cid = daemon.node().channel_id();
            let summary = daemon
                .node()
                .store()
                .channel_analytics_summary(&cid)
                .unwrap_or_default();
            let (budget_bytes, auto_pin_enabled) = daemon.node().vault_settings();
            json!({
                "own_vault_bytes": summary.vault_bytes,
                "cached_fan_bytes": summary.auto_pinned_bytes,
                "cached_fan_blobs": summary.auto_pinned_blobs,
                "auto_pin_budget_bytes": budget_bytes,
                "auto_pin_enabled": auto_pin_enabled,
            })
        }
        "localpeer_live_status" => {
            let active = daemon.node().active_live_session().await;
            let tracked = daemon.node().live_streams();
            json!({
                "active_session": active,
                "tracked_streams_count": tracked.len(),
            })
        }
        "localpeer_publish_post" => {
            let title = args
                .get("title")
                .and_then(|v| v.as_str())
                .ok_or((-32602, "missing title".to_string()))?
                .to_string();
            let body_md = args
                .get("body_md")
                .and_then(|v| v.as_str())
                .ok_or((-32602, "missing body_md".to_string()))?
                .to_string();
            let tags: Vec<String> = args
                .get("tags")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            let env = daemon
                .node()
                .publish_article_post(title, body_md, tags, None)
                .await
                .map_err(|e| (-32000, e.to_string()))?;
            json!({
                "slug": env.payload.slug,
                "kind": "article",
                "blob": env.payload.renditions[0].blob.to_hex(),
            })
        }
        other => return Err((-32602, format!("unknown tool: {other}"))),
    };

    Ok(json!({
        "content": [{ "type": "text", "text": payload.to_string() }]
    }))
}
