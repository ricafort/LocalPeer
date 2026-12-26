//! Model Context Protocol (MCP) JSON-RPC 2.0 `stdio` server for `localpeerd`.
//!
//! Why MCP-first (`AGENTS.md` §1.5):
//! Lets coding agents and creator automation pipelines inspect node status, publish local
//! media files, list creations, post comments, and swap `SponsorSlotManifest` campaigns
//! cleanly via standard MCP tools (`initialize`, `tools/list`, `tools/call`) with zero GUI.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use localpeer_node::ReplicaStore;
use localpeer_proto::{ChannelId, MediaKind, SponsorSlotManifest, SponsorTarget};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

use crate::{DaemonRpc, LocalDaemon, PublishRequest};

/// Hard ceiling (2 MiB) on a single newline-delimited JSON-RPC frame over `stdin`.
/// Prevents a misbehaving or hostile MCP client from triggering unbounded RAM growth.
const MAX_MCP_LINE_BYTES: usize = 2 * 1024 * 1024;

/// Custom deserializer distinguishing an omitted `id` field (JSON-RPC notification -> `None`)
/// from an explicit `"id": null` (`Some(Value::Null)` -> request requiring a response).
fn deserialize_optional_id<'de, D>(deserializer: D) -> Result<Option<Value>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Some(Value::deserialize(deserializer)?))
}

#[derive(Deserialize)]
struct JsonRpcRequest {
    #[allow(dead_code)]
    jsonrpc: Option<String>,
    #[serde(default, deserialize_with = "deserialize_optional_id")]
    id: Option<Value>,
    method: String,
    #[serde(default)]
    params: Value,
}

/// Runs the newline-delimited JSON-RPC 2.0 MCP server over `stdin`/`stdout` with a strict
/// per-line byte ceiling (`MAX_MCP_LINE_BYTES`).
pub async fn run_stdio_server(daemon: &LocalDaemon) -> Result<(), Box<dyn std::error::Error>> {
    let stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    let mut reader = BufReader::new(stdin);
    let mut buf = Vec::with_capacity(4096);

    loop {
        buf.clear();
        // Read at most `MAX_MCP_LINE_BYTES + 1` bytes up to `\n` so an oversized frame cannot OOM.
        let mut limited = (&mut reader).take((MAX_MCP_LINE_BYTES + 1) as u64);
        let n = limited.read_until(b'\n', &mut buf).await?;
        if n == 0 {
            break;
        }
        if buf.len() > MAX_MCP_LINE_BYTES {
            // Drain the remainder of the oversized line until `\n` or EOF before replying.
            if !buf.ends_with(b"\n") {
                let mut discard = Vec::new();
                loop {
                    discard.clear();
                    let drained = (&mut reader).take(65_536).read_until(b'\n', &mut discard).await?;
                    if drained == 0 || discard.ends_with(b"\n") {
                        break;
                    }
                }
            }
            let err_resp = json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": {
                    "code": -32600,
                    "message": format!("request line exceeds {MAX_MCP_LINE_BYTES} byte limit")
                }
            });
            let mut encoded = serde_json::to_string(&err_resp)?;
            encoded.push('\n');
            stdout.write_all(encoded.as_bytes()).await?;
            stdout.flush().await?;
            continue;
        }

        let line = match std::str::from_utf8(&buf) {
            Ok(s) => s,
            Err(e) => {
                let err_resp = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("invalid utf-8: {e}") }
                });
                let mut encoded = serde_json::to_string(&err_resp)?;
                encoded.push('\n');
                stdout.write_all(encoded.as_bytes()).await?;
                stdout.flush().await?;
                continue;
            }
        };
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

    // Standard MCP lifecycle notification (`notifications/initialized`, etc.): never emit a reply.
    if req.method == "notifications/initialized" || req.method.starts_with("notifications/") {
        return None;
    }

    // JSON-RPC notifications omit `id` and expect no reply; explicit `"id": null` IS a request.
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
        "ping" => Ok(json!({})),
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
                    "name": "localpeer_set_upload_limit",
                    "description": "Set and persist the home-ISP upload bandwidth cap (`0` = unlimited). Accepts `max_upload_kbps` or `max_upload_mbps`.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "max_upload_kbps": { "type": "integer" },
                            "max_upload_mbps": { "type": "integer" }
                        }
                    }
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
                },
                {
                    "name": "localpeer_safety_block_and_report",
                    "description": "Refuse a BLAKE3 blob hash (and optional channel/pHash) locally, physically purge cached bytes from FsStore & SQLite, and return a zero-custody cryptographic metadata receipt + statutory reporting hotlines (zero media bytes).",
                    "inputSchema": {
                        "type": "object",
                        "required": ["blob_hash"],
                        "properties": {
                            "blob_hash": { "type": "string" },
                            "channel_id": { "type": "string" },
                            "reason": { "type": "string" }
                        }
                    }
                },
                {
                    "name": "localpeer_safety_scan_visual",
                    "description": "Run the 100% offline multi-frame visual NSFW / bait-and-switch scanner on a local media file (zero cloud calls; never bans accounts).",
                    "inputSchema": {
                        "type": "object",
                        "required": ["file_path"],
                        "properties": {
                            "file_path": { "type": "string" },
                            "duration_ms": { "type": "integer" },
                            "max_frames": { "type": "integer" }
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

/// Rejects publishing any file located inside the daemon's private vault directory (e.g.,
/// `identity.key`, `replica.sqlite`, `mirror_upload.json`, `safety_policy.json`, or raw blobs)
/// so a prompt-injected MCP agent cannot exfiltrate private keys to the public P2P swarm.
fn validate_publish_path_outside_vault(
    vault_dir: &Path,
    file_path: &Path,
) -> Result<PathBuf, String> {
    let canonical_file = std::fs::canonicalize(file_path)
        .map_err(|e| format!("cannot resolve publish file '{}': {e}", file_path.display()))?;
    if !canonical_file.is_file() {
        return Err(format!(
            "publish path '{}' is not a regular file",
            file_path.display()
        ));
    }
    if let Ok(canonical_vault) = std::fs::canonicalize(vault_dir)
        && canonical_file.starts_with(&canonical_vault)
    {
        return Err(
            "refused to publish a file inside the private LocalPeer vault directory (protects identity.key and secret configs)"
                .to_string(),
        );
    }
    Ok(canonical_file)
}

fn mcp_tool_error(msg: String) -> Value {
    json!({
        "isError": true,
        "content": [{ "type": "text", "text": msg }]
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
            let st = match daemon.status().await {
                Ok(s) => s,
                Err(e) => return Ok(mcp_tool_error(e.to_string())),
            };
            json!({
                "channel_id": st.channel_id.to_hex(),
                "handle": st.handle,
                "http_gateway_url": st.http_gateway_url,
                "auto_pin_budget_bytes": st.auto_pin_budget_bytes,
                "max_upload_kbps": daemon.node().max_upload_kbps(),
                "bytes_uploaded": daemon.node().bytes_uploaded(),
            })
        }
        "localpeer_list_creations" => {
            let cid = daemon.node().channel_id();
            let list = match daemon.node().store().list_creations(&cid).await {
                Ok(l) => l,
                Err(e) => return Ok(mcp_tool_error(e.to_string())),
            };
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
            let safe_path = match validate_publish_path_outside_vault(
                daemon.node().data_dir(),
                Path::new(file_path),
            ) {
                Ok(p) => p,
                Err(msg) => return Ok(mcp_tool_error(msg)),
            };
            let env = match daemon
                .publish(PublishRequest {
                    file_path: safe_path,
                    title: title.to_string(),
                    description_md,
                    kind: MediaKind::Video,
                    slug: None,
                })
                .await
            {
                Ok(e) => e,
                Err(e) => return Ok(mcp_tool_error(e.to_string())),
            };
            let blob_hex = env
                .payload
                .renditions
                .first()
                .map(|r| r.blob.to_hex())
                .unwrap_or_default();
            json!({
                "slug": env.payload.slug,
                "blob": blob_hex,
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
            let env = match daemon
                .post_comment(author, slug.to_string(), body_md.to_string())
                .await
            {
                Ok(e) => e,
                Err(e) => return Ok(mcp_tool_error(e.to_string())),
            };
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

            let env = match daemon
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
            {
                Ok(e) => e,
                Err(e) => return Ok(mcp_tool_error(e.to_string())),
            };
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
        "localpeer_set_upload_limit" => {
            let kbps = match (
                args.get("max_upload_kbps").and_then(|v| v.as_u64()),
                args.get("max_upload_mbps").and_then(|v| v.as_u64()),
            ) {
                (Some(k), _) => k,
                (None, Some(m)) => m.saturating_mul(1_000),
                (None, None) => {
                    return Err((
                        -32602,
                        "provide max_upload_kbps or max_upload_mbps (0 = unlimited)".to_string(),
                    ));
                }
            };
            if let Err(e) = daemon.node().set_max_upload_kbps(kbps) {
                return Ok(mcp_tool_error(e.to_string()));
            }
            json!({
                "max_upload_kbps": kbps,
                "max_upload_mbps": kbps / 1_000,
                "bytes_uploaded": daemon.node().bytes_uploaded(),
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
            let env = match daemon
                .node()
                .publish_article_post(title, body_md, tags, None)
                .await
            {
                Ok(e) => e,
                Err(e) => return Ok(mcp_tool_error(e.to_string())),
            };
            let blob_hex = env
                .payload
                .renditions
                .first()
                .map(|r| r.blob.to_hex())
                .unwrap_or_default();
            json!({
                "slug": env.payload.slug,
                "kind": "article",
                "blob": blob_hex,
            })
        }
        "localpeer_safety_scan_visual" => {
            let raw_path = args
                .get("file_path")
                .and_then(|v| v.as_str())
                .ok_or((-32602, "missing file_path".to_string()))?;
            let safe_path = match validate_publish_path_outside_vault(
                daemon.node().data_dir(),
                Path::new(raw_path),
            ) {
                Ok(p) => p,
                Err(msg) => return Ok(mcp_tool_error(msg)),
            };
            let duration_ms = args.get("duration_ms").and_then(|v| v.as_u64());
            let max_frames = args
                .get("max_frames")
                .and_then(|v| v.as_u64())
                .unwrap_or(8) as usize;
            let dummy = localpeer_proto::BlobHash::of_bytes(raw_path.as_bytes());
            match localpeer_ai::scan_media_file_visual_nsfw(dummy, &safe_path, duration_ms, max_frames).await {
                Ok((report, labels)) => json!({
                    "ok": true,
                    "report": report,
                    "advisory_labels": labels,
                    "recommended_tag": if report.flagged { Some("#nsfw") } else { None },
                }),
                Err(e) => return Ok(mcp_tool_error(e.to_string())),
            }
        }
        "localpeer_safety_block_and_report" => {
            let blob_raw = args
                .get("blob_hash")
                .and_then(|v| v.as_str())
                .ok_or((-32602, "missing blob_hash".to_string()))?;
            let bh = match localpeer_proto::BlobHash::from_hex(blob_raw.trim()) {
                Ok(b) => b,
                Err(e) => return Ok(mcp_tool_error(format!("invalid blob_hash: {e}"))),
            };
            let mut policy = daemon.node().load_safety_policy();
            let b_hex = bh.to_hex();
            let ob_hex = localpeer_proto::opaque_deny_hash_blob(&bh).to_hex();
            if !policy.refused_blobs.contains(&b_hex) {
                policy.refused_blobs.push(b_hex.clone());
            }
            if !policy.refused_opaque_blobs.contains(&ob_hex) {
                policy.refused_opaque_blobs.push(ob_hex.clone());
            }

            let mut ch_hex_opt = None;
            let mut och_hex_opt = None;
            if let Some(ch_raw) = args
                .get("channel_id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                match ChannelId::from_hex(ch_raw) {
                    Ok(ch) => {
                        let ch_hex = ch.to_hex();
                        if !policy.muted_channels.contains(&ch_hex) {
                            policy.muted_channels.push(ch_hex.clone());
                        }
                        och_hex_opt = Some(localpeer_proto::opaque_deny_hash_channel(&ch).to_hex());
                        ch_hex_opt = Some(ch_hex);
                    }
                    Err(e) => return Ok(mcp_tool_error(format!("invalid channel_id: {e}"))),
                }
            }
            if let Err(e) = daemon.node().save_safety_policy(&policy) {
                return Ok(mcp_tool_error(e.to_string()));
            }
            let (disk_purged, scrubbed) = match daemon.node().purge_refused_blob(bh).await {
                Ok(r) => r,
                Err(e) => return Ok(mcp_tool_error(e.to_string())),
            };
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let reason = args
                .get("reason")
                .and_then(|v| v.as_str())
                .unwrap_or("Blocked & purged via MCP safety tool")
                .to_string();
            let receipt = localpeer_proto::ZeroCustodyEvidenceReceipt {
                schema: "localpeer/zero-custody-safety-evidence/v1".to_string(),
                zero_media_bytes_policy:
                    "ZERO media bytes or thumbnails included. Submit hashes directly to statutory authorities.".to_string(),
                reported_at_unix: now,
                blob_hash_blake3: b_hex,
                opaque_badbits_hash: ob_hex,
                channel_id_ed25519: ch_hex_opt,
                opaque_channel_hash: och_hex_opt,
                slug: scrubbed.first().map(|(_, s)| s.clone()),
                provenance_phash: None,
                frame_phashes: Vec::new(),
                reason,
                local_disk_purged: disk_purged,
                official_hotlines: localpeer_proto::official_illegal_content_hotlines(),
            };
            serde_json::to_value(receipt).unwrap_or_else(|_| json!({}))
        }
        other => return Err((-32602, format!("unknown tool: {other}"))),
    };

    Ok(json!({
        "content": [{ "type": "text", "text": payload.to_string() }]
    }))
}
