//! Social, playlists, sponsors, live streaming / RTMP ingest, memberships, analytics & local AI Studio endpoints.

#![allow(unused_imports)]
use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::path::{Path as StdPath, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Json, Response};
use axum::routing::{get, post};
use futures_util::StreamExt;
use localpeer_ai::{
    AdvisoryLabeler, CaptionGenerator, ChapterSuggester, HeuristicAdvisoryLabeler,
    HeuristicChapterSuggester, SearchIndex, TantivySearchIndex, WhisperCliCaptionGenerator,
    extract_plain_transcript, format_chapters_text, probe_local_whisper,
};
use localpeer_bridge::{
    ImportedSubscription, ResumableUploadClient, RssPoller, SubscriptionImporter,
    SyndicationRequest, SyndicationTarget, TakeoutImporter, UnauthenticatedAtomPoller,
    UniversalSubscriptionImporter, ZipTakeoutImporter, build_nip71_video_event, sha256_hex,
};
use localpeer_media::{
    DefaultPerceptualHasher, EncodeProfile, FfmpegLiveIngest, FfmpegMediaPipeline,
    LiveIngestConfig, MediaPipeline, PerceptualHasher,
};
use localpeer_node::{
    DiscoveryNotification, NodeError, ProvenanceRecord, ProvenanceRegistry, ProvenanceVerdict,
    ReplicaStore, node::parse_peer_target,
};
use localpeer_proto::{
    BlobHash, ChannelId, ChapterSegment, CreationManifest, CreationRef, MediaKind, PaymentMethod,
    SignedEnvelope, SponsorSlotManifest, SponsorTarget, decode_recovery_key,
    derive_identity_from_passphrase, format_handle, parse_dns_txt_record,
};
use localpeerd::{DaemonRpc, LocalDaemon};
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;
use tokio::sync::RwLock;
use crate::*;
use crate::dto::*;
use crate::middleware::*;
use crate::persistence::*;
use crate::routes::network_sync::*;
use crate::routes::safety_wot::*;
use crate::routes::studio_core::*;

pub(crate) async fn api_subscribe(
    State(state): State<Arc<UiState>>,
    Json(body): Json<SubscribeBody>,
) -> impl IntoResponse {
    let (channel, addr) = match parse_peer_target(&body.peer_ticket) {
        Ok(parsed) => parsed,
        Err(e) => return (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    };
    match state
        .daemon
        .node()
        .subscribe_and_sync(channel, addr, body.auto_pin)
        .await
    {
        Ok(summary) => {
            if let Ok(list) = state.daemon.node().store().list_creations(&channel).await {
                for env in list {
                    let _ = state
                        .search
                        .index_creation(env.author, &env.payload, None)
                        .await;
                }
            }
            // Emit a signed, Micro-PoW verified public subscription receipt unless viewer chose Private Subscribe.
            let receipt_synced = if !body.private_only && channel != state.daemon.node().channel_id() {
                state
                    .daemon
                    .node()
                    .publish_subscription_receipt(channel, true)
                    .await
                    .map(|(_, synced)| synced)
                    .unwrap_or(false)
            } else {
                false
            };
            let subscriber_count = state
                .daemon
                .node()
                .store()
                .count_subscribers(&channel)
                .unwrap_or(0);
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "channel_id": channel.to_hex(),
                    "records_ingested": summary.records_ingested,
                    "blobs_pinned": summary.blobs_pinned,
                    "private_only": body.private_only,
                    "receipt_synced": receipt_synced,
                    "subscriber_count": subscriber_count,
                })),
            )
                .into_response()
        }
        Err(e) => (StatusCode::BAD_GATEWAY, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct UnsubscribeBody {
    pub(crate) channel_id: String,
    #[serde(default = "default_true")]
    pub(crate) send_receipt: bool,
}

pub(crate) async fn api_unsubscribe(
    State(state): State<Arc<UiState>>,
    Json(body): Json<UnsubscribeBody>,
) -> impl IntoResponse {
    let Ok(channel) = ChannelId::from_hex(body.channel_id.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid channel_id").into_response();
    };
    match state
        .daemon
        .node()
        .unsubscribe_channel(channel, body.send_receipt)
        .await
    {
        Ok(synced) => {
            let subscriber_count = state
                .daemon
                .node()
                .store()
                .count_subscribers(&channel)
                .unwrap_or(0);
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "channel_id": channel.to_hex(),
                    "receipt_synced": synced,
                    "subscriber_count": subscriber_count,
                })),
            )
                .into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

/// Lists active cryptographically verified public subscribers to the local creator's channel.
pub(crate) async fn api_subscribers(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let self_ch = state.daemon.node().channel_id();
    let store = state.daemon.node().store();
    let total = store.count_subscribers(&self_ch).unwrap_or(0);
    let rows = store.list_subscribers(&self_ch, 200).unwrap_or_default();
    let meta_map = build_visual_meta_map(&state).await;
    let peers = state.daemon.node().discovered_peers();

    let mut items = Vec::with_capacity(rows.len());
    for (sub_ch, ts) in rows {
        let hex = sub_ch.to_hex();
        let peer_info = peers.iter().find(|p| p.channel_id == sub_ch);
        let vm = meta_map.get(&sub_ch);
        let handle = vm
            .map(|m| m.handle.clone())
            .or_else(|| peer_info.and_then(|p| p.handle.clone()))
            .unwrap_or_else(|| format!("{}…", &hex[..12]));
        let display_name = peer_info
            .and_then(|p| p.display_name.clone())
            .unwrap_or_else(|| handle.clone());
        let avatar_url = vm.and_then(|m| m.avatar_url.clone()).or_else(|| {
            peer_info
                .and_then(|p| p.avatar_blob)
                .map(|b| format!("/api/thumb/{}/{}", hex, b.to_hex()))
        });
        items.push(serde_json::json!({
            "channel_id": hex,
            "handle": handle,
            "display_name": display_name,
            "avatar_url": avatar_url,
            "online": peer_info.is_some_and(|p| p.online),
            "subscribed_at": ts,
        }));
    }

    Json(serde_json::json!({
        "total_subscribers": total,
        "subscribers": items,
    }))
    .into_response()
}

#[derive(Deserialize)]
pub(crate) struct ImportSubsBody {
    pub(crate) content: String,
}

pub(crate) async fn api_import_subscriptions(
    State(state): State<Arc<UiState>>,
    Json(body): Json<ImportSubsBody>,
) -> impl IntoResponse {
    let importer = UniversalSubscriptionImporter::new();
    match importer.import_subscriptions(body.content.as_bytes()) {
        Ok(parsed) => {
            let count = parsed.len();
            let (total, snapshot) = {
                let mut guard = state.imported_subs.write().await;
                for item in parsed {
                    if !guard
                        .iter()
                        .any(|e| e.external_channel_id == item.external_channel_id)
                    {
                        guard.push(item);
                    }
                }
                (guard.len(), guard.clone())
            };
            let _ = save_imported_subscriptions(state.daemon.node().data_dir(), &snapshot);
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "imported": count,
                    "total": total,
                })),
            )
                .into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

pub(crate) async fn api_social(
    State(state): State<Arc<UiState>>,
    Path((creator_hex, slug)): Path<(String, String)>,
) -> impl IntoResponse {
    let Ok(channel) = ChannelId::from_hex(&creator_hex) else {
        return (StatusCode::BAD_REQUEST, "invalid creator hex").into_response();
    };

    if channel != state.daemon.node().channel_id() {
        let _ = state.daemon.node().sync_channel_social(channel).await;
    }

    let meta_map = build_visual_meta_map(&state).await;
    let mod_list = state
        .daemon
        .node()
        .store()
        .get_thread_moderation(&channel, &slug)
        .ok()
        .flatten()
        .map(|e| e.payload);

    let pinned_id = mod_list.as_ref().and_then(|m| m.pinned_comment);
    let hearted = mod_list
        .as_ref()
        .map(|m| m.hearted_comments.clone())
        .unwrap_or_default();
    let hidden = mod_list
        .as_ref()
        .map(|m| m.hidden_comments.clone())
        .unwrap_or_default();

    let self_ch = state.daemon.node().channel_id();
    let subs: HashSet<ChannelId> = state
        .daemon
        .node()
        .store()
        .list_subscriptions()
        .await
        .unwrap_or_default()
        .into_iter()
        .collect();
    let labeler = HeuristicAdvisoryLabeler;

    let safety_policy = state.daemon.node().load_safety_policy();
    let hide_comments_family =
        safety_policy.family_mode_enabled && safety_policy.family_hide_comments;

    let raw_comments = if hide_comments_family {
        Vec::new()
    } else {
        state
            .daemon
            .node()
            .store()
            .list_comments(&channel, &slug)
            .await
            .unwrap_or_default()
    };
    let mut comments = Vec::with_capacity(raw_comments.len());
    for c in raw_comments {
        let cid = c.payload.comment_id;
        let author_hex = c.author.to_hex();
        let (author_handle, author_avatar_url) = match meta_map.get(&c.author) {
            Some(m) => (m.handle.clone(), m.avatar_url.clone()),
            None => (format!("{}…", &author_hex[..12]), None),
        };
        let is_channel_owner = localpeer_proto::is_channel_owner_comment(&c.author, &channel);
        // Non-ban invariant: direct subscriptions & channel owner ALWAYS bypass heuristic spam filters.
        let advisory_labels: Vec<String> =
            if is_channel_owner || c.author == self_ch || subs.contains(&c.author) {
                vec![]
            } else {
                labeler
                    .classify(cid, &c.payload.body_md)
                    .await
                    .unwrap_or_default()
                    .into_iter()
                    .map(|l| l.label)
                    .collect()
            };
        comments.push(serde_json::json!({
            "comment_id": cid.to_hex(),
            "parent_id": c.payload.parent_id.map(|p| p.to_hex()),
            "author": author_hex,
            "author_handle": author_handle,
            "author_avatar_url": author_avatar_url,
            "is_channel_owner": is_channel_owner,
            "body_md": c.payload.body_md,
            "created_at": c.created_at,
            "pinned": pinned_id == Some(cid),
            "hearted": hearted.contains(&cid),
            "hidden": hidden.contains(&cid),
            "advisory_labels": advisory_labels,
        }));
    }

    comments.sort_by(|a, b| {
        let pa = a["pinned"].as_bool().unwrap_or(false);
        let pb = b["pinned"].as_bool().unwrap_or(false);
        pb.cmp(&pa)
    });

    let (likes, dislikes) = state
        .daemon
        .node()
        .store()
        .reaction_tally(&channel, &slug)
        .unwrap_or((0, 0));

    let now = unix_now();
    let mut sponsors: Vec<SponsorDto> = state
        .daemon
        .node()
        .store()
        .active_sponsor_slots(&channel, &slug, now)
        .await
        .unwrap_or_default()
        .iter()
        .map(|s| sponsor_to_dto(s, now))
        .collect();
    // Show video-specific targeted sponsors ahead of catalog-wide fallback banners.
    sponsors.sort_by_key(|s| if s.target_mode == "slugs" { 0u8 } else { 1u8 });

    let payment_links: Vec<PaymentLinkDto> = state
        .daemon
        .node()
        .store()
        .get_channel_profile(&channel)
        .await
        .ok()
        .flatten()
        .map(|p| p.payload.payment_links.iter().map(payment_to_dto).collect())
        .unwrap_or_default();

    let view_stats = state
        .daemon
        .node()
        .store()
        .video_view_stats(&channel, &slug)
        .unwrap_or_default();

    Json(serde_json::json!({
        "likes": likes,
        "dislikes": dislikes,
        "views": view_stats,
        "comments": comments,
        "active_sponsors": if hide_comments_family { Vec::new() } else { sponsors },
        "payment_links": if hide_comments_family { Vec::new() } else { payment_links },
        "is_owner": channel == state.daemon.node().channel_id(),
        "family_mode_enabled": safety_policy.family_mode_enabled,
        "comments_disabled_by_family_mode": hide_comments_family,
    }))
    .into_response()
}

#[derive(Deserialize)]
pub(crate) struct CommentBody {
    pub(crate) creator: String,
    pub(crate) slug: String,
    pub(crate) body_md: String,
    #[serde(default)]
    pub(crate) parent_id: Option<String>,
}

pub(crate) async fn api_comment(
    State(state): State<Arc<UiState>>,
    Json(body): Json<CommentBody>,
) -> impl IntoResponse {
    let Ok(channel) = ChannelId::from_hex(&body.creator) else {
        return (StatusCode::BAD_REQUEST, "invalid creator hex").into_response();
    };
    let text = body.body_md.trim().to_string();
    if text.is_empty() || text.len() > MAX_COMMENT_BYTES {
        return (StatusCode::BAD_REQUEST, "comment must be 1..4096 bytes").into_response();
    }
    let parent = match body.parent_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(hex) => match BlobHash::from_hex(hex) {
            Ok(h) => Some(h),
            Err(_) => return (StatusCode::BAD_REQUEST, "invalid parent_id hex").into_response(),
        },
        None => None,
    };

    match state
        .daemon
        .node()
        .post_comment_and_sync_with_parent(channel, body.slug, text, parent)
        .await
    {
        Ok((env, synced)) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "comment_id": env.payload.comment_id.to_hex(),
                "synced_to_creator": synced,
            })),
        )
            .into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct ReactBody {
    pub(crate) creator: String,
    pub(crate) slug: String,
    pub(crate) vote: i8,
}

pub(crate) async fn api_react(
    State(state): State<Arc<UiState>>,
    Json(body): Json<ReactBody>,
) -> impl IntoResponse {
    let Ok(channel) = ChannelId::from_hex(&body.creator) else {
        return (StatusCode::BAD_REQUEST, "invalid creator hex").into_response();
    };
    match state
        .daemon
        .node()
        .post_reaction_and_sync(channel, body.slug, body.vote)
        .await
    {
        Ok((_, synced)) => (
            StatusCode::OK,
            Json(serde_json::json!({ "synced_to_creator": synced })),
        )
            .into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

pub(crate) async fn api_inbox(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let self_ch = state.daemon.node().channel_id();
    let meta_map = build_visual_meta_map(&state).await;
    let creations: HashMap<String, String> = state
        .daemon
        .node()
        .store()
        .list_creations(&self_ch)
        .await
        .unwrap_or_default()
        .into_iter()
        .map(|e| (e.payload.slug, e.payload.title))
        .collect();

    let comments = state
        .daemon
        .node()
        .store()
        .list_all_comments_for_channel(&self_ch, 100)
        .unwrap_or_default();

    let mut items = Vec::with_capacity(comments.len());
    for c in comments {
        let slug = &c.payload.creation_slug;
        let mod_list = state
            .daemon
            .node()
            .store()
            .get_thread_moderation(&self_ch, slug)
            .ok()
            .flatten()
            .map(|e| e.payload);
        let cid = c.payload.comment_id;
        let author_hex = c.author.to_hex();
        let author_handle = meta_map
            .get(&c.author)
            .map(|m| m.handle.clone())
            .unwrap_or_else(|| format!("{}…", &author_hex[..12]));
        items.push(serde_json::json!({
            "comment_id": cid.to_hex(),
            "creation_slug": slug,
            "creation_title": creations.get(slug).cloned().unwrap_or_else(|| slug.clone()),
            "author": author_hex,
            "author_handle": author_handle,
            "body_md": c.payload.body_md,
            "created_at": c.created_at,
            "pinned": mod_list.as_ref().and_then(|m| m.pinned_comment) == Some(cid),
            "hearted": mod_list.as_ref().is_some_and(|m| m.hearted_comments.contains(&cid)),
            "hidden": mod_list.as_ref().is_some_and(|m| m.hidden_comments.contains(&cid)),
        }));
    }

    Json(serde_json::json!({ "comments": items })).into_response()
}

#[derive(Deserialize)]
pub(crate) struct ModerateBody {
    pub(crate) creation_slug: String,
    pub(crate) comment_id: String,
    pub(crate) action: String,
}

pub(crate) async fn api_moderate(
    State(state): State<Arc<UiState>>,
    Json(body): Json<ModerateBody>,
) -> impl IntoResponse {
    let Ok(cid) = BlobHash::from_hex(body.comment_id.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid comment_id hex").into_response();
    };
    match state
        .daemon
        .node()
        .moderate_comment(body.creation_slug, cid, body.action.trim())
        .await
    {
        Ok(_) => StatusCode::OK.into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

pub(crate) async fn api_analytics(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let self_ch = state.daemon.node().channel_id();
    let summary = state
        .daemon
        .node()
        .store()
        .channel_analytics_summary(&self_ch)
        .unwrap_or_default();
    let (session_blobs_fetched, session_bytes_fetched) =
        state.daemon.node().session_transfer_stats();
    let peers = state.daemon.node().discovered_peers();
    let online_peer_count = peers.iter().filter(|p| p.online).count();

    let creations = state
        .daemon
        .node()
        .store()
        .list_creations(&self_ch)
        .await
        .unwrap_or_default();

    let mut per_video = Vec::with_capacity(creations.len());
    for env in creations {
        let slug = &env.payload.slug;
        let (likes, dislikes) = state
            .daemon
            .node()
            .store()
            .reaction_tally(&self_ch, slug)
            .unwrap_or((0, 0));
        let comments = state
            .daemon
            .node()
            .store()
            .list_comments(&self_ch, slug)
            .await
            .map(|v| v.len())
            .unwrap_or(0);
        let byte_len: u64 = env.payload.renditions.iter().map(|r| r.byte_len).sum();
        let view_stats = state
            .daemon
            .node()
            .store()
            .video_view_stats(&self_ch, slug)
            .unwrap_or_default();
        let thumb_url = env
            .payload
            .thumbnail_blob
            .map(|tb| format!("/api/thumb/{}/{}", self_ch.to_hex(), tb.to_hex()));
        per_video.push(serde_json::json!({
            "slug": slug,
            "title": env.payload.title,
            "thumbnail_url": thumb_url,
            "byte_len": byte_len,
            "views": view_stats.total_views,
            "direct_p2p_streams": view_stats.direct_p2p_streams,
            "swarm_views": view_stats.swarm_views,
            "web_portal_views": view_stats.web_portal_views,
            "outbound_bytes_seeded": view_stats.outbound_bytes_seeded,
            "likes": likes,
            "dislikes": dislikes,
            "comments": comments,
            "published_at": env.payload.published_at,
        }));
    }

    let ep_addr = state.daemon.node().endpoint_addr();
    let local_addrs: Vec<String> = ep_addr.ip_addrs().map(|a| a.to_string()).collect();
    let relay_urls: Vec<String> = ep_addr.relay_urls().map(|u| u.to_string()).collect();
    let (vault_budget_bytes, auto_pin_enabled) = state.daemon.node().vault_settings();
    let mut lan_mdns = 0usize;
    let mut gossip = 0usize;
    let mut dht = 0usize;
    let mut bootstrap = 0usize;
    let mut other_src = 0usize;
    for p in &peers {
        match p.source.as_str() {
            "lan-mdns" => lan_mdns += 1,
            "gossip" => gossip += 1,
            "dht" => dht += 1,
            "bootstrap" => bootstrap += 1,
            _ => other_src += 1,
        }
    }

    Json(serde_json::json!({
        "summary": summary,
        "online_peer_count": online_peer_count,
        "total_peers_seen": peers.len(),
        "session_blobs_fetched": session_blobs_fetched,
        "session_bytes_fetched": session_bytes_fetched,
        "per_video": per_video,
        "swarm_health": {
            "endpoint_id": ep_addr.id.to_string(),
            "local_addrs": local_addrs,
            "relay_urls": relay_urls,
            "public_discovery": state.daemon.node().is_public_discovery_enabled(),
            "vault_budget_bytes": vault_budget_bytes,
            "auto_pin_enabled": auto_pin_enabled,
            "peers_by_source": {
                "lan_mdns": lan_mdns,
                "gossip": gossip,
                "dht": dht,
                "bootstrap": bootstrap,
                "other": other_src,
            },
        },
    }))
    .into_response()
}

#[derive(Deserialize)]
pub(crate) struct SponsorBody {
    pub(crate) campaign_id: Option<String>,
    pub(crate) sponsor_name: String,
    pub(crate) cta_title: String,
    pub(crate) cta_url: String,
    pub(crate) promo_code: Option<String>,
    /// Targeting scope: `"all"` (entire catalog), `"slugs"` (picked videos), or `"tag"` (videos matching `#topic`).
    pub(crate) target_mode: Option<String>,
    pub(crate) target_slugs: Option<Vec<String>>,
    pub(crate) target_tag: Option<String>,
    /// Campaign duration in days (clamped to `1..=365`, defaults to `30`).
    pub(crate) duration_days: Option<u64>,
    /// When `true` (default), appends standard UTM parameters for brand-side conversion verification.
    pub(crate) append_utm: Option<bool>,
}

pub(crate) async fn api_sponsor(
    State(state): State<Arc<UiState>>,
    Json(body): Json<SponsorBody>,
) -> impl IntoResponse {
    if !is_safe_external_url(&body.cta_url) {
        return (
            StatusCode::BAD_REQUEST,
            "sponsor CTA URL must start with https:// or http://",
        )
            .into_response();
    }
    let sponsor_name: String = body.sponsor_name.trim().chars().take(80).collect();
    if sponsor_name.is_empty() {
        return (StatusCode::BAD_REQUEST, "sponsor name is required").into_response();
    }
    let cta_title: String = body.cta_title.trim().chars().take(140).collect();
    if cta_title.is_empty() {
        return (StatusCode::BAD_REQUEST, "offer headline is required").into_response();
    }

    let now = unix_now();
    let self_ch = state.daemon.node().channel_id();
    let existing_slots = state
        .daemon
        .node()
        .store()
        .list_all_sponsor_slots(&self_ch)
        .await
        .unwrap_or_default();

    let campaign_id = body
        .campaign_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(64).collect::<String>())
        .unwrap_or_else(|| {
            // Include a short brand slug alongside the timestamp so two sponsors created
            // back-to-back within the same second never collide on `campaign_id`.
            let slug: String = sponsor_name
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .map(|c| c.to_ascii_lowercase())
                .take(18)
                .collect();
            let ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis())
                .unwrap_or(now as u128 * 1000);
            format!(
                "camp-{}-{ms}",
                if slug.is_empty() { "sponsor" } else { slug.as_str() }
            )
        });

    // Ensure monotonic `seq` so editing an existing campaign always supersedes prior copies across peers.
    let next_seq = existing_slots
        .iter()
        .find(|s| s.payload.campaign_id == campaign_id)
        .map(|s| s.payload.seq.saturating_add(1).max(now))
        .unwrap_or(now);

    let mode = body
        .target_mode
        .as_deref()
        .unwrap_or("all")
        .trim()
        .to_ascii_lowercase();
    let target = match mode.as_str() {
        "slugs" => {
            let slugs: Vec<String> = body
                .target_slugs
                .unwrap_or_default()
                .into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if slugs.is_empty() {
                return (
                    StatusCode::BAD_REQUEST,
                    "select at least one video when targeting specific videos",
                )
                    .into_response();
            }
            SponsorTarget::Slugs(slugs)
        }
        "tag" => {
            let wanted_tag = body
                .target_tag
                .as_deref()
                .unwrap_or("")
                .trim()
                .trim_start_matches('#')
                .to_ascii_lowercase();
            if wanted_tag.is_empty() {
                return (
                    StatusCode::BAD_REQUEST,
                    "enter a #topic tag to target matching videos",
                )
                    .into_response();
            }
            // Resolve matching slugs locally so existing wire schema (`SponsorTarget::Slugs`) works seamlessly.
            let creations = state
                .daemon
                .node()
                .store()
                .list_creations(&self_ch)
                .await
                .unwrap_or_default();
            let matched: Vec<String> = creations
                .into_iter()
                .filter(|env| {
                    env.payload.tags.iter().any(|t| {
                        t.trim()
                            .trim_start_matches('#')
                            .eq_ignore_ascii_case(&wanted_tag)
                    })
                })
                .map(|env| env.payload.slug)
                .collect();
            if matched.is_empty() {
                return (
                    StatusCode::BAD_REQUEST,
                    format!("no videos in your catalog are tagged #{wanted_tag}"),
                )
                    .into_response();
            }
            SponsorTarget::Slugs(matched)
        }
        _ => SponsorTarget::AllCatalog,
    };

    let duration_days = body.duration_days.unwrap_or(30).clamp(1, 365);
    let final_url = if body.append_utm.unwrap_or(true) {
        append_utm_params(&body.cta_url, &sponsor_name)
    } else {
        body.cta_url.trim().to_string()
    };

    let manifest = SponsorSlotManifest {
        campaign_id,
        target,
        sponsor_name,
        clip_blob: None,
        insert_at_chapter_index: None,
        insert_at_ms: None,
        cta_title,
        cta_url: final_url,
        promo_code: body
            .promo_code
            .map(|c| c.trim().chars().take(40).collect::<String>())
            .filter(|c| !c.is_empty()),
        active_from: now.saturating_sub(5),
        expires_at: now + duration_days * 24 * 3600,
        seq: next_seq,
    };
    match state.daemon.set_sponsor_slot(manifest).await {
        Ok(env) => Json(sponsor_to_dto(&env, now)).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct EndSponsorBody {
    pub(crate) campaign_id: String,
}

/// Cryptographically ends an active sponsor campaign across all peers by publishing an updated
/// manifest with `expires_at = now` and an incremented monotonic `seq`.
pub(crate) async fn api_sponsor_end(
    State(state): State<Arc<UiState>>,
    Json(body): Json<EndSponsorBody>,
) -> impl IntoResponse {
    let cid = body.campaign_id.trim();
    if cid.is_empty() {
        return (StatusCode::BAD_REQUEST, "campaign_id is required").into_response();
    }
    let self_ch = state.daemon.node().channel_id();
    let existing = state
        .daemon
        .node()
        .store()
        .list_all_sponsor_slots(&self_ch)
        .await
        .unwrap_or_default()
        .into_iter()
        .find(|s| s.payload.campaign_id == cid);

    let Some(env) = existing else {
        return (StatusCode::NOT_FOUND, "sponsor campaign not found").into_response();
    };
    let now = unix_now();
    let mut updated = env.payload;
    updated.expires_at = now;
    updated.seq = updated.seq.saturating_add(1).max(now);
    match state.daemon.set_sponsor_slot(updated).await {
        Ok(signed) => Json(sponsor_to_dto(&signed, now)).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

/// Builds a 100%-local Sponsor Media Kit & Local-LLM pitch prompt from the creator's vault.
///
/// Why: Brands verify clicks and conversions directly via UTM links & promo codes (zero viewer
/// spyware, zero click fraud), while the creator's own local LLM (Ollama / MCP) uses this clean
/// inventory snapshot to price sponsorships, match back-catalog topics, and analyze ROI privately.
pub(crate) async fn api_earn_media_kit(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let status = match state.daemon.status().await {
        Ok(s) => s,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };
    let self_ch = status.channel_id;
    let now = unix_now();
    let store = state.daemon.node().store();

    let profile = store.get_channel_profile(&self_ch).await.ok().flatten();
    let display_name = profile
        .as_ref()
        .map(|p| p.payload.display_name.clone())
        .unwrap_or_else(|| status.handle.clone());
    let vanity_domain = profile
        .as_ref()
        .and_then(|p| p.payload.vanity_domain.clone());
    let verified_domain = state
        .verified_domains
        .read()
        .await
        .get(&self_ch)
        .cloned();
    let payment_links_count = profile
        .as_ref()
        .map(|p| p.payload.payment_links.len())
        .unwrap_or(0);

    let creations = store.list_creations(&self_ch).await.unwrap_or_default();
    let mut topic_counts: std::collections::BTreeMap<String, usize> =
        std::collections::BTreeMap::new();
    let mut total_duration_ms: u64 = 0;
    let mut total_likes: u64 = 0;
    let mut total_comments: usize = 0;
    for env in &creations {
        total_duration_ms = total_duration_ms.saturating_add(env.payload.duration_ms.unwrap_or(0));
        for t in &env.payload.tags {
            let norm = t.trim().trim_start_matches('#').to_ascii_lowercase();
            if !norm.is_empty() {
                *topic_counts.entry(norm).or_insert(0) += 1;
            }
        }
        if let Ok((likes, _)) = store.reaction_tally(&self_ch, &env.payload.slug) {
            total_likes = total_likes.saturating_add(likes);
        }
        if let Ok(cmts) = store.list_comments(&self_ch, &env.payload.slug).await {
            total_comments = total_comments.saturating_add(cmts.len());
        }
    }

    let mut top_topics: Vec<(String, usize)> = topic_counts.into_iter().collect();
    top_topics.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    let all_sponsors = store
        .list_all_sponsor_slots(&self_ch)
        .await
        .unwrap_or_default();
    let active_sponsor_count = all_sponsors
        .iter()
        .filter(|s| now >= s.payload.active_from && now < s.payload.expires_at)
        .count();
    let summary = store.channel_analytics_summary(&self_ch).unwrap_or_default();
    let online_peers = state
        .daemon
        .node()
        .discovered_peers()
        .into_iter()
        .filter(|p| p.online)
        .count();

    let topics_md = if top_topics.is_empty() {
        "- General / Uncategorized".to_string()
    } else {
        top_topics
            .iter()
            .take(10)
            .map(|(tag, count)| format!("- `#{tag}` — {count} video(s) available for targeted sponsor slots"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let domain_line = verified_domain
        .as_deref()
        .or(vanity_domain.as_deref())
        .map(|d| format!("- **Verified Domain:** `{d}`\n"))
        .unwrap_or_default();
    let total_minutes = total_duration_ms / 60_000;

    let seeded_out_mb = summary.total_outbound_bytes_seeded as f64 / (1024.0 * 1024.0);
    let markdown = format!(
        "# Sponsor Media Kit — {display_name} ({handle})\n\n\
         {domain_line}\
         - **Channel ID:** `{channel_id}`\n\
         - **Direct Catalog Inventory:** {video_count} videos ({total_minutes} total minutes)\n\
         - **Honest 3-Tier Views:** {total_views} total views (Direct P2P: {direct_p2p} · 30s PoW Swarm: {swarm_views} · Web Portal: {web_views}) · {seeded_out_mb:.1} MB seeded outbound\n\
         - **Verified Public Subscribers:** {total_subscribers} (Ed25519 + BLAKE3 Micro-PoW verified)\n\
         - **Community Engagement:** {total_likes} likes · {total_comments} comments · {online_peers} active swarm peers\n\
         - **Active Sponsor Slots:** {active_sponsor_count} (0% platform cut · hot-swappable across back catalog)\n\
         - **Direct Tip Methods Configured:** {payment_links_count}\n\n\
         ## Targetable `#Topic` Inventory (Available for Multi-Sponsor Bundles)\n\
         {topics_md}\n\n\
         ## How Sponsorship Attribution Works (100% Fraud-Proof & Privacy-First)\n\
         - **Clicks & Conversions:** Verified directly on your brand's analytics/checkout server using your **Unique UTM Link** (`?utm_source=localpeer&utm_medium=creator&utm_campaign=...`) and **Unique Promo Code**.\n\
         - **Zero Ad-Block Loss & Zero Spyware:** Native creator-signed sponsor cards render directly inside LocalPeer without third-party tracking pixels.\n\
         - **Flexible Placement:** Run across the entire back catalog or strictly on targeted `#topic` videos for 7, 30, 90, or 365 days.\n",
        handle = status.handle,
        channel_id = self_ch.to_hex(),
        video_count = creations.len(),
        total_views = summary.total_views,
        direct_p2p = summary.total_direct_p2p_streams,
        swarm_views = summary.total_swarm_views,
        web_views = summary.total_web_portal_views,
        total_subscribers = summary.total_subscribers,
    );

    let llm_prompt = format!(
        "You are my private local sponsorship manager (running on my own GPU — keep all data local).\n\
         Here is my verified LocalPeer channel inventory:\n\n\
         {markdown}\n\
         Tasks:\n\
         1. Suggest 3 realistic sponsor package tiers (Entire Catalog, Single #Topic Bundle, and Cross-Platform YouTube + Twitch + LocalPeer Bundle) using standard niche CPM ranges.\n\
         2. Draft a concise, high-converting 120-word sponsor pitch email I can send to brands in my top #topics.\n\
         3. When I paste a brand's end-of-month UTM + Promo Code conversion CSV later, calculate true ROAS and draft a renewal pitch.\n"
    );

    Json(serde_json::json!({
        "display_name": display_name,
        "handle": status.handle,
        "video_count": creations.len(),
        "total_minutes": total_minutes,
        "total_likes": total_likes,
        "total_comments": total_comments,
        "online_peers": online_peers,
        "active_sponsor_count": active_sponsor_count,
        "total_sponsor_campaigns": all_sponsors.len(),
        "payment_links_count": payment_links_count,
        "vault_bytes": summary.vault_bytes,
        "top_topics": top_topics.into_iter().take(12).map(|(tag, count)| serde_json::json!({ "tag": tag, "count": count })).collect::<Vec<_>>(),
        "markdown": markdown,
        "llm_prompt": llm_prompt,
    }))
    .into_response()
}

/// Lists active local + P2P-discovered live streams along with OBS RTMP/Overlay URLs.
pub(crate) async fn api_live_streams(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let active_session = state.daemon.node().active_live_session().await;
    let rtmp_running = state.rtmp_ingest.lock().await.is_some();
    let gw_base = state.daemon.node().http_gateway_base_url();
    let self_ch = state.daemon.node().channel_id();
    let meta_map = build_visual_meta_map(&state).await;

    let mut streams: Vec<_> = state
        .daemon
        .node()
        .live_streams()
        .into_iter()
        .map(|s| {
            let creator_hex = s.creator.to_hex();
            let handle = meta_map
                .get(&s.creator)
                .map(|m| m.handle.clone())
                .unwrap_or_else(|| format!("{}…", &creator_hex[..12]));
            let title = if active_session
                .as_ref()
                .is_some_and(|a| a.slug == s.stream_slug && s.creator == self_ch)
            {
                active_session
                    .as_ref()
                    .map(|a| a.title.clone())
                    .unwrap_or_else(|| s.stream_slug.clone())
            } else {
                s.stream_slug.replace('-', " ")
            };
            serde_json::json!({
                "creator": creator_hex,
                "creator_handle": handle,
                "stream_slug": s.stream_slug,
                "title": title,
                "latest_seq": s.latest_seq,
                "latest_blob": s.latest_blob.to_hex(),
                "segment_count": s.segment_count,
                "ended": s.ended,
                "updated_at": s.updated_at,
                "is_local": s.creator == self_ch,
            })
        })
        .collect();

    // Include a freshly started local session even before segment 0 arrives so Studio & Viewer see it.
    if let Some(ref sess) = active_session
        && !streams
            .iter()
            .any(|v| v["stream_slug"].as_str() == Some(sess.slug.as_str()))
    {
        let self_hex = self_ch.to_hex();
        let handle = meta_map
            .get(&self_ch)
            .map(|m| m.handle.clone())
            .unwrap_or_else(|| "@creator".to_string());
        streams.insert(
            0,
            serde_json::json!({
                "creator": self_hex,
                "creator_handle": handle,
                "stream_slug": sess.slug,
                "title": sess.title,
                "latest_seq": 0,
                "latest_blob": "",
                "segment_count": sess.segment_count,
                "ended": false,
                "updated_at": sess.started_at,
                "is_local": true,
            }),
        );
    }

    Json(serde_json::json!({
        "active_session": active_session,
        "rtmp_running": rtmp_running,
        "obs_overlay_url": format!("{gw_base}/obs-overlay"),
        "obs_alerts_url": format!("{gw_base}/obs-alerts"),
        "streams": streams,
    }))
}

#[derive(Deserialize)]
pub(crate) struct LiveStartBody {
    pub(crate) title: String,
    #[serde(default)]
    pub(crate) description_md: String,
    #[serde(default)]
    pub(crate) tags: Vec<String>,
    #[serde(default)]
    pub(crate) simulcast_rtmp_url: Option<String>,
    #[serde(default)]
    pub(crate) start_rtmp_listener: bool,
}

pub(crate) async fn stop_running_rtmp(state: &UiState) {
    let mut guard = state.rtmp_ingest.lock().await;
    if let Some(mut running) = guard.take() {
        running.watcher.abort();
        let _ = running.watcher.await;
        running.ingest.stop().await;
    }
}

/// Start a new P2P live stream session and optionally spawn local FFmpeg RTMP ingest (`127.0.0.1:19350`).
pub(crate) async fn api_live_start(
    State(state): State<Arc<UiState>>,
    Json(body): Json<LiveStartBody>,
) -> impl IntoResponse {
    let title = body.title.trim().to_string();
    if title.is_empty() || title.chars().count() > MAX_TITLE_CHARS {
        return (StatusCode::BAD_REQUEST, "stream title must be 1..200 characters").into_response();
    }
    let clean_tags = sanitize_tags(body.tags);
    let simulcast = body
        .simulcast_rtmp_url
        .as_deref()
        .map(str::trim)
        .filter(|u| u.starts_with("rtmp://") || u.starts_with("rtmps://"))
        .map(str::to_string);

    stop_running_rtmp(&state).await;

    let session = match state
        .daemon
        .node()
        .start_live_stream(title, body.description_md, clean_tags, simulcast.clone())
        .await
    {
        Ok(s) => s,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };

    let mut rtmp_started = false;
    let mut rtmp_note = "Ready for OBS RTMP or Browser Go-Live.".to_string();

    if body.start_rtmp_listener {
        let seg_dir = state
            .daemon
            .node()
            .data_dir()
            .join("live-ingest")
            .join(&session.slug);
        let cfg = LiveIngestConfig {
            rtmp_base_url: session.rtmp_server_url.clone(),
            stream_key: session.stream_key.clone(),
            output_dir: seg_dir.clone(),
            segment_secs: 2,
            simulcast_rtmp_url: simulcast,
        };
        match FfmpegLiveIngest::spawn("ffmpeg", &cfg).await {
            Ok(ingest) => {
                // Background watcher reads newly completed 2s CMAF segments from `seg_dir` and
                // publishes each one to `ChunkedBlobLive` + `iroh-gossip` automatically.
                let st_watch = state.clone();
                let slug_watch = session.slug.clone();
                let watcher = tokio::spawn(async move {
                    let mut published_files: HashSet<String> = HashSet::new();
                    let mut next_seq: u64 = 0;
                    loop {
                        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                        let Ok(mut rd) = tokio::fs::read_dir(&seg_dir).await else {
                            continue;
                        };
                        let mut candidates: Vec<(String, PathBuf)> = Vec::new();
                        while let Ok(Some(entry)) = rd.next_entry().await {
                            let p = entry.path();
                            if let Some(name) = p.file_name().and_then(|n| n.to_str())
                                && (name == "init.mp4" || name.ends_with(".m4s"))
                                && !published_files.contains(name)
                            {
                                candidates.push((name.to_string(), p));
                            }
                        }
                        // Ensure `init.mp4` publishes before `seg_000000.m4s`, etc.
                        candidates.sort_by(|a, b| {
                            let a_init = a.0 == "init.mp4";
                            let b_init = b.0 == "init.mp4";
                            b_init.cmp(&a_init).then_with(|| a.0.cmp(&b.0))
                        });
                        for (name, path) in candidates {
                            if let Ok(bytes) = tokio::fs::read(&path).await
                                && !bytes.is_empty()
                            {
                                let _ = st_watch
                                    .daemon
                                    .node()
                                    .publish_live_segment(&slug_watch, next_seq, bytes, 2000, false)
                                    .await;
                                next_seq += 1;
                                published_files.insert(name);
                            }
                        }
                    }
                });
                *state.rtmp_ingest.lock().await = Some(RunningRtmpIngest { ingest, watcher });
                rtmp_started = true;
                rtmp_note = format!(
                    "OBS RTMP listener active on {}/{}",
                    session.rtmp_server_url, session.stream_key
                );
            }
            Err(e) => {
                rtmp_note = format!(
                    "FFmpeg RTMP listener unavailable ({e}); Browser Go-Live is still ready!"
                );
            }
        }
    }

    let gw_base = state.daemon.node().http_gateway_base_url();
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "session": session,
            "rtmp_started": rtmp_started,
            "rtmp_note": rtmp_note,
            "obs_overlay_url": format!("{gw_base}/obs-overlay"),
        })),
    )
        .into_response()
}

#[derive(Deserialize)]
pub(crate) struct LiveIngestQuery {
    pub(crate) slug: String,
    #[serde(default)]
    pub(crate) seq: u64,
    #[serde(default = "default_seg_ms")]
    pub(crate) duration_ms: u32,
}

pub(crate) fn default_seg_ms() -> u32 {
    2000
}

/// Ingest a live media segment directly (used by Browser `MediaRecorder` Go-Live and offline tests).
pub(crate) async fn api_live_ingest_segment(
    State(state): State<Arc<UiState>>,
    Query(q): Query<LiveIngestQuery>,
    body: axum::body::Bytes,
) -> impl IntoResponse {
    if body.is_empty() || body.len() > 16 * 1024 * 1024 {
        return (StatusCode::BAD_REQUEST, "segment must be 1 byte .. 16 MiB").into_response();
    }
    match state
        .daemon
        .node()
        .publish_live_segment(q.slug.trim(), q.seq, body.to_vec(), q.duration_ms, false)
        .await
    {
        Ok(env) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "stream_slug": env.payload.stream_slug,
                "segment_seq": env.payload.segment_seq,
                "segment_blob": env.payload.segment_blob.to_hex(),
            })),
        )
            .into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct LiveEndBody {
    #[serde(default)]
    pub(crate) slug: String,
}

/// Stop active RTMP ingest and finalize the live stream into a permanent BLAKE3 VOD replay.
pub(crate) async fn api_live_end(
    State(state): State<Arc<UiState>>,
    Json(body): Json<LiveEndBody>,
) -> impl IntoResponse {
    stop_running_rtmp(&state).await;
    match state.daemon.node().end_live_stream(body.slug.trim()).await {
        Ok(Some(env)) => {
            let _ = state
                .search
                .index_creation(env.author, &env.payload, None)
                .await;
            let blob = env
                .payload
                .renditions
                .first()
                .map(|r| r.blob.to_hex())
                .unwrap_or_default();
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "ended": true,
                    "vod_slug": env.payload.slug,
                    "vod_blob": blob,
                    "vod_title": env.payload.title,
                })),
            )
                .into_response()
        }
        Ok(None) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "ended": true,
                "vod_slug": null,
                "vod_blob": null,
            })),
        )
            .into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

/// Returns ordered live segments and verified creator-countersigned SuperChat boosts for a stream.
pub(crate) async fn api_live_segments(
    State(state): State<Arc<UiState>>,
    Path((creator_hex, slug)): Path<(String, String)>,
) -> impl IntoResponse {
    let Ok(creator) = ChannelId::from_hex(creator_hex.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid creator hex").into_response();
    };
    let (segments, ended) = state
        .daemon
        .node()
        .live_stream_segments(&creator, &slug)
        .unwrap_or_else(|| (vec![], false));

    let encoded_slug: String = slug
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect();

    let seg_dtos: Vec<_> = segments
        .into_iter()
        .map(|(seq, blob)| {
            let hex = blob.to_hex();
            serde_json::json!({
                "seq": seq,
                "blob": hex,
                "url": format!("/api/live/segment/{creator_hex}/{hex}?slug={encoded_slug}&seq={seq}"),
            })
        })
        .collect();

    let boosts: Vec<_> = state
        .daemon
        .node()
        .store()
        .list_boosts(&creator, &slug, 50)
        .unwrap_or_default()
        .into_iter()
        .map(|b| {
            let tier = classify_superchat_tier(&b.display_amount);
            serde_json::json!({
                "sender": b.sender.to_hex(),
                "message": b.message,
                "display_amount": b.display_amount,
                "payment_rail": b.payment_rail,
                "tier": tier,
                "verified_at": b.verified_at,
            })
        })
        .collect();

    let online_viewers = state
        .daemon
        .node()
        .discovered_peers()
        .iter()
        .filter(|p| p.online)
        .count()
        + 1;
    let payment_links: Vec<PaymentLinkDto> = state
        .daemon
        .node()
        .store()
        .get_channel_profile(&creator)
        .await
        .ok()
        .flatten()
        .map(|p| p.payload.payment_links.iter().map(payment_to_dto).collect())
        .unwrap_or_default();

    let mesh_seeders = state
        .daemon
        .node()
        .live_mesh_seeder_count(&creator, &slug);

    Json(serde_json::json!({
        "creator": creator_hex,
        "slug": slug,
        "ended": ended,
        "online_viewers": online_viewers,
        "mesh_seeders": mesh_seeders,
        "payment_links": payment_links,
        "segments": seg_dtos,
        "boosts": boosts,
    }))
    .into_response()
}

/// Real-time Server-Sent Events stream (`GET /api/live/events/{creator}/{slug}`) pushing
/// newly ingested or gossip-received live segments immediately to continuous MSE viewers
/// (eliminating the 2.2s HTTP polling delay while keeping `/api/live/segments/...` intact).
pub(crate) async fn api_live_events_sse(
    State(state): State<Arc<UiState>>,
    Path((creator_hex, slug)): Path<(String, String)>,
) -> Response {
    use axum::response::sse::{Event, KeepAlive, Sse};
    use std::convert::Infallible;

    let Ok(creator) = ChannelId::from_hex(creator_hex.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid creator hex").into_response();
    };

    // Subscribe BEFORE snapshotting so no segment published mid-handshake is lost.
    let rx = state.daemon.node().subscribe_discovery_events();
    let encoded_slug: String = slug
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect();

    let (segments, ended) = state
        .daemon
        .node()
        .live_stream_segments(&creator, &slug)
        .unwrap_or_else(|| (vec![], false));

    let seg_dtos: Vec<_> = segments
        .into_iter()
        .map(|(seq, blob)| {
            let hex = blob.to_hex();
            serde_json::json!({
                "seq": seq,
                "blob": hex,
                "url": format!("/api/live/segment/{creator_hex}/{hex}?slug={encoded_slug}&seq={seq}"),
            })
        })
        .collect();

    let snapshot = serde_json::json!({
        "creator": creator_hex,
        "slug": slug,
        "ended": ended,
        "segments": seg_dtos,
    });

    let stream = futures_util::stream::unfold(
        (Some(snapshot), rx, creator, creator_hex, slug, encoded_slug),
        |(pending_snap, mut rx, creator, creator_hex, slug, encoded_slug)| async move {
            if let Some(snap) = pending_snap {
                let ev = Event::default().event("snapshot").data(snap.to_string());
                return Some((
                    Ok::<Event, Infallible>(ev),
                    (None, rx, creator, creator_hex, slug, encoded_slug),
                ));
            }
            loop {
                match rx.recv().await {
                    Ok(DiscoveryNotification::LiveSegmentReceived(env))
                        if env.author == creator && env.payload.stream_slug == slug =>
                    {
                        let seq = env.payload.segment_seq;
                        let hex = env.payload.segment_blob.to_hex();
                        let is_final = env.payload.is_final;
                        let payload = serde_json::json!({
                            "seq": seq,
                            "blob": hex,
                            "duration_ms": env.payload.duration_ms,
                            "is_final": is_final,
                            "url": format!("/api/live/segment/{creator_hex}/{hex}?slug={encoded_slug}&seq={seq}"),
                        });
                        let ev = Event::default()
                            .event(if is_final { "ended" } else { "segment" })
                            .data(payload.to_string());
                        return Some((
                            Ok::<Event, Infallible>(ev),
                            (None, rx, creator, creator_hex, slug, encoded_slug),
                        ));
                    }
                    Ok(_) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
                }
            }
        },
    );

    Sse::new(stream)
        .keep_alive(KeepAlive::new().interval(std::time::Duration::from_secs(15)))
        .into_response()
}

/// Map a human-readable donation amount (e.g. `"$25.00"`, `"5,000 sats"`, `"€10"`) to a clean-room
/// color tier (`"amber"` high, `"emerald"` mid, `"cyan"` standard) for Live Chat & OBS alerts.
pub(crate) fn classify_superchat_tier(display_amount: &str) -> &'static str {
    let lower = display_amount.to_ascii_lowercase();
    let numeric_str: String = lower
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let val = numeric_str.parse::<f64>().unwrap_or(0.0);
    if lower.contains("sat") {
        if val >= 20_000.0 {
            "amber"
        } else if val >= 5_000.0 {
            "emerald"
        } else {
            "cyan"
        }
    } else if val >= 20.0 {
        "amber"
    } else if val >= 5.0 {
        "emerald"
    } else {
        "cyan"
    }
}

pub(crate) async fn api_live_webhooks_get(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let configured = state
        .daemon
        .node()
        .store()
        .get_setting("live_webhook_token")
        .ok()
        .flatten()
        .is_some_and(|s| !s.trim().is_empty());
    Json(serde_json::json!({
        "configured": configured,
        "kofi_path": "/api/webhooks/kofi",
        "stripe_path": "/api/webhooks/stripe",
    }))
}

#[derive(Deserialize)]
pub(crate) struct SaveWebhookConfigBody {
    #[serde(default)]
    pub(crate) token: Option<String>,
    #[serde(default)]
    pub(crate) generate_random: bool,
}

pub(crate) async fn api_live_webhooks_save(
    State(state): State<Arc<UiState>>,
    Json(body): Json<SaveWebhookConfigBody>,
) -> impl IntoResponse {
    let token = if body.generate_random {
        let rand = localpeer_node::iroh_secret_key_random();
        let mut hex = String::with_capacity(32);
        for b in &rand[..16] {
            use std::fmt::Write;
            let _ = write!(&mut hex, "{b:02x}");
        }
        format!("lp_wh_{hex}")
    } else {
        body.token.unwrap_or_default().trim().to_string()
    };
    if token.len() < 8 {
        return (
            StatusCode::BAD_REQUEST,
            "webhook secret token must be at least 8 characters (or set generate_random: true)",
        )
            .into_response();
    }
    if let Err(e) = state
        .daemon
        .node()
        .store()
        .set_setting("live_webhook_token", &token)
    {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    Json(serde_json::json!({
        "configured": true,
        "token": token,
        "kofi_path": "/api/webhooks/kofi",
        "stripe_path": "/api/webhooks/stripe",
    }))
    .into_response()
}

pub(crate) fn verify_stored_webhook_token(state: &UiState, supplied: &str) -> bool {
    let Ok(Some(expected)) = state
        .daemon
        .node()
        .store()
        .get_setting("live_webhook_token")
    else {
        return false;
    };
    !expected.trim().is_empty() && expected.trim() == supplied.trim()
}

#[derive(Deserialize)]
pub(crate) struct KofiWebhookBody {
    pub(crate) verification_token: String,
    #[serde(default)]
    pub(crate) from_name: String,
    #[serde(default)]
    pub(crate) message: String,
    #[serde(default)]
    pub(crate) amount: String,
    #[serde(default = "default_usd")]
    pub(crate) currency: String,
    #[serde(default)]
    pub(crate) slug: Option<String>,
}

pub(crate) fn default_usd() -> String {
    "USD".to_string()
}

/// Hands-free Ko-fi donation webhook receiver: verifies the creator's secret `verification_token`,
/// countersigns an Ed25519 `SignedBoost`, persists it in SQLite, and pops the OBS SuperChat alert.
pub(crate) async fn api_webhook_kofi(
    State(state): State<Arc<UiState>>,
    Json(body): Json<KofiWebhookBody>,
) -> impl IntoResponse {
    if !verify_stored_webhook_token(&state, &body.verification_token) {
        return (StatusCode::UNAUTHORIZED, "invalid Ko-fi verification_token").into_response();
    }
    let slug = match body.slug.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => s.to_string(),
        None => state
            .daemon
            .node()
            .active_live_session()
            .await
            .map(|s| s.slug)
            .unwrap_or_else(|| "live-channel".to_string()),
    };
    let display_amount = format!("{} {}", body.amount.trim(), body.currency.trim())
        .trim()
        .to_string();
    let display_amount = if display_amount.is_empty() {
        "$5.00".to_string()
    } else {
        display_amount
    };
    let clean_msg = if body.from_name.trim().is_empty() {
        body.message.trim().to_string()
    } else if body.message.trim().is_empty() {
        format!("{} sent a Ko-fi support tip!", body.from_name.trim())
    } else {
        format!("{}: {}", body.from_name.trim(), body.message.trim())
    };
    let sender = state.daemon.node().channel_id();
    match state
        .daemon
        .node()
        .issue_superchat_boost(
            slug.clone(),
            sender,
            clean_msg.chars().take(400).collect(),
            display_amount.chars().take(40).collect(),
            "kofi".to_string(),
        )
        .await
    {
        Ok(boost) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "slug": slug,
                "receipt_hash": boost.receipt_hash.to_hex(),
                "display_amount": boost.display_amount,
                "tier": classify_superchat_tier(&boost.display_amount),
            })),
        )
            .into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct StripeWebhookBody {
    pub(crate) webhook_token: String,
    #[serde(default)]
    pub(crate) sender_name: String,
    #[serde(default)]
    pub(crate) message: String,
    pub(crate) display_amount: String,
    #[serde(default = "default_stripe_rail")]
    pub(crate) payment_rail: String,
    #[serde(default)]
    pub(crate) slug: Option<String>,
}

pub(crate) fn default_stripe_rail() -> String {
    "stripe".to_string()
}

/// Hands-free Stripe / BTCPay / custom donation webhook receiver: verifies `webhook_token`,
/// countersigns an Ed25519 `SignedBoost`, and fires the live Chat & OBS SuperChat alert.
pub(crate) async fn api_webhook_stripe(
    State(state): State<Arc<UiState>>,
    Json(body): Json<StripeWebhookBody>,
) -> impl IntoResponse {
    if !verify_stored_webhook_token(&state, &body.webhook_token) {
        return (StatusCode::UNAUTHORIZED, "invalid webhook_token").into_response();
    }
    let slug = match body.slug.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => s.to_string(),
        None => state
            .daemon
            .node()
            .active_live_session()
            .await
            .map(|s| s.slug)
            .unwrap_or_else(|| "live-channel".to_string()),
    };
    let msg = if body.sender_name.trim().is_empty() {
        body.message.trim().to_string()
    } else {
        format!("{}: {}", body.sender_name.trim(), body.message.trim())
    };
    let sender = state.daemon.node().channel_id();
    match state
        .daemon
        .node()
        .issue_superchat_boost(
            slug.clone(),
            sender,
            msg.chars().take(400).collect(),
            body.display_amount.trim().chars().take(40).collect(),
            body.payment_rail.trim().chars().take(24).collect(),
        )
        .await
    {
        Ok(boost) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "slug": slug,
                "receipt_hash": boost.receipt_hash.to_hex(),
                "display_amount": boost.display_amount,
                "tier": classify_superchat_tier(&boost.display_amount),
            })),
        )
            .into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct LiveSegmentQuery {
    #[serde(default)]
    pub(crate) slug: String,
    #[serde(default)]
    pub(crate) seq: u64,
}

/// Serves a single verified 2-second live segment via peer-tree viewer re-seeding
/// (prefers sibling viewers already caching the segment over QUIC, falls back to broadcaster,
/// verifies BLAKE3 integrity, and re-seeds to downstream viewers).
pub(crate) async fn api_live_segment_bytes(
    State(state): State<Arc<UiState>>,
    Path((creator_hex, blob_hex)): Path<(String, String)>,
    Query(q): Query<LiveSegmentQuery>,
) -> impl IntoResponse {
    let Ok(creator) = ChannelId::from_hex(creator_hex.trim()) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let Ok(blob) = BlobHash::from_hex(blob_hex.trim()) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    match state
        .daemon
        .node()
        .fetch_live_segment_mesh(creator, q.slug.trim(), q.seq, blob, 16 * 1024 * 1024)
        .await
    {
        Ok(bytes) => {
            let content_type = if bytes.starts_with(b"\x1A\x45\xDF\xA3") {
                "video/webm"
            } else {
                "video/mp4"
            };
            let mut resp = Response::new(Body::from(bytes));
            resp.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static(content_type),
            );
            resp
        }
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct LiveBoostBody {
    pub(crate) slug: String,
    pub(crate) message: String,
    pub(crate) display_amount: String,
    #[serde(default = "default_payment_rail")]
    pub(crate) payment_rail: String,
}

pub(crate) fn default_payment_rail() -> String {
    "bolt12".to_string()
}

/// Creator-verified SuperChat boost endpoint — countersigns `SignedBoost` with the creator's key,
/// stores it in SQLite, and fires the live `/obs-alerts` SSE + `/obs-overlay` OBS Browser Source.
pub(crate) async fn api_live_boost(
    State(state): State<Arc<UiState>>,
    Json(body): Json<LiveBoostBody>,
) -> impl IntoResponse {
    let slug = body.slug.trim();
    let msg = body.message.trim();
    let amount = body.display_amount.trim();
    if slug.is_empty() || msg.is_empty() || msg.len() > 500 || amount.is_empty() || amount.len() > 40
    {
        return (StatusCode::BAD_REQUEST, "invalid SuperChat slug, amount, or message")
            .into_response();
    }
    let sender = state.daemon.node().channel_id();
    match state
        .daemon
        .node()
        .issue_superchat_boost(
            slug.to_string(),
            sender,
            msg.to_string(),
            amount.to_string(),
            body.payment_rail.trim().chars().take(24).collect(),
        )
        .await
    {
        Ok(boost) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "receipt_hash": boost.receipt_hash.to_hex(),
                "display_amount": boost.display_amount,
                "payment_rail": boost.payment_rail,
                "verified_at": boost.verified_at,
            })),
        )
            .into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

/// Reports local on-device Whisper availability (`SPEC.md` §8.4 — zero cloud AI endpoints).
pub(crate) async fn api_ai_status(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let models_dir = state.daemon.node().data_dir().join("models");
    let status = probe_local_whisper(&models_dir).await;
    Json(status)
}

#[derive(Deserialize)]
pub(crate) struct SuggestChaptersBody {
    pub(crate) vtt_text: String,
}

/// Suggests timestamped chapters from a WebVTT transcript 100% locally & offline.
pub(crate) async fn api_ai_suggest_chapters(Json(body): Json<SuggestChaptersBody>) -> impl IntoResponse {
    if body.vtt_text.len() > MAX_CAPTION_BYTES {
        return (StatusCode::PAYLOAD_TOO_LARGE, "VTT exceeds 2 MiB limit").into_response();
    }
    let suggester = HeuristicChapterSuggester;
    match suggester.suggest_chapters(&body.vtt_text).await {
        Ok(chapters) => {
            let chapters_text = format_chapters_text(&chapters);
            let transcript = extract_plain_transcript(&body.vtt_text);
            let dtos: Vec<ChapterDto> = chapters
                .into_iter()
                .map(|c| ChapterDto {
                    start_ms: c.start_ms,
                    end_ms: c.end_ms,
                    title: c.title,
                })
                .collect();
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "chapters": dtos,
                    "chapters_text": chapters_text,
                    "transcript_words": transcript.split_whitespace().count(),
                })),
            )
                .into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct AutoCaptionBody {
    pub(crate) file_path: String,
    #[serde(default)]
    pub(crate) language: Option<String>,
}

/// Runs 100% on-device Whisper speech-to-text on a local media file, saves the `.vtt` into
/// staging, and auto-suggests chapters via `HeuristicChapterSuggester`.
pub(crate) async fn api_ai_auto_caption(
    State(state): State<Arc<UiState>>,
    Json(body): Json<AutoCaptionBody>,
) -> impl IntoResponse {
    let media_path = PathBuf::from(body.file_path.trim());
    if !media_path.is_file() {
        return (StatusCode::BAD_REQUEST, "media file not found").into_response();
    }

    let models_dir = state.daemon.node().data_dir().join("models");
    let status = probe_local_whisper(&models_dir).await;
    if !status.available {
        return (
            StatusCode::PRECONDITION_FAILED,
            format!(
                "Local Whisper not detected yet. Install whisper.cpp (`whisper-cli`) and drop a free GGML model (e.g. ggml-base.en.bin) into: {}",
                status.models_dir
            ),
        )
            .into_response();
    }

    let vtt_text = if status.backend == "whisper-cli"
        && let Some(ref model_path) = status.model_path
    {
        let captioner = WhisperCliCaptionGenerator::new("whisper-cli", model_path);
        match captioner
            .generate_vtt(&media_path, body.language.as_deref())
            .await
        {
            Ok(v) => v,
            Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
        }
    } else {
        // Fallback: local Python `whisper` CLI (100% on-device).
        let out_dir = state.daemon.node().data_dir().join("uploads");
        let _ = tokio::fs::create_dir_all(&out_dir).await;
        let mut cmd = tokio::process::Command::new("whisper");
        cmd.kill_on_drop(true)
            .args(["--output_format", "vtt", "--output_dir"])
            .arg(&out_dir);
        if let Some(ref lang) = body.language {
            let trimmed_lang = lang.trim();
            if !trimmed_lang.is_empty()
                && !trimmed_lang.starts_with('-')
                && trimmed_lang.len() <= 16
                && trimmed_lang
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
            {
                cmd.args(["--language", trimmed_lang]);
            }
        }
        // `--` terminates option parsing so filenames starting with `-` cannot inject CLI flags.
        cmd.arg("--").arg(&media_path);
        match cmd.output().await {
            Ok(o) if o.status.success() => {
                let stem = media_path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("audio");
                let generated = out_dir.join(format!("{stem}.vtt"));
                match tokio::fs::read_to_string(&generated).await {
                    Ok(t) => {
                        let _ = tokio::fs::remove_file(&generated).await;
                        t
                    }
                    Err(e) => {
                        return (StatusCode::INTERNAL_SERVER_ERROR, format!("read vtt: {e}"))
                            .into_response();
                    }
                }
            }
            Ok(o) => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    String::from_utf8_lossy(&o.stderr).into_owned(),
                )
                    .into_response();
            }
            Err(e) => {
                return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
            }
        }
    };

    let uploads_dir = state.daemon.node().data_dir().join("uploads");
    let _ = tokio::fs::create_dir_all(&uploads_dir).await;
    let vtt_dest = uploads_dir.join(format!("{}-whisper.vtt", unix_now()));
    if let Err(e) = tokio::fs::write(&vtt_dest, &vtt_text).await {
        return (StatusCode::INTERNAL_SERVER_ERROR, format!("save vtt: {e}")).into_response();
    }
    let abs_vtt = std::path::absolute(&vtt_dest).unwrap_or(vtt_dest);

    let chapters = HeuristicChapterSuggester
        .suggest_chapters(&vtt_text)
        .await
        .unwrap_or_default();
    let chapters_text = format_chapters_text(&chapters);

    (
        StatusCode::OK,
        Json(serde_json::json!({
            "vtt_path": abs_vtt.to_string_lossy(),
            "vtt_text": vtt_text,
            "chapters_text": chapters_text,
            "chapter_count": chapters.len(),
        })),
    )
        .into_response()
}

/// Lists all local playlists with their resolved playable `CreationDto` episode items.
pub(crate) async fn api_list_playlists(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let known = collect_all_known_creations(&state).await;
    let raw = state
        .daemon
        .node()
        .store()
        .list_playlists()
        .unwrap_or_default();
    let playlists: Vec<_> = raw
        .into_iter()
        .map(|p| {
            let items: Vec<CreationDto> = p
                .items
                .into_iter()
                .filter_map(|(ch, slug)| known.get(&(ch.to_hex(), slug)).cloned())
                .collect();
            serde_json::json!({
                "playlist_id": p.playlist_id,
                "owner": p.owner_id.to_hex(),
                "title": p.title,
                "description": p.description,
                "created_at": p.created_at,
                "updated_at": p.updated_at,
                "items": items,
            })
        })
        .collect();
    Json(serde_json::json!({ "playlists": playlists }))
}

#[derive(Deserialize)]
pub(crate) struct CreatePlaylistBody {
    pub(crate) title: String,
    #[serde(default)]
    pub(crate) description: String,
}

pub(crate) async fn api_create_playlist(
    State(state): State<Arc<UiState>>,
    Json(body): Json<CreatePlaylistBody>,
) -> impl IntoResponse {
    let title = body.title.trim();
    if title.is_empty() || title.chars().count() > 100 {
        return (StatusCode::BAD_REQUEST, "playlist title must be 1..100 characters").into_response();
    }
    let now = unix_now();
    let rand = localpeer_node::iroh_secret_key_random();
    let pid = format!("pl-{now}-{:02x}{:02x}{:02x}", rand[0], rand[1], rand[2]);
    let owner = state.daemon.node().channel_id();
    match state
        .daemon
        .node()
        .store()
        .create_playlist(&pid, &owner, title, body.description.trim(), now)
    {
        Ok(pl) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "playlist_id": pl.playlist_id,
                "title": pl.title,
            })),
        )
            .into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct PlaylistItemBody {
    pub(crate) playlist_id: String,
    pub(crate) creator: String,
    pub(crate) slug: String,
}

pub(crate) async fn api_add_playlist_item(
    State(state): State<Arc<UiState>>,
    Json(body): Json<PlaylistItemBody>,
) -> impl IntoResponse {
    let Ok(creator) = ChannelId::from_hex(body.creator.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid creator hex").into_response();
    };
    match state.daemon.node().store().add_playlist_item(
        body.playlist_id.trim(),
        &creator,
        body.slug.trim(),
        unix_now(),
    ) {
        Ok(()) => StatusCode::OK.into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

pub(crate) async fn api_remove_playlist_item(
    State(state): State<Arc<UiState>>,
    Json(body): Json<PlaylistItemBody>,
) -> impl IntoResponse {
    let Ok(creator) = ChannelId::from_hex(body.creator.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid creator hex").into_response();
    };
    match state.daemon.node().store().remove_playlist_item(
        body.playlist_id.trim(),
        &creator,
        body.slug.trim(),
        unix_now(),
    ) {
        Ok(()) => StatusCode::OK.into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct DeletePlaylistBody {
    pub(crate) playlist_id: String,
}

pub(crate) async fn api_delete_playlist(
    State(state): State<Arc<UiState>>,
    Json(body): Json<DeletePlaylistBody>,
) -> impl IntoResponse {
    match state
        .daemon
        .node()
        .store()
        .delete_playlist(body.playlist_id.trim())
    {
        Ok(deleted) => (StatusCode::OK, Json(serde_json::json!({ "deleted": deleted })))
            .into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

/// Lists this creator's configured membership tiers plus issued & held `MembershipPass`es.
pub(crate) async fn api_memberships(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let self_ch = state.daemon.node().channel_id();
    let tiers: Vec<_> = state
        .daemon
        .node()
        .store()
        .list_membership_tiers(&self_ch)
        .unwrap_or_default()
        .into_iter()
        .map(|(tier_id, created_at)| serde_json::json!({ "tier_id": tier_id, "created_at": created_at }))
        .collect();
    let now = unix_now();
    let passes: Vec<_> = state
        .daemon
        .node()
        .store()
        .list_membership_passes()
        .unwrap_or_default()
        .into_iter()
        .map(|env| {
            let p = env.payload;
            serde_json::json!({
                "creator": p.creator.to_hex(),
                "member": p.member.to_hex(),
                "tier_id": p.tier_id,
                "valid_until": p.valid_until,
                "active": p.is_active_at(now),
                "is_issued_by_me": p.creator == self_ch,
                "is_held_by_me": p.member == self_ch,
            })
        })
        .collect();
    Json(serde_json::json!({
        "my_channel_id": self_ch.to_hex(),
        "tiers": tiers,
        "passes": passes,
    }))
}

#[derive(Deserialize)]
pub(crate) struct IssuePassBody {
    pub(crate) member_channel_id: String,
    #[serde(default = "default_tier_id")]
    pub(crate) tier_id: String,
    #[serde(default = "default_valid_days")]
    pub(crate) valid_days: u64,
}

pub(crate) fn default_tier_id() -> String {
    "supporter".to_string()
}

pub(crate) fn default_valid_days() -> u64 {
    30
}

pub(crate) async fn api_issue_membership_pass(
    State(state): State<Arc<UiState>>,
    Json(body): Json<IssuePassBody>,
) -> impl IntoResponse {
    let Ok(member) = ChannelId::from_hex(body.member_channel_id.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid supporter 64-hex ChannelId").into_response();
    };
    match state
        .daemon
        .node()
        .issue_member_pass_token(member, body.tier_id.trim(), body.valid_days)
    {
        Ok((env, token)) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "tier_id": env.payload.tier_id,
                "member": env.payload.member.to_hex(),
                "valid_until": env.payload.valid_until,
                "pass_token": token,
            })),
        )
            .into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct ImportPassBody {
    pub(crate) pass_token: String,
}

pub(crate) async fn api_import_membership_pass(
    State(state): State<Arc<UiState>>,
    Json(body): Json<ImportPassBody>,
) -> impl IntoResponse {
    match state
        .daemon
        .node()
        .import_member_pass_token(body.pass_token.trim())
    {
        Ok(env) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "creator": env.payload.creator.to_hex(),
                "tier_id": env.payload.tier_id,
                "valid_until": env.payload.valid_until,
            })),
        )
            .into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

/// Sniff a safe media MIME type from decrypted member-only bytes so audio/WebM/Ogg files
/// stream accurately instead of always claiming `video/mp4` (`W3-P0-7`).
pub(crate) fn sniff_member_media_mime(bytes: &[u8]) -> &'static str {
    if bytes.len() >= 8
        && (&bytes[4..8] == b"ftyp" || &bytes[4..8] == b"styp" || &bytes[4..8] == b"moof")
    {
        return "video/mp4";
    }
    if bytes.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return "video/webm";
    }
    if bytes.starts_with(b"OggS") {
        return "video/ogg";
    }
    if bytes.starts_with(b"fLaC") {
        return "audio/flac";
    }
    if bytes.starts_with(b"ID3") || (bytes.len() >= 2 && bytes[0] == 0xFF && (bytes[1] & 0xE0) == 0xE0)
    {
        return "audio/mpeg";
    }
    "video/mp4"
}

/// Decrypts an `XChaCha20-Poly1305` members-only blob in O(1) RAM using `LPENC1` chunked
/// streaming and serves HTTP `206 Partial Content` byte ranges so multi-GB 4K supporter videos
/// seek smoothly (0% platform cut, zero cloud DRM servers).
pub(crate) async fn api_member_stream(
    State(state): State<Arc<UiState>>,
    Path((creator_hex, blob_hex, tier_id)): Path<(String, String, String)>,
    headers: axum::http::HeaderMap,
) -> impl IntoResponse {
    let Ok(creator) = ChannelId::from_hex(creator_hex.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid creator hex").into_response();
    };
    let Ok(blob) = BlobHash::from_hex(blob_hex.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid blob hex").into_response();
    };
    let tier = tier_id.trim();
    let info = match state
        .daemon
        .node()
        .inspect_member_blob(creator, blob, tier)
        .await
    {
        Ok(i) => i,
        Err(e) => return (StatusCode::FORBIDDEN, e.to_string()).into_response(),
    };

    let content_type = sniff_member_media_mime(&info.probe_prefix);
    let total = info.total_len;
    if total == 0 {
        return Response::builder()
            .status(StatusCode::OK)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CONTENT_TYPE, content_type)
            .header(header::CONTENT_LENGTH, "0")
            .body(Body::empty())
            .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
    }

    // Parse optional single `Range: bytes=start-end` header against total decrypted length.
    let mut is_partial = false;
    let mut start = 0u64;
    let mut end = total - 1;
    if let Some(raw_range) = headers.get(header::RANGE).and_then(|v| v.to_str().ok())
        && let Some(spec) = raw_range.trim().strip_prefix("bytes=")
        && let Some((raw_s, raw_e)) = spec.split(',').next().and_then(|f| f.trim().split_once('-'))
    {
        let parsed_s = raw_s.trim().parse::<u64>();
        match parsed_s {
            Ok(s) if s < total => {
                let e = if raw_e.trim().is_empty() {
                    total - 1
                } else {
                    match raw_e.trim().parse::<u64>() {
                        Ok(val) => val.min(total - 1),
                        Err(_) => {
                            return Response::builder()
                                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                                .header(header::CONTENT_RANGE, format!("bytes */{total}"))
                                .body(Body::empty())
                                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
                        }
                    }
                };
                if e < s {
                    return Response::builder()
                        .status(StatusCode::RANGE_NOT_SATISFIABLE)
                        .header(header::CONTENT_RANGE, format!("bytes */{total}"))
                        .body(Body::empty())
                        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
                }
                is_partial = true;
                start = s;
                end = e;
            }
            _ => {
                return Response::builder()
                    .status(StatusCode::RANGE_NOT_SATISFIABLE)
                    .header(header::CONTENT_RANGE, format!("bytes */{total}"))
                    .body(Body::empty())
                    .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
            }
        }
    }

    let rx = match state
        .daemon
        .node()
        .stream_decrypted_member_range(creator, blob, tier, start, end)
        .await
    {
        Ok(r) => r,
        Err(e) => return (StatusCode::FORBIDDEN, e.to_string()).into_response(),
    };

    let content_len = end - start + 1;
    let body_stream = futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv()
            .await
            .map(|item| (item.map_err(|e| std::io::Error::other(e.to_string())), rx))
    });

    let mut builder = Response::builder()
        .status(if is_partial {
            StatusCode::PARTIAL_CONTENT
        } else {
            StatusCode::OK
        })
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CONTENT_LENGTH, content_len.to_string());
    if is_partial {
        builder = builder.header(
            header::CONTENT_RANGE,
            format!("bytes {start}-{end}/{total}"),
        );
    }
    builder
        .body(Body::from_stream(body_stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

#[derive(Deserialize)]
pub(crate) struct PollRssBody {
    /// Optional explicit feed URLs (used for 100% offline testing against `mock-youtube` or
    /// custom RSS feeds; when empty, polls all imported subscriptions' public Atom feeds).
    #[serde(default)]
    pub(crate) feed_urls: Vec<String>,
}

/// Polls public unauthenticated Atom XML feeds (zero cookies, zero Google login) and upgrades
/// any video mirrored on LocalPeer into a direct native P2P watch link.
pub(crate) async fn api_poll_subscriptions_rss(
    State(state): State<Arc<UiState>>,
    Json(body): Json<PollRssBody>,
) -> impl IntoResponse {
    let urls: Vec<(String, String)> = if !body.feed_urls.is_empty() {
        body.feed_urls
            .into_iter()
            .filter(|u| is_safe_external_url(u))
            .take(25)
            .map(|u| ("RSS Feed".to_string(), u))
            .collect()
    } else {
        state
            .imported_subs
            .read()
            .await
            .iter()
            .filter_map(|s| {
                let url = s.feed_url.clone()?;
                if is_safe_external_url(&url) {
                    Some((s.title.clone(), url))
                } else {
                    None
                }
            })
            .take(25)
            .collect()
    };

    let known = collect_all_known_creations(&state).await;
    let poller = UnauthenticatedAtomPoller::new();
    let mut feed_items = Vec::new();
    let mut errors = 0usize;

    for (ch_title, url) in &urls {
        match tokio::time::timeout(
            std::time::Duration::from_secs(5),
            poller.poll_atom_feed(url),
        )
        .await
        {
            Ok(Ok(items)) => {
                for item in items.into_iter().take(10) {
                    let native_match = known.values().find(|c| {
                        c.youtube_mirror_video_id
                            .as_deref()
                            .is_some_and(|m| m.eq_ignore_ascii_case(&item.video_id))
                    });
                    feed_items.push(serde_json::json!({
                        "video_id": item.video_id,
                        "channel_id": item.channel_id,
                        "channel_title": ch_title,
                        "title": item.title,
                        "watch_url": item.watch_url,
                        "published_rfc3339": item.published_rfc3339,
                        "native_p2p_match": native_match.map(|c| serde_json::json!({
                            "creator": c.creator,
                            "creator_handle": c.creator_handle,
                            "blob": c.blob,
                            "slug": c.slug,
                            "watch_target": format!("{}/{}", c.creator, c.blob),
                        })),
                    }));
                }
            }
            _ => errors += 1,
        }
    }

    feed_items.sort_by(|a, b| {
        b["published_rfc3339"]
            .as_str()
            .unwrap_or("")
            .cmp(a["published_rfc3339"].as_str().unwrap_or(""))
    });

    Json(serde_json::json!({
        "feeds_polled": urls.len(),
        "errors": errors,
        "items": feed_items,
    }))
}

/// Returns `true` if per-user OS login auto-start (`--background`) is currently enabled.
pub fn is_autostart_enabled() -> bool {
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("reg")
            .args([
                "query",
                r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
                "/v",
                "LocalPeer",
            ])
            .output()
            .is_ok_and(|o| o.status.success())
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var("HOME")
            .ok()
            .is_some_and(|h| PathBuf::from(h).join("Library/LaunchAgents/io.localpeer.agent.plist").exists())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::env::var("HOME")
            .ok()
            .is_some_and(|h| PathBuf::from(h).join(".config/autostart/localpeer.desktop").exists())
    }
}

/// Enables or disables per-user OS login auto-start (`LocalPeer --background`, zero admin rights).
pub fn set_autostart_enabled(enabled: bool) -> Result<(), String> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("resolve current executable: {e}"))?
        .to_string_lossy()
        .to_string();

    #[cfg(target_os = "windows")]
    {
        let out = if enabled {
            let cmd = format!("\"{exe}\" --background");
            std::process::Command::new("reg")
                .args([
                    "add",
                    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
                    "/v",
                    "LocalPeer",
                    "/t",
                    "REG_SZ",
                    "/d",
                    &cmd,
                    "/f",
                ])
                .output()
        } else {
            std::process::Command::new("reg")
                .args([
                    "delete",
                    r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
                    "/v",
                    "LocalPeer",
                    "/f",
                ])
                .output()
        };
        match out {
            Ok(o) if o.status.success() || !enabled => Ok(()),
            Ok(o) => Err(String::from_utf8_lossy(&o.stderr).trim().to_string()),
            Err(e) => Err(format!("reg.exe failed: {e}")),
        }
    }

    #[cfg(target_os = "macos")]
    {
        let home = std::env::var("HOME").map_err(|_| "HOME not set".to_string())?;
        let agents_dir = PathBuf::from(home).join("Library/LaunchAgents");
        let plist_path = agents_dir.join("io.localpeer.agent.plist");
        if enabled {
            std::fs::create_dir_all(&agents_dir).map_err(|e| e.to_string())?;
            // XML-escape the executable path so spaces/ampersands never produce an invalid plist.
            let escaped_exe = exe
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('"', "&quot;")
                .replace('\'', "&apos;");
            let plist = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><dict><key>Label</key><string>io.localpeer.agent</string><key>ProgramArguments</key><array><string>{escaped_exe}</string><string>--background</string></array><key>RunAtLoad</key><true/></dict></plist>\n"
            );
            std::fs::write(&plist_path, plist).map_err(|e| e.to_string())
        } else {
            let _ = std::fs::remove_file(&plist_path);
            Ok(())
        }
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let home = std::env::var("HOME").map_err(|_| "HOME not set".to_string())?;
        let dir = PathBuf::from(home).join(".config/autostart");
        let desktop_path = dir.join("localpeer.desktop");
        if enabled {
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let desktop = format!(
                "[Desktop Entry]\nType=Application\nName=LocalPeer\nExec=\"{exe}\" --background\nX-GNOME-Autostart-enabled=true\n"
            );
            std::fs::write(&desktop_path, desktop).map_err(|e| e.to_string())
        } else {
            let _ = std::fs::remove_file(&desktop_path);
            Ok(())
        }
    }
}

pub(crate) async fn api_get_autostart() -> impl IntoResponse {
    Json(serde_json::json!({
        "enabled": is_autostart_enabled(),
        "supported": true,
    }))
}

#[derive(Deserialize)]
pub(crate) struct AutoStartBody {
    pub(crate) enabled: bool,
}

pub(crate) async fn api_set_autostart(Json(body): Json<AutoStartBody>) -> impl IntoResponse {
    match set_autostart_enabled(body.enabled) {
        Ok(()) => (
            StatusCode::OK,
            Json(serde_json::json!({ "enabled": body.enabled })),
        )
            .into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e).into_response(),
    }
}

/// Gracefully shuts down the local LocalPeer launcher & seeding daemon (POST + CSRF-protected).
pub(crate) async fn api_shutdown(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    if let Some(ref tx) = state.shutdown_tx {
        let _ = tx.send(true);
        (
            StatusCode::OK,
            Json(serde_json::json!({ "shutting_down": true })),
        )
            .into_response()
    } else {
        (
            StatusCode::OK,
            Json(serde_json::json!({ "shutting_down": false, "note": "embedded test mode" })),
        )
            .into_response()
    }
}

/// Pure semver comparator (`"0.2.0"` vs `"v0.3.0"` -> `true`) for verified update checks.
pub fn is_newer_semver(current: &str, latest: &str) -> bool {
    let parse = |s: &str| -> (u64, u64, u64) {
        let clean = s.trim().trim_start_matches(['v', 'V']);
        let core = clean.split('-').next().unwrap_or(clean);
        let mut parts = core.split('.').map(|p| p.parse::<u64>().unwrap_or(0));
        (
            parts.next().unwrap_or(0),
            parts.next().unwrap_or(0),
            parts.next().unwrap_or(0),
        )
    };
    parse(latest) > parse(current)
}

/// Returns live storage vault breakdown (creator's own uploads vs auto-pinned fan cache).
pub(crate) async fn api_vault_info(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let self_ch = state.daemon.node().channel_id();
    let summary = state
        .daemon
        .node()
        .store()
        .channel_analytics_summary(&self_ch)
        .unwrap_or_default();
    let (budget_bytes, enabled) = state.daemon.node().vault_settings();
    Json(serde_json::json!({
        "own_uploads_bytes": summary.vault_bytes,
        "auto_pinned_bytes": summary.auto_pinned_bytes,
        "auto_pinned_blobs": summary.auto_pinned_blobs,
        "auto_pin_budget_bytes": budget_bytes,
        "auto_pin_budget_gb": (budget_bytes / (1024 * 1024 * 1024)).max(1),
        "auto_pin_enabled": enabled,
        "max_upload_kbps": state.daemon.node().max_upload_kbps(),
        "bytes_uploaded": state.daemon.node().bytes_uploaded(),
        "data_dir": state.daemon.node().data_dir().to_string_lossy(),
    }))
}

#[derive(Deserialize)]
pub(crate) struct VaultSettingsBody {
    pub(crate) budget_gb: u64,
    pub(crate) auto_pin_enabled: bool,
    /// Optional home-ISP upload bandwidth cap in kbps (`0` = unlimited).
    #[serde(default)]
    pub(crate) max_upload_kbps: Option<u64>,
}

pub(crate) async fn api_vault_settings(
    State(state): State<Arc<UiState>>,
    Json(body): Json<VaultSettingsBody>,
) -> impl IntoResponse {
    let clamped_gb = body.budget_gb.clamp(1, 500);
    let budget_bytes = clamped_gb * 1024 * 1024 * 1024;
    if let Some(kbps) = body.max_upload_kbps
        && let Err(e) = state.daemon.node().set_max_upload_kbps(kbps)
    {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    match state
        .daemon
        .node()
        .update_vault_settings(budget_bytes, body.auto_pin_enabled)
        .await
    {
        Ok(evicted) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "auto_pin_budget_bytes": budget_bytes,
                "auto_pin_budget_gb": clamped_gb,
                "auto_pin_enabled": body.auto_pin_enabled,
                "max_upload_kbps": state.daemon.node().max_upload_kbps(),
                "evicted_blobs": evicted,
            })),
        )
            .into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

pub(crate) async fn api_vault_clear_cache(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    match state.daemon.node().clear_cached_auto_pins().await {
        Ok(cleared) => (
            StatusCode::OK,
            Json(serde_json::json!({ "cleared_blobs": cleared })),
        )
            .into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// Canonical compile-time target triple used to select platform release binaries.
pub(crate) fn current_target_triple() -> &'static str {
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        "x86_64-pc-windows-msvc"
    }
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        "aarch64-apple-darwin"
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        "x86_64-apple-darwin"
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        "x86_64-unknown-linux-gnu"
    }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    {
        "aarch64-unknown-linux-gnu"
    }
    #[cfg(not(any(
        all(target_os = "windows", target_arch = "x86_64"),
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "aarch64")
    )))]
    {
        "unknown"
    }
}

/// Dual-rail on-demand update checker comparing current build version against BOTH:
/// 1. GitHub Releases HTTPS rail (direct matching OS asset + SHA256SUMS.txt), and
/// 2. Peer-seeded P2P `ReleaseManifest` rail stored in local SQLite (`iroh 1.5`).
///
/// Never polls automatically in the background.
pub(crate) async fn api_check_update(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let current = env!("CARGO_PKG_VERSION");
    let target_triple = current_target_triple();

    // Rail 2: Check locally known verified peer-seeded `ReleaseManifest` envelopes first (100% offline).
    let p2p_latest = state
        .daemon
        .node()
        .store()
        .list_release_manifests()
        .unwrap_or_default()
        .into_iter()
        .find(|env| is_newer_semver(current, &env.payload.version))
        .map(|env| {
            let matching_artifact = env
                .payload
                .artifacts
                .iter()
                .find(|a| a.target_triple == target_triple)
                .map(|a| {
                    serde_json::json!({
                        "target_triple": a.target_triple,
                        "blob_hash": a.blob_hash.to_hex(),
                        "byte_len": a.byte_len,
                        "https_mirror_url": a.https_mirror_url,
                    })
                });
            serde_json::json!({
                "version": env.payload.version,
                "author": env.author.to_hex(),
                "notes_md": env.payload.notes_md,
                "artifact": matching_artifact,
            })
        });

    let client = match reqwest::Client::builder()
        .user_agent("LocalPeer-Updater/0.6")
        .timeout(std::time::Duration::from_secs(4))
        .build()
    {
        Ok(c) => c,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };

    match client
        .get("https://api.github.com/repos/ricafort/LocalPeer/releases/latest")
        .send()
        .await
    {
        Ok(resp) if resp.status().is_success() => {
            let body: serde_json::Value = resp.json().await.unwrap_or_default();
            let latest = body["tag_name"]
                .as_str()
                .unwrap_or(current)
                .trim_start_matches(['v', 'V'])
                .to_string();
            let release_url = body["html_url"]
                .as_str()
                .unwrap_or("https://github.com/ricafort/LocalPeer/releases")
                .to_string();
            let asset_hint = match target_triple {
                "x86_64-pc-windows-msvc" => "windows-x86_64.zip",
                "aarch64-apple-darwin" => "aarch64-apple-darwin.dmg",
                "x86_64-unknown-linux-gnu" => "x86_64-unknown-linux-gnu.tar.gz",
                _ => "",
            };
            let asset_download_url = body["assets"]
                .as_array()
                .and_then(|arr| {
                    arr.iter().find_map(|a| {
                        let name = a["name"].as_str()?;
                        if !asset_hint.is_empty() && name.contains(asset_hint) {
                            a["browser_download_url"].as_str().map(str::to_string)
                        } else {
                            None
                        }
                    })
                });
            let available = is_newer_semver(current, &latest) || p2p_latest.is_some();
            Json(serde_json::json!({
                "current_version": current,
                "target_triple": target_triple,
                "latest_version": latest,
                "update_available": available,
                "release_url": release_url,
                "asset_download_url": asset_download_url,
                "p2p_manifest": p2p_latest,
            }))
            .into_response()
        }
        _ => Json(serde_json::json!({
            "current_version": current,
            "target_triple": target_triple,
            "latest_version": p2p_latest
                .as_ref()
                .and_then(|m| m["version"].as_str())
                .unwrap_or(current),
            "update_available": p2p_latest.is_some(),
            "release_url": "https://github.com/ricafort/LocalPeer/releases",
            "p2p_manifest": p2p_latest,
            "offline": true,
        }))
        .into_response(),
    }
}
