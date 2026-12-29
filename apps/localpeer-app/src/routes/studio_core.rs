//! Core Studio & Viewer endpoints: status, library, channel/profile, uploads, discovery, watch & publish.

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
use crate::routes::social_live::*;

pub(crate) async fn api_status(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let Ok(status) = state.daemon.status().await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let (handle, display_name, bio, avatar_url, banner_url, payment_links) =
        current_local_profile(&state).await;
    let meta_map = build_visual_meta_map(&state).await;
    let wl_set = watch_later_key_set(&state);
    let creations =
        collect_channel_creations(&state, &status.channel_id, "local", &meta_map, &wl_set).await;
    let p2p_sub_ids: Vec<ChannelId> = state
        .daemon
        .node()
        .store()
        .list_subscriptions()
        .await
        .unwrap_or_default();
    let p2p_subscriptions: Vec<String> = p2p_sub_ids.iter().map(ChannelId::to_hex).collect();
    let imported_subscriptions = state.imported_subs.read().await.clone();

    let now = unix_now();
    let all_sponsors: Vec<SponsorDto> = state
        .daemon
        .node()
        .store()
        .list_all_sponsor_slots(&status.channel_id)
        .await
        .unwrap_or_default()
        .iter()
        .map(|s| sponsor_to_dto(s, now))
        .collect();
    let sponsors: Vec<SponsorDto> = state
        .daemon
        .node()
        .store()
        .active_sponsor_slots(&status.channel_id, "*", now)
        .await
        .unwrap_or_default()
        .iter()
        .map(|s| sponsor_to_dto(s, now))
        .collect();

    let peer_ticket = serde_json::to_string(&state.daemon.node().endpoint_addr()).unwrap_or_default();
    let raw_peers = state.daemon.node().discovered_peers();
    let online_peer_count = raw_peers.iter().filter(|p| p.online).count();
    let discovered_peers: Vec<PeerDto> = raw_peers.iter().map(peer_to_dto).collect();
    let verified_map = state.verified_domains.read().await.clone();
    let total_subscribers = state
        .daemon
        .node()
        .store()
        .count_subscribers(&status.channel_id)
        .unwrap_or(0);

    // Enrich every native P2P subscription with profile, online status, verified domain,
    // and creation count so the Viewer -> Subscriptions tab renders clickable channel cards.
    let mut p2p_subscribed_channels = Vec::with_capacity(p2p_sub_ids.len());
    for sub_ch in &p2p_sub_ids {
        let ch_hex = sub_ch.to_hex();
        let peer_info = raw_peers.iter().find(|p| p.channel_id == *sub_ch);
        let prof = state
            .daemon
            .node()
            .store()
            .get_channel_profile(sub_ch)
            .await
            .ok()
            .flatten();
        let vm = meta_map.get(sub_ch);
        let sub_handle = vm
            .map(|m| m.handle.clone())
            .or_else(|| peer_info.and_then(|p| p.handle.clone()))
            .or_else(|| {
                prof.as_ref()
                    .and_then(|p| format_handle(&p.payload.slug, sub_ch).ok())
            })
            .unwrap_or_else(|| format!("{}…", &ch_hex[..12]));
        let sub_name = prof
            .as_ref()
            .map(|p| p.payload.display_name.clone())
            .or_else(|| peer_info.and_then(|p| p.display_name.clone()))
            .unwrap_or_else(|| sub_handle.clone());
        let sub_avatar = vm
            .and_then(|m| m.avatar_url.clone())
            .or_else(|| {
                prof.as_ref()
                    .and_then(|p| p.payload.avatar_blob)
                    .or_else(|| peer_info.and_then(|p| p.avatar_blob))
                    .map(|b| format!("/api/thumb/{}/{}", ch_hex, b.to_hex()))
            });
        let video_count = state
            .daemon
            .node()
            .store()
            .list_creations(sub_ch)
            .await
            .map(|v| v.len())
            .unwrap_or(0);
        let sub_count = state
            .daemon
            .node()
            .store()
            .count_subscribers(sub_ch)
            .unwrap_or(0);
        p2p_subscribed_channels.push(serde_json::json!({
            "channel_id": ch_hex,
            "handle": sub_handle,
            "display_name": sub_name,
            "avatar_url": sub_avatar,
            "online": *sub_ch == status.channel_id || peer_info.is_some_and(|p| p.online),
            "verified_domain": verified_map.get(sub_ch).cloned(),
            "video_count": video_count,
            "subscriber_count": sub_count,
        }));
    }
    let local_profile = state
        .daemon
        .node()
        .store()
        .get_channel_profile(&status.channel_id)
        .await
        .ok()
        .flatten();
    let vanity_domain = local_profile
        .as_ref()
        .and_then(|p| p.payload.vanity_domain.clone());
    let verified_domain = state
        .verified_domains
        .read()
        .await
        .get(&status.channel_id)
        .cloned();

    Json(serde_json::json!({
        "channel_id": status.channel_id.to_hex(),
        "handle": handle,
        "display_name": display_name,
        "bio": bio,
        "vanity_domain": vanity_domain,
        "verified_domain": verified_domain,
        "avatar_url": avatar_url,
        "banner_url": banner_url,
        "payment_links": payment_links,
        "lifeboat_bio_snippet": format!("localpeer:{handle}"),
        "peer_ticket": peer_ticket,
        "http_gateway_url": status.http_gateway_url,
        "auto_pin_budget_bytes": status.auto_pin_budget_bytes,
        "top_encoder": state.top_encoder,
        "public_discovery": state.daemon.node().is_public_discovery_enabled(),
        "online_peer_count": online_peer_count,
        "discovered_peers": discovered_peers,
        "creations": creations,
        "active_sponsors": sponsors,
        "all_sponsors": all_sponsors,
        "total_subscribers": total_subscribers,
        "p2p_subscriptions": p2p_subscriptions,
        "p2p_subscribed_channels": p2p_subscribed_channels,
        "imported_subscriptions": imported_subscriptions,
    }))
    .into_response()
}

/// Returns Viewer Library (`history`, `watch_later`, `liked`).
pub(crate) async fn api_library(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let known = collect_all_known_creations(&state).await;
    let self_ch = state.daemon.node().channel_id();

    let history: Vec<_> = state
        .daemon
        .node()
        .store()
        .list_watch_history(50)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(ch, slug, pos, ts)| {
            let dto = known.get(&(ch.to_hex(), slug))?.clone();
            Some(serde_json::json!({
                "creation": dto,
                "last_position_sec": pos,
                "watched_at": ts,
            }))
        })
        .collect();

    let watch_later: Vec<CreationDto> = state
        .daemon
        .node()
        .store()
        .list_watch_later()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(ch, slug, _)| known.get(&(ch.to_hex(), slug)).cloned())
        .collect();

    let liked: Vec<CreationDto> = state
        .daemon
        .node()
        .store()
        .list_liked_creations(&self_ch)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(ch, slug)| known.get(&(ch.to_hex(), slug)).cloned())
        .collect();

    Json(serde_json::json!({
        "history": history,
        "watch_later": watch_later,
        "liked": liked,
    }))
    .into_response()
}

#[derive(Deserialize)]
pub(crate) struct HistoryBody {
    pub(crate) creator: String,
    pub(crate) slug: String,
    #[serde(default)]
    pub(crate) position_sec: u64,
}

pub(crate) async fn api_record_history(
    State(state): State<Arc<UiState>>,
    Json(body): Json<HistoryBody>,
) -> impl IntoResponse {
    let Ok(creator) = ChannelId::from_hex(body.creator.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid creator hex").into_response();
    };
    match state
        .daemon
        .node()
        .store()
        .record_watch_history(&creator, body.slug.trim(), body.position_sec, unix_now())
    {
        Ok(()) => StatusCode::OK.into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct WatchLaterBody {
    pub(crate) creator: String,
    pub(crate) slug: String,
}

pub(crate) async fn api_toggle_watch_later(
    State(state): State<Arc<UiState>>,
    Json(body): Json<WatchLaterBody>,
) -> impl IntoResponse {
    let Ok(creator) = ChannelId::from_hex(body.creator.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid creator hex").into_response();
    };
    match state
        .daemon
        .node()
        .store()
        .toggle_watch_later(&creator, body.slug.trim(), unix_now())
    {
        Ok(saved) => (StatusCode::OK, Json(serde_json::json!({ "saved": saved }))).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// Returns a YouTube-style Channel Page snapshot (avatar, banner, bio, tips, videos, sponsors).
pub(crate) async fn api_channel(
    State(state): State<Arc<UiState>>,
    Path(creator_hex): Path<String>,
) -> impl IntoResponse {
    let Ok(channel) = ChannelId::from_hex(creator_hex.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid creator ChannelId").into_response();
    };
    let self_ch = state.daemon.node().channel_id();
    let is_self = channel == self_ch;

    if !is_self {
        let _ = state.daemon.node().sync_channel_social(channel).await;
    }

    let meta_map = build_visual_meta_map(&state).await;
    let wl_set = watch_later_key_set(&state);
    let subs = state
        .daemon
        .node()
        .store()
        .list_subscriptions()
        .await
        .unwrap_or_default();
    let is_subscribed = subs.contains(&channel);
    let origin = if is_self {
        "local"
    } else if is_subscribed {
        "subscription"
    } else {
        "network"
    };

    let mut creations_map: HashMap<String, CreationDto> = HashMap::new();
    for env in state.daemon.node().discovered_creations() {
        if env.author == channel
            && let Some(dto) = manifest_to_dto(&state, env, origin, &meta_map, &wl_set)
        {
            creations_map.insert(dto.slug.clone(), dto);
        }
    }
    for dto in collect_channel_creations(&state, &channel, origin, &meta_map, &wl_set).await {
        creations_map.insert(dto.slug.clone(), dto);
    }
    let mut creations: Vec<CreationDto> = creations_map.into_values().collect();
    creations.sort_by_key(|a| std::cmp::Reverse(a.published_at));

    let profile = state
        .daemon
        .node()
        .store()
        .get_channel_profile(&channel)
        .await
        .ok()
        .flatten();
    let peer_info = state
        .daemon
        .node()
        .discovered_peers()
        .into_iter()
        .find(|p| p.channel_id == channel);

    let ch_hex = channel.to_hex();
    let handle = profile
        .as_ref()
        .and_then(|p| format_handle(&p.payload.slug, &channel).ok())
        .or_else(|| peer_info.as_ref().and_then(|p| p.handle.clone()))
        .unwrap_or_else(|| format!("{}…", &ch_hex[..12]));
    let display_name = profile
        .as_ref()
        .map(|p| p.payload.display_name.clone())
        .or_else(|| peer_info.as_ref().and_then(|p| p.display_name.clone()))
        .unwrap_or_else(|| handle.clone());
    let avatar_url = profile
        .as_ref()
        .and_then(|p| p.payload.avatar_blob)
        .or_else(|| peer_info.as_ref().and_then(|p| p.avatar_blob))
        .map(|b| format!("/api/thumb/{}/{}", ch_hex, b.to_hex()));
    let banner_url = profile
        .as_ref()
        .and_then(|p| p.payload.banner_blob)
        .map(|b| format!("/api/thumb/{}/{}", ch_hex, b.to_hex()));
    let payment_links: Vec<PaymentLinkDto> = profile
        .as_ref()
        .map(|p| p.payload.payment_links.iter().map(payment_to_dto).collect())
        .unwrap_or_default();
    let vanity_domain = profile.as_ref().and_then(|p| p.payload.vanity_domain.clone());
    let verified_domain = state.verified_domains.read().await.get(&channel).cloned();
    let viewed_slug = profile
        .as_ref()
        .map(|p| p.payload.slug.clone())
        .unwrap_or_else(|| {
            handle
                .trim_start_matches('@')
                .split('#')
                .next()
                .unwrap_or("")
                .to_string()
        });
    // Layer-3 Lookalike Shield: warn viewers (strictly advisory, never banning) if an unverified,
    // unsubscribed channel uses the exact same handle slug as your own or a subscribed channel.
    let mut lookalike_warning: Option<String> = None;
    if !is_self && !is_subscribed && verified_domain.is_none() && !viewed_slug.is_empty() {
        let mut trusted_ids = vec![self_ch];
        trusted_ids.extend(subs.iter().copied());
        for trusted in trusted_ids {
            if trusted == channel {
                continue;
            }
            if let Ok(Some(tprof)) = state.daemon.node().store().get_channel_profile(&trusted).await
                && tprof.payload.slug.eq_ignore_ascii_case(&viewed_slug)
            {
                let trusted_handle =
                    format_handle(&tprof.payload.slug, &trusted).unwrap_or_else(|_| tprof.payload.slug.clone());
                lookalike_warning = Some(format!(
                    "Unverified lookalike: this channel uses the same name '@{viewed_slug}' as {trusted_handle}, which has a different cryptographic ChannelId. Verify their domain or #tag before trusting."
                ));
                break;
            }
        }
    }
    let bio = profile.map(|p| p.payload.bio).unwrap_or_default();
    let online = is_self || peer_info.is_some_and(|p| p.online);

    let now = unix_now();
    let sponsors: Vec<SponsorDto> = state
        .daemon
        .node()
        .store()
        .active_sponsor_slots(&channel, "*", now)
        .await
        .unwrap_or_default()
        .iter()
        .map(|s| sponsor_to_dto(s, now))
        .collect();

    let subscriber_count = state
        .daemon
        .node()
        .store()
        .count_subscribers(&channel)
        .unwrap_or(0);

    Json(serde_json::json!({
        "channel_id": ch_hex,
        "handle": handle,
        "display_name": display_name,
        "bio": bio,
        "vanity_domain": vanity_domain,
        "verified_domain": verified_domain,
        "lookalike_warning": lookalike_warning,
        "avatar_url": avatar_url,
        "banner_url": banner_url,
        "payment_links": payment_links,
        "online": online,
        "is_self": is_self,
        "is_subscribed": is_subscribed,
        "subscriber_count": subscriber_count,
        "creations": creations,
        "active_sponsors": sponsors,
    }))
    .into_response()
}

#[derive(Deserialize)]
pub(crate) struct UpdateProfileBody {
    pub(crate) display_name: String,
    pub(crate) slug: String,
    #[serde(default)]
    pub(crate) bio: String,
    #[serde(default)]
    pub(crate) vanity_domain: Option<String>,
    #[serde(default)]
    pub(crate) avatar_path: Option<String>,
    #[serde(default)]
    pub(crate) banner_path: Option<String>,
    /// Optional so partial updates (e.g. saving `vanity_domain` during verification) preserve
    /// existing saved Ko-fi / Lightning tip links instead of wiping them to empty.
    #[serde(default)]
    pub(crate) payment_links: Option<Vec<PaymentLinkDto>>,
}

pub(crate) async fn api_update_profile(
    State(state): State<Arc<UiState>>,
    Json(body): Json<UpdateProfileBody>,
) -> impl IntoResponse {
    let display_name = body.display_name.trim().to_string();
    if display_name.is_empty() || display_name.chars().count() > 80 {
        return (StatusCode::BAD_REQUEST, "display name must be 1..80 characters").into_response();
    }
    if body.bio.len() > MAX_BIO_BYTES {
        return (StatusCode::BAD_REQUEST, "bio exceeds 2 KiB limit").into_response();
    }

    let validated_payments = if let Some(raw_links) = body.payment_links {
        let mut parsed = Vec::new();
        for item in raw_links.into_iter().take(6) {
            let val = item.value.trim().to_string();
            if val.is_empty() {
                continue;
            }
            match item.kind.trim().to_ascii_lowercase().as_str() {
                "fiat" => {
                    if !is_safe_external_url(&val) {
                        return (
                            StatusCode::BAD_REQUEST,
                            "support link URL must start with https:// or http://",
                        )
                            .into_response();
                    }
                    let label = if item.label.trim().is_empty() {
                        "Support Creator".to_string()
                    } else {
                        item.label.trim().chars().take(48).collect()
                    };
                    parsed.push(PaymentMethod::FiatLink { label, url: val });
                }
                "bolt12" => parsed.push(PaymentMethod::Bolt12Offer { offer: val }),
                "monero" => parsed.push(PaymentMethod::Monero { address: val }),
                _ => {}
            }
        }
        parsed
    } else {
        // Omitted `payment_links`: preserve any existing saved tip/support links.
        let self_ch = state.daemon.node().channel_id();
        state
            .daemon
            .node()
            .store()
            .get_channel_profile(&self_ch)
            .await
            .ok()
            .flatten()
            .map(|p| p.payload.payment_links)
            .unwrap_or_default()
    };

    // Validate optional `vanity_domain` BEFORE publishing/mutating the profile so an invalid
    // address never leaves a half-saved profile update (`W3-P1-4`).
    let validated_vanity_domain: Option<Option<String>> = match body.vanity_domain.as_deref() {
        Some(raw_dom) => {
            let normalized = normalize_verification_target(raw_dom).map(|t| t.display_target);
            if !raw_dom.trim().is_empty() && normalized.is_none() {
                return (
                    StatusCode::BAD_REQUEST,
                    "invalid address (examples: github.com/yourname/repo, yourname.github.io/Repo, or yourdomain.com)",
                )
                    .into_response();
            }
            Some(normalized)
        }
        None => None,
    };

    let avatar_buf = body
        .avatar_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let banner_buf = body
        .banner_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);

    let res = state
        .daemon
        .node()
        .publish_channel_profile_full(
            display_name,
            body.slug,
            body.bio,
            avatar_buf.as_deref(),
            banner_buf.as_deref(),
            validated_payments,
        )
        .await;

    if let Some(ref ap) = avatar_buf {
        cleanup_staged_upload(&state, ap).await;
    }
    if let Some(ref bp) = banner_buf {
        cleanup_staged_upload(&state, bp).await;
    }

    match res {
        Ok(mut env) => {
            if let Some(normalized) = validated_vanity_domain
                && let Ok(updated) = state
                    .daemon
                    .node()
                    .set_channel_vanity_domain(normalized)
                    .await
            {
                env = updated;
            }
            let handle = format_handle(&env.payload.slug, &env.author).unwrap_or_default();
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "handle": handle,
                    "display_name": env.payload.display_name,
                    "vanity_domain": env.payload.vanity_domain,
                })),
            )
                .into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct UploadQuery {
    #[serde(default = "default_upload_name")]
    pub(crate) filename: String,
}

pub(crate) async fn api_upload_file(
    State(state): State<Arc<UiState>>,
    Query(q): Query<UploadQuery>,
    body: Body,
) -> impl IntoResponse {
    let uploads_dir = state.daemon.node().data_dir().join("uploads");
    if let Err(e) = tokio::fs::create_dir_all(&uploads_dir).await {
        return (StatusCode::INTERNAL_SERVER_ERROR, format!("mkdir uploads: {e}")).into_response();
    }
    let safe = sanitize_filename(&q.filename);
    let seq = UPLOAD_STAGE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dest = uploads_dir.join(format!("{}-{seq}-{safe}", unix_now()));
    let mut file = match tokio::fs::File::create(&dest).await {
        Ok(f) => f,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, format!("create upload: {e}")).into_response(),
    };

    let mut stream = body.into_data_stream();
    let mut total_bytes: u64 = 0;
    while let Some(chunk) = stream.next().await {
        match chunk {
            Ok(bytes) => {
                if let Err(e) = file.write_all(&bytes).await {
                    drop(file);
                    let _ = tokio::fs::remove_file(&dest).await;
                    return (StatusCode::INTERNAL_SERVER_ERROR, format!("write upload: {e}")).into_response();
                }
                total_bytes += bytes.len() as u64;
            }
            Err(e) => {
                drop(file);
                let _ = tokio::fs::remove_file(&dest).await;
                return (StatusCode::BAD_REQUEST, format!("read upload stream: {e}")).into_response();
            }
        }
    }
    let _ = file.flush().await;
    drop(file);
    let abs_dest = std::path::absolute(&dest).unwrap_or(dest);

    (
        StatusCode::OK,
        Json(serde_json::json!({
            "path": abs_dest.to_string_lossy(),
            "size_bytes": total_bytes,
        })),
    )
        .into_response()
}

pub(crate) async fn save_bounded_upload(
    state: &UiState,
    filename: &str,
    prefix: &str,
    max_bytes: usize,
    body: Body,
) -> Response {
    let uploads_dir = state.daemon.node().data_dir().join("uploads");
    if let Err(e) = tokio::fs::create_dir_all(&uploads_dir).await {
        return (StatusCode::INTERNAL_SERVER_ERROR, format!("mkdir uploads: {e}")).into_response();
    }
    let safe = sanitize_filename(filename);
    let seq = UPLOAD_STAGE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dest = uploads_dir.join(format!("{}-{seq}-{prefix}-{safe}", unix_now()));
    let mut file = match tokio::fs::File::create(&dest).await {
        Ok(f) => f,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, format!("create upload: {e}")).into_response(),
    };

    let mut stream = body.into_data_stream();
    let mut total_bytes: usize = 0;
    while let Some(chunk) = stream.next().await {
        match chunk {
            Ok(bytes) => {
                total_bytes += bytes.len();
                if total_bytes > max_bytes {
                    drop(file);
                    let _ = tokio::fs::remove_file(&dest).await;
                    // Drain a bounded tail of the incoming HTTP/1.1 body before replying 413 so
                    // Hyper does not tear down the loopback socket with TCP RST mid-upload (which
                    // makes browsers fire `xhr.onerror` / "Upload network error" and hide the 413).
                    let mut drained = total_bytes;
                    let drain_cap = max_bytes.saturating_add(32 * 1024 * 1024);
                    while drained < drain_cap {
                        match stream.next().await {
                            Some(Ok(extra)) => drained = drained.saturating_add(extra.len()),
                            _ => break,
                        }
                    }
                    let limit_mb = (max_bytes / (1024 * 1024)).max(1);
                    return (
                        StatusCode::PAYLOAD_TOO_LARGE,
                        format!("uploaded file exceeds the {limit_mb} MB size limit"),
                    )
                        .into_response();
                }
                if let Err(e) = file.write_all(&bytes).await {
                    drop(file);
                    let _ = tokio::fs::remove_file(&dest).await;
                    return (StatusCode::INTERNAL_SERVER_ERROR, format!("write upload: {e}"))
                        .into_response();
                }
            }
            Err(e) => {
                drop(file);
                let _ = tokio::fs::remove_file(&dest).await;
                return (StatusCode::BAD_REQUEST, format!("read stream: {e}")).into_response();
            }
        }
    }
    let _ = file.flush().await;
    drop(file);
    let abs_dest = std::path::absolute(&dest).unwrap_or(dest);

    (
        StatusCode::OK,
        Json(serde_json::json!({ "path": abs_dest.to_string_lossy() })),
    )
        .into_response()
}

pub(crate) async fn api_upload_thumbnail(
    State(state): State<Arc<UiState>>,
    Query(q): Query<UploadQuery>,
    body: Body,
) -> impl IntoResponse {
    save_bounded_upload(&state, &q.filename, "img", MAX_IMAGE_BYTES, body).await
}

pub(crate) async fn api_upload_caption(
    State(state): State<Arc<UiState>>,
    Query(q): Query<UploadQuery>,
    body: Body,
) -> impl IntoResponse {
    save_bounded_upload(&state, &q.filename, "vtt", MAX_CAPTION_BYTES, body).await
}

#[derive(Deserialize, Default)]
pub(crate) struct ThumbnailQuery {
    #[serde(default)]
    pub(crate) confirm: bool,
}

pub(crate) async fn api_thumbnail(
    State(state): State<Arc<UiState>>,
    Path((creator_hex, blob_hex)): Path<(String, String)>,
    Query(q): Query<ThumbnailQuery>,
) -> impl IntoResponse {
    let Ok(creator) = ChannelId::from_hex(&creator_hex) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let Ok(blob) = BlobHash::from_hex(&blob_hex) else {
        return StatusCode::BAD_REQUEST.into_response();
    };

    let self_ch = state.daemon.node().channel_id();
    let is_self = creator == self_ch;
    let is_sub = state
        .daemon
        .node()
        .store()
        .is_subscribed_sync(&creator)
        .unwrap_or(false);
    let has_verified_dom = state.verified_domains.read().await.contains_key(&creator);
    let is_lan_or_boot = matches!(
        state.daemon.node().peer_discovery_source(&creator).as_deref(),
        Some("lan-mdns" | "bootstrap")
    );
    let is_trusted = is_self || is_sub || has_verified_dom || is_lan_or_boot;

    // `VULN-1` Zero-Solicitation Thumbnail Gate: never download or cache 0-trust stranger
    // thumbnails unless the viewer explicitly clicked to preview (`?confirm=1`).
    if !is_trusted && !q.confirm {
        return (
            StatusCode::FORBIDDEN,
            "unverified 0-trust remote thumbnail requires explicit user click (?confirm=1)",
        )
            .into_response();
    }

    match state
        .daemon
        .node()
        .read_blob_bytes_ephemeral(creator, blob, MAX_IMAGE_BYTES, is_self || is_sub)
        .await
    {
        Ok(bytes) => {
            let content_type = if bytes.starts_with(b"\x89PNG") {
                "image/png"
            } else if bytes.starts_with(b"RIFF") && bytes.len() > 12 && &bytes[8..12] == b"WEBP" {
                "image/webp"
            } else {
                "image/jpeg"
            };
            let cache_header = if is_self || is_sub {
                "public, max-age=86400"
            } else {
                "private, no-store"
            };
            let mut resp = Response::new(Body::from(bytes));
            resp.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static(content_type),
            );
            resp.headers_mut().insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static(cache_header),
            );
            resp
        }
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

pub(crate) async fn api_caption_vtt(
    State(state): State<Arc<UiState>>,
    Path((creator_hex, blob_hex)): Path<(String, String)>,
) -> impl IntoResponse {
    let Ok(creator) = ChannelId::from_hex(&creator_hex) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let Ok(blob) = BlobHash::from_hex(&blob_hex) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let pin_permanently = creator == state.daemon.node().channel_id()
        || state
            .daemon
            .node()
            .store()
            .is_subscribed_sync(&creator)
            .unwrap_or(false);

    match state
        .daemon
        .node()
        .read_blob_bytes_ephemeral(creator, blob, MAX_CAPTION_BYTES, pin_permanently)
        .await
    {
        Ok(bytes) => {
            let mut resp = Response::new(Body::from(bytes));
            resp.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/vtt; charset=utf-8"),
            );
            resp
        }
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

pub(crate) const DEFAULT_DISCOVER_PAGE_LIMIT: usize = 24;
pub(crate) const MAX_DISCOVER_PAGE_LIMIT: usize = 200;
pub(crate) const DEFAULT_FEATURED_PEER_LIMIT: usize = 12;
pub(crate) const DEFAULT_SWARM_PEER_LIMIT: usize = 48;
pub(crate) const MAX_PER_CREATOR_PER_HOME_PASS: usize = 2;

#[derive(Deserialize)]
pub(crate) struct DiscoverQuery {
    #[serde(default)]
    pub(crate) q: String,
    #[serde(default)]
    pub(crate) topic: String,
    #[serde(default)]
    pub(crate) scope: String,
    #[serde(default)]
    pub(crate) kind: String,
    #[serde(default)]
    pub(crate) internet: bool,
    #[serde(default)]
    pub(crate) include_unverified: Option<bool>,
    #[serde(default)]
    pub(crate) limit: Option<usize>,
    #[serde(default)]
    pub(crate) offset: usize,
    #[serde(default)]
    pub(crate) diversify: Option<bool>,
    #[serde(default)]
    pub(crate) peer_limit: Option<usize>,
}

/// Deterministic, lossless round-robin creator interleaving (`v0.7.3` million-peer feed scaling).
///
/// Why: Without creator diversity, a single channel bulk-importing 200 videos monopolizes Page 1
/// (`0..24`) and buries every other subscribed creator. Grouping in order of each creator's highest-
/// ranked video and emitting up to `max_per_pass` (`2`) videos per creator per pass keeps Page 1
/// balanced like YouTube while preserving 100% of items deterministically across `offset` pages.
pub(crate) fn diversify_home_feed(
    sorted_items: Vec<CreationDto>,
    max_per_pass: usize,
) -> Vec<CreationDto> {
    if sorted_items.len() <= max_per_pass || max_per_pass == 0 {
        return sorted_items;
    }
    let total = sorted_items.len();
    let mut creator_order: Vec<String> = Vec::new();
    let mut buckets: std::collections::HashMap<String, std::collections::VecDeque<CreationDto>> =
        std::collections::HashMap::new();
    for item in sorted_items {
        if !buckets.contains_key(&item.creator) {
            creator_order.push(item.creator.clone());
        }
        buckets
            .entry(item.creator.clone())
            .or_default()
            .push_back(item);
    }
    if creator_order.len() <= 1 {
        return buckets
            .into_values()
            .next()
            .map(Into::into)
            .unwrap_or_default();
    }

    let mut out = Vec::with_capacity(total);
    while out.len() < total {
        let mut progressed = false;
        for creator in &creator_order {
            if let Some(q) = buckets.get_mut(creator) {
                for _ in 0..max_per_pass {
                    if let Some(item) = q.pop_front() {
                        out.push(item);
                        progressed = true;
                    } else {
                        break;
                    }
                }
            }
        }
        if !progressed {
            break;
        }
    }
    out
}

pub(crate) async fn api_discover(
    State(state): State<Arc<UiState>>,
    Query(query): Query<DiscoverQuery>,
) -> impl IntoResponse {
    let safety_policy = state.daemon.node().load_safety_policy();
    let family_blocks_search =
        safety_policy.family_mode_enabled && safety_policy.family_disable_global_search;
    let q_trimmed = if family_blocks_search {
        ""
    } else {
        query.q.trim()
    };

    // Class 1A prohibited CSAM search-query deterrence (`VULN-8`, Australian BOSE Class 1A standard):
    // block explicit prohibited queries client-side BEFORE querying Tantivy or the public DHT, and
    // return confidential prevention/reporting signposts (*Stop It Now!* & *eSafety*).
    if !q_trimmed.is_empty() && localpeer_proto::is_prohibited_class1a_search_query(q_trimmed) {
        return Json(serde_json::json!({
            "items": [],
            "total_items": 0,
            "offset": 0,
            "limit": DEFAULT_DISCOVER_PAGE_LIMIT,
            "has_more": false,
            "next_offset": 0,
            "top_item_keys": [],
            "featured_peers": [],
            "peers": [],
            "total_peer_count": 0,
            "online_peer_count": 0,
            "class1a_search_blocked": true,
            "class1a_warning": "Search blocked: LocalPeer prohibits Child Sexual Exploitation and Abuse Material (Class 1A). Seeking, viewing, or distributing CSAM is a serious criminal offense worldwide.",
            "helplines": localpeer_proto::class1a_deterrence_helplines(),
            "family_mode_enabled": safety_policy.family_mode_enabled,
            "family_hide_comments": safety_policy.family_hide_comments,
            "family_disable_global_search": safety_policy.family_disable_global_search,
            "safe_mode_default": safety_policy.safe_mode_default,
            "wot_ranking_enabled": safety_policy.wot_ranking_enabled,
            "discover_trusted_only": true,
            "quarantined_unverified_count": 0,
        }));
    }

    let include_unverified = query
        .include_unverified
        .unwrap_or(!safety_policy.discover_trusted_only_default);
    let explicit_ch_lookup = if !family_blocks_search
        && q_trimmed.len() == 64
        && q_trimmed.chars().all(|c| c.is_ascii_hexdigit())
    {
        ChannelId::from_hex(q_trimmed).ok()
    } else {
        None
    };
    let topic_trimmed = query.topic.trim().trim_start_matches('#').to_ascii_lowercase();
    let topic_opt = if !topic_trimmed.is_empty() && topic_trimmed != "all" {
        Some(topic_trimmed.as_str())
    } else {
        None
    };

    if !family_blocks_search
        && q_trimmed.len() == 64
        && q_trimmed.chars().all(|c| c.is_ascii_hexdigit())
        && let Ok(summary) = state.daemon.node().connect_and_discover_peer(q_trimmed).await
    {
        for env in state.daemon.node().discovered_creations() {
            if env.author == summary.channel_id {
                let _ = state
                    .search
                    .index_creation(env.author, &env.payload, None)
                    .await;
            }
        }
    } else if !family_blocks_search && query.internet {
        let found = state
            .daemon
            .node()
            .search_internet(q_trimmed, topic_opt)
            .await;
        if !found.is_empty() {
            for env in state.daemon.node().discovered_creations() {
                let _ = state
                    .search
                    .index_creation(env.author, &env.payload, None)
                    .await;
            }
        }
    }

    let raw_peers = state.daemon.node().discovered_peers();
    let online_peer_count = raw_peers.iter().filter(|p| p.online).count();
    let self_ch = state.daemon.node().channel_id();
    let self_hex = self_ch.to_hex();
    let subs: std::collections::HashSet<ChannelId> = state
        .daemon
        .node()
        .store()
        .list_subscriptions()
        .await
        .unwrap_or_default()
        .into_iter()
        .collect();

    // Use cryptographically verified `@domain` proofs cached in `state.verified_domains`
    // so unverified vanity claims can never spoof a Web-of-Trust boost.
    let verified_domains = state.verified_domains.read().await.clone();
    let (_direct_subs_wot, two_hop_wot) = state.daemon.node().wot_follow_graph().await;

    let mut quarantined_unverified_count = 0usize;
    let mut all_items: Vec<CreationDto> = Vec::new();
    for mut item in collect_all_known_creations(&state).await.into_values() {
        let Ok(creator_ch) = ChannelId::from_hex(&item.creator) else {
            continue;
        };
        let blob_opt = BlobHash::from_hex(&item.blob).ok();
        let phash_opt = item
            .provenance_phash
            .as_deref()
            .and_then(|h| localpeer_proto::PerceptualHash::from_hex(h).ok());
        let frame_phashes_parsed: Vec<localpeer_proto::PerceptualHash> = item
            .frame_phashes
            .iter()
            .filter_map(|h| localpeer_proto::PerceptualHash::from_hex(h).ok())
            .collect();
        let is_self = item.creator == self_hex;
        let is_subscribed = subs.contains(&creator_ch);

        let eval = safety_policy.evaluate_creation_with_frames(
            &creator_ch,
            blob_opt.as_ref(),
            phash_opt.as_ref(),
            &frame_phashes_parsed,
            &item.tags,
            is_subscribed,
            is_self,
        );
        if !eval.allowed {
            continue;
        }
        let peer_src = state.daemon.node().peer_discovery_source(&creator_ch);
        let is_trusted = is_self
            || is_subscribed
            || verified_domains.contains_key(&creator_ch)
            || two_hop_wot.contains_key(&creator_ch)
            || matches!(
                peer_src.as_deref(),
                Some("lan-mdns" | "bootstrap" | "subscribe" | "subscription" | "direct")
            );
        item.is_trusted_channel = is_trusted;

        // `VULN-6` 0-trust burner key quarantine: hide unsolicited anonymous global-gossip/DHT
        // broadcasts from default Discover unless the user opts into `include_unverified` or
        // explicitly pasted that creator's 64-hex `ChannelId`.
        if !is_trusted && !include_unverified && explicit_ch_lookup != Some(creator_ch) {
            quarantined_unverified_count += 1;
            continue;
        }

        item.safety_blurred = eval.blurred;
        item.safety_labels = eval.labels;
        item.safety_reasons = eval.reasons;
        item.wot_score = localpeer_proto::compute_wot_discover_score(localpeer_proto::WotScoreInput {
            is_self,
            is_subscribed,
            has_verified_domain: verified_domains.contains_key(&creator_ch),
            active_peer_count: if item.origin == "local" {
                1
            } else {
                raw_peers
                    .iter()
                    .filter(|p| p.online && p.channel_id == creator_ch)
                    .count() as u32
            },
            has_advisory_label: !item.safety_labels.is_empty(),
            published_at: item.published_at,
        });
        all_items.push(item);
    }

    let scope = query.scope.trim().to_ascii_lowercase();
    if !scope.is_empty() && scope != "all" {
        all_items.retain(|item| item.origin == scope);
    }

    let kind_filter = query.kind.trim().to_ascii_lowercase();
    if !kind_filter.is_empty() && kind_filter != "all" {
        all_items.retain(|item| item.kind == kind_filter);
    }

    // Pre-sort deterministically with `(creator, slug)` tie-breakers so `HashMap::into_values()`
    // randomization never shuffles batch-imported items sharing the same `published_at` second
    // across refreshes or paginated `offset` requests.
    if safety_policy.wot_ranking_enabled {
        all_items.sort_by(|a, b| {
            b.wot_score
                .cmp(&a.wot_score)
                .then_with(|| b.published_at.cmp(&a.published_at))
                .then_with(|| a.creator.cmp(&b.creator))
                .then_with(|| a.slug.cmp(&b.slug))
        });
    } else {
        all_items.sort_by(|a, b| {
            b.published_at
                .cmp(&a.published_at)
                .then_with(|| a.creator.cmp(&b.creator))
                .then_with(|| a.slug.cmp(&b.slug))
        });
    }

    let mut results: Vec<CreationDto> = if !q_trimmed.is_empty() {
        let q_lower = q_trimmed.to_ascii_lowercase();
        let q_no_at = q_lower.trim_start_matches('@');
        let hits = state.search.search(q_trimmed, 80).await.unwrap_or_default();
        let mut matched = Vec::new();
        for hit in hits {
            let creator_hex = hit.creator.to_hex();
            if let Some(pos) = all_items
                .iter()
                .position(|item| item.creator == creator_hex && item.slug == hit.slug)
            {
                matched.push(all_items.remove(pos));
            }
        }
        for item in all_items {
            if item.creator.to_ascii_lowercase().contains(q_no_at)
                || item.creator_handle.to_ascii_lowercase().contains(q_no_at)
                || item.title.to_ascii_lowercase().contains(&q_lower)
                || item.description_md.to_ascii_lowercase().contains(&q_lower)
                || item
                    .tags
                    .iter()
                    .any(|t| t.to_ascii_lowercase().contains(q_lower.trim_start_matches('#')))
            {
                matched.push(item);
            }
        }
        matched
    } else {
        all_items
    };

    if let Some(topic) = topic_opt {
        results.retain(|item| {
            item.tags
                .iter()
                .any(|t| t.trim_start_matches('#').eq_ignore_ascii_case(topic))
        });
    }

    let should_diversify = query.diversify.unwrap_or(
        q_trimmed.is_empty() && explicit_ch_lookup.is_none() && scope != "local",
    );
    if should_diversify {
        results = diversify_home_feed(results, MAX_PER_CREATOR_PER_HOME_PASS);
    }

    let total_items = results.len();
    let effective_limit = query
        .limit
        .unwrap_or(DEFAULT_DISCOVER_PAGE_LIMIT)
        .clamp(1, MAX_DISCOVER_PAGE_LIMIT);
    let effective_offset = query.offset.min(total_items);
    let page_end = effective_offset.saturating_add(effective_limit).min(total_items);
    let has_more = page_end < total_items;

    let top_item_keys: Vec<String> = results
        .iter()
        .take(DEFAULT_DISCOVER_PAGE_LIMIT)
        .map(|i| format!("{}/{}", i.creator, i.slug))
        .collect();
    let paged_items: Vec<CreationDto> = results
        .into_iter()
        .skip(effective_offset)
        .take(effective_limit)
        .collect();

    // Rank peers by trust + online status so million-peer gossip chatter never floods the Homepage:
    // - `featured_peers`: strictly Subscribed / Verified `@domain` / 2-Hop WoT / LAN channels (max 12),
    //   preventing random unsubscribed internet peers from ever dumping onto the Home strip.
    // - `peers`: bounded to `peer_limit` (default 48) for the optional collapsible Swarm Peers drawer.
    let mut ranked_raw_peers = raw_peers;
    ranked_raw_peers.sort_by(|a, b| {
        let a_sub = subs.contains(&a.channel_id);
        let b_sub = subs.contains(&b.channel_id);
        let a_ver = verified_domains.contains_key(&a.channel_id);
        let b_ver = verified_domains.contains_key(&b.channel_id);
        let a_tier = localpeer_node::discovery_source_tier(&a.source);
        let b_tier = localpeer_node::discovery_source_tier(&b.source);
        b.online
            .cmp(&a.online)
            .then_with(|| b_sub.cmp(&a_sub))
            .then_with(|| b_ver.cmp(&a_ver))
            .then_with(|| b_tier.cmp(&a_tier))
            .then_with(|| b.last_seen_unix.cmp(&a.last_seen_unix))
    });
    let total_peer_count = ranked_raw_peers.len();
    let featured_peers: Vec<PeerDto> = ranked_raw_peers
        .iter()
        .filter(|p| {
            subs.contains(&p.channel_id)
                || verified_domains.contains_key(&p.channel_id)
                || two_hop_wot.contains_key(&p.channel_id)
                || matches!(
                    p.source.as_str(),
                    "lan-mdns" | "bootstrap" | "subscribe" | "subscription" | "direct"
                )
        })
        .take(DEFAULT_FEATURED_PEER_LIMIT)
        .map(peer_to_dto)
        .collect();

    let effective_peer_limit = query
        .peer_limit
        .unwrap_or(DEFAULT_SWARM_PEER_LIMIT)
        .min(MAX_DISCOVER_PAGE_LIMIT);
    let peers: Vec<PeerDto> = ranked_raw_peers
        .iter()
        .take(effective_peer_limit)
        .map(peer_to_dto)
        .collect();

    Json(serde_json::json!({
        "items": paged_items,
        "total_items": total_items,
        "offset": effective_offset,
        "limit": effective_limit,
        "has_more": has_more,
        "next_offset": page_end,
        "top_item_keys": top_item_keys,
        "featured_peers": featured_peers,
        "peers": peers,
        "total_peer_count": total_peer_count,
        "online_peer_count": online_peer_count,
        "class1a_search_blocked": false,
        "family_mode_enabled": safety_policy.family_mode_enabled,
        "family_hide_comments": safety_policy.family_hide_comments,
        "family_disable_global_search": safety_policy.family_disable_global_search,
        "safe_mode_default": safety_policy.safe_mode_default,
        "wot_ranking_enabled": safety_policy.wot_ranking_enabled,
        "discover_trusted_only": !include_unverified,
        "quarantined_unverified_count": quarantined_unverified_count,
    }))
}

#[derive(Deserialize)]
pub(crate) struct DiscoverPeerBody {
    pub(crate) target: String,
}

pub(crate) async fn api_discover_peer(
    State(state): State<Arc<UiState>>,
    Json(body): Json<DiscoverPeerBody>,
) -> impl IntoResponse {
    match state
        .daemon
        .node()
        .connect_and_discover_peer(&body.target)
        .await
    {
        Ok(summary) => {
            for env in state.daemon.node().discovered_creations() {
                if env.author == summary.channel_id {
                    let _ = state
                        .search
                        .index_creation(env.author, &env.payload, None)
                        .await;
                }
            }
            (StatusCode::OK, Json(summary)).into_response()
        }
        Err(e) => (StatusCode::BAD_GATEWAY, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct DiscoverySettingsBody {
    pub(crate) public_discovery: bool,
}

pub(crate) async fn api_discovery_settings(
    State(state): State<Arc<UiState>>,
    Json(body): Json<DiscoverySettingsBody>,
) -> impl IntoResponse {
    match state
        .daemon
        .node()
        .set_public_discovery(body.public_discovery)
        .await
    {
        Ok(()) => (
            StatusCode::OK,
            Json(serde_json::json!({ "public_discovery": body.public_discovery })),
        )
            .into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// Lightweight read-only liveness check used by the static `#watch` launcher & MV3 extension.
pub(crate) async fn api_health(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let (handle, display_name, _, _, _, _) = current_local_profile(&state).await;
    Json(serde_json::json!({
        "ok": true,
        "handle": handle,
        "display_name": display_name,
        "channel_id": state.daemon.node().channel_id().to_hex(),
    }))
}

#[derive(Deserialize)]
pub(crate) struct ResolveWatchQuery {
    pub(crate) target: String,
}

/// Resolves a `#watch/<creator>/<blob>` or legacy `#watch/<blob>` deep-link target into a
/// playable `CreationDto`, automatically dialing `<creator>` over P2P/DHT if not yet cached.
pub(crate) async fn api_resolve_watch(
    State(state): State<Arc<UiState>>,
    Query(q): Query<ResolveWatchQuery>,
) -> impl IntoResponse {
    let raw = q.target.trim().trim_start_matches("#watch/").trim_start_matches('/');
    let (creator_opt, blob_hex) = if let Some((c, b)) = raw.split_once('/') {
        (Some(c.trim().to_ascii_lowercase()), b.trim().to_ascii_lowercase())
    } else {
        (None, raw.to_ascii_lowercase())
    };

    let Ok(blob) = BlobHash::from_hex(&blob_hex) else {
        return (StatusCode::BAD_REQUEST, "invalid watch blob hash").into_response();
    };
    let creator_parsed = match creator_opt {
        Some(ref c) => match ChannelId::from_hex(c) {
            Ok(ch) => Some(ch),
            Err(_) => return (StatusCode::BAD_REQUEST, "invalid creator hex").into_response(),
        },
        None => None,
    };
    let safety_policy = state.daemon.node().load_safety_policy();
    if safety_policy.is_blob_refused(&blob)
        || creator_parsed
            .as_ref()
            .is_some_and(|ch| safety_policy.is_channel_refused(ch))
    {
        return (
            StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS,
            "watch target is blocked by your local safety refusal policy",
        )
            .into_response();
    }

    let mut known = collect_all_known_creations(&state).await;
    if let Some(found) = known.values().find(|dto| {
        dto.blob == blob_hex
            && creator_parsed
                .as_ref()
                .is_none_or(|ch| dto.creator == ch.to_hex())
    }) {
        return (StatusCode::OK, Json(found.clone())).into_response();
    }

    // If creator was provided and not yet discovered locally, dial them over P2P/DHT (5s bound).
    if let Some(ch) = creator_parsed {
        let ch_hex = ch.to_hex();
        if ch != state.daemon.node().channel_id() {
            let _ = tokio::time::timeout(
                std::time::Duration::from_secs(5),
                state.daemon.node().connect_and_discover_peer(&ch_hex),
            )
            .await;
            known = collect_all_known_creations(&state).await;
            if let Some(found) = known
                .values()
                .find(|dto| dto.blob == blob_hex && dto.creator == ch_hex)
            {
                return (StatusCode::OK, Json(found.clone())).into_response();
            }
        }

        // Synthesize a minimal playable DTO so direct creator/blob links still stream over P2P.
        let synthetic = CreationDto {
            share_url: format!("{SHARE_LINK_BASE}{ch_hex}/{blob_hex}"),
            creator: ch_hex.clone(),
            creator_handle: format!("{}…", &ch_hex[..12]),
            creator_avatar_url: None,
            origin: "network".to_string(),
            kind: "video".to_string(),
            slug: format!("p2p-{}", &blob_hex[..8]),
            title: format!("P2P Shared Media ({}…)", &blob_hex[..12]),
            description_md: "Opened directly via privacy-preserving LocalPeer #watch link.".to_string(),
            tags: vec![],
            blob: blob_hex.clone(),
            byte_len: 0,
            duration_ms: None,
            thumbnail_url: None,
            caption_url: None,
            chapters: vec![],
            stream_url: state.daemon.node().http_blob_url(&blob),
            renditions: vec![RenditionDto {
                label: "original".to_string(),
                mime_type: "video/mp4".to_string(),
                blob: blob_hex.clone(),
                byte_len: 0,
                width: None,
                height: None,
                stream_url: state.daemon.node().http_blob_url(&blob),
            }],
            published_at: unix_now(),
            in_watch_later: false,
            youtube_mirror_video_id: None,
            member_tier_key_id: None,
            has_member_access: true,
            provenance_phash: None,
            frame_phashes: Vec::new(),
            provenance_status: "original".to_string(),
            provenance_original_creator: None,
            provenance_original_slug: None,
            remixed_from: vec![],
            safety_blurred: false,
            safety_labels: Vec::new(),
            safety_reasons: Vec::new(),
            is_trusted_channel: false,
            wot_score: 0,
        };
        return (StatusCode::OK, Json(synthetic)).into_response();
    }

    (
        StatusCode::NOT_FOUND,
        "blob not found in local or discovered catalogs; share links with #watch/<creator>/<blob> enable global DHT lookup",
    )
        .into_response()
}

#[derive(Deserialize)]
pub(crate) struct ResolveYouTubeQuery {
    #[serde(default)]
    pub(crate) v: String,
    #[serde(default)]
    pub(crate) channel: String,
    #[serde(default)]
    pub(crate) handle: String,
    #[serde(default)]
    pub(crate) t: u64,
    /// Optional explicit `localpeer:@slug#tag` handle discovered in a YouTube channel or video description.
    #[serde(default)]
    pub(crate) lp_handle: String,
    /// Optional explicit 64-hex LocalPeer `ChannelId` discovered via `localpeer://channel/<hex>`.
    #[serde(default)]
    pub(crate) lp_channel: String,
    /// Optional explicit `<64-hex>/<64-hex>` target discovered via `localpeer://watch/...` or `#watch/...`.
    #[serde(default)]
    pub(crate) lp_watch: String,
}

/// Read-only loopback bridge for the MV3 LocalPeer Companion extension: matches a YouTube video ID,
/// `UC...` channel ID, `@handle`, or explicit `localpeer:@slug#tag` / `localpeer://` bio link
/// strictly against this node's local + discovered P2P catalog
/// (100% offline — zero requests to YouTube or any central server).
pub(crate) async fn api_resolve_youtube(
    State(state): State<Arc<UiState>>,
    headers: axum::http::HeaderMap,
    Query(q): Query<ResolveYouTubeQuery>,
) -> impl IntoResponse {
    let fallback_host = match state.bound_port {
        Some(p) => format!("127.0.0.1:{p}"),
        None => "127.0.0.1:4780".to_string(),
    };
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .filter(|h| is_allowed_bound_host(h, state.bound_port))
        .unwrap_or(&fallback_host);
    let app_base = format!("http://{host}");

    let t_suffix = if q.t > 0 {
        format!("&t={}", q.t)
    } else {
        String::new()
    };

    // 0. Explicit `localpeer://watch/<64-hex>/<64-hex>` or `#watch/...` link found in description.
    let lp_watch = q.lp_watch.trim();
    if let Some((creator_hex, blob_hex)) = lp_watch.split_once('/')
        && is_hex64(creator_hex)
        && is_hex64(blob_hex)
    {
        let c_low = creator_hex.to_ascii_lowercase();
        let b_low = blob_hex.to_ascii_lowercase();
        return Json(serde_json::json!({
            "matched": true,
            "match_kind": "video",
            "creator_handle": format!("{}…", &c_low[..10]),
            "watch_url": format!("{app_base}/?watch={c_low}/{b_low}{t_suffix}"),
            "channel_url": format!("{app_base}/?channel={c_low}"),
            "app_url": format!("{app_base}/"),
        }))
        .into_response();
    }

    let known = collect_all_known_creations(&state).await;
    let video_id = normalize_youtube_video_id(&q.v);

    // 1. Exact video match by `youtube_mirror_video_id` (best experience: preserves timestamp `t`).
    if let Some(ref vid) = video_id
        && let Some(dto) = known.values().find(|c| {
            c.youtube_mirror_video_id
                .as_deref()
                .is_some_and(|m| m.eq_ignore_ascii_case(vid))
        })
    {
        return Json(serde_json::json!({
            "matched": true,
            "match_kind": "video",
            "title": dto.title,
            "creator_handle": dto.creator_handle,
            "watch_url": format!("{app_base}/?watch={}/{}{t_suffix}", dto.creator, dto.blob),
            "channel_url": format!("{app_base}/?channel={}", dto.creator),
            "app_url": format!("{app_base}/"),
        }))
        .into_response();
    }

    // 1b. Explicit `localpeer://channel/<64-hex>` declared in the creator's bio/description.
    let lp_channel = q.lp_channel.trim();
    if is_hex64(lp_channel) {
        let ch_low = lp_channel.to_ascii_lowercase();
        let meta = build_visual_meta_map(&state).await;
        let handle_label = ChannelId::from_hex(&ch_low)
            .ok()
            .and_then(|cid| meta.get(&cid).map(|m| m.handle.clone()))
            .unwrap_or_else(|| format!("{}…", &ch_low[..10]));
        return Json(serde_json::json!({
            "matched": true,
            "match_kind": "channel",
            "creator_handle": handle_label,
            "channel_url": format!("{app_base}/?channel={ch_low}"),
            "app_url": format!("{app_base}/"),
        }))
        .into_response();
    }

    // 1c. Explicit `localpeer:@slug#tag` handle declared in the creator's YouTube bio/description.
    // Validate strictly to safe ASCII handle characters so hostile page text cannot inject query params.
    let lp_handle_clean = q
        .lp_handle
        .trim()
        .strip_prefix("localpeer:")
        .unwrap_or(q.lp_handle.trim())
        .trim();
    if lp_handle_clean.starts_with('@')
        && lp_handle_clean.contains('#')
        && lp_handle_clean.len() <= 80
        && lp_handle_clean
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '@' | '#' | '-' | '_' | '.'))
    {
        let meta = build_visual_meta_map(&state).await;
        if let Some((ch, info)) = meta
            .iter()
            .find(|(_, m)| m.handle.eq_ignore_ascii_case(lp_handle_clean))
        {
            return Json(serde_json::json!({
                "matched": true,
                "match_kind": "channel",
                "creator_handle": info.handle,
                "channel_url": format!("{app_base}/?channel={}", ch.to_hex()),
                "app_url": format!("{app_base}/"),
            }))
            .into_response();
        }
        // Not yet in local SQLite cache: deep-link directly into LocalPeer's DHT/mesh search for this handle.
        let encoded = lp_handle_clean.replace('#', "%23");
        return Json(serde_json::json!({
            "matched": true,
            "match_kind": "bio_handle",
            "creator_handle": lp_handle_clean,
            "channel_url": format!("{app_base}/?search={encoded}"),
            "app_url": format!("{app_base}/"),
        }))
        .into_response();
    }

    // 2. Match by imported YouTube `UC...` channel ID that has been Lifeboat-linked to LocalPeer.
    let yt_chan = q.channel.trim();
    if !yt_chan.is_empty() {
        let imported = state.imported_subs.read().await;
        if let Some(sub) = imported.iter().find(|s| {
            s.external_channel_id.eq_ignore_ascii_case(yt_chan)
                && s.linked_localpeer_channel.is_some()
        }) && let Some(ch) = sub.linked_localpeer_channel
        {
            let ch_hex = ch.to_hex();
            return Json(serde_json::json!({
                "matched": true,
                "match_kind": "channel",
                "creator_handle": sub.title,
                "channel_url": format!("{app_base}/?channel={ch_hex}"),
                "app_url": format!("{app_base}/"),
            }))
            .into_response();
        }
    }

    // 3. Match by `@handle` slug against local + discovered LocalPeer creators.
    let yt_handle = q.handle.trim().trim_start_matches('@').to_ascii_lowercase();
    if !yt_handle.is_empty() {
        let meta = build_visual_meta_map(&state).await;
        if let Some((ch, info)) = meta.iter().find(|(_, m)| {
            let slug = m
                .handle
                .trim_start_matches('@')
                .split('#')
                .next()
                .unwrap_or("");
            slug.eq_ignore_ascii_case(&yt_handle)
        }) {
            return Json(serde_json::json!({
                "matched": true,
                "match_kind": "channel",
                "creator_handle": info.handle,
                "channel_url": format!("{app_base}/?channel={}", ch.to_hex()),
                "app_url": format!("{app_base}/"),
            }))
            .into_response();
        }
    }

    Json(serde_json::json!({
        "matched": false,
        "app_url": format!("{app_base}/"),
    }))
    .into_response()
}

#[derive(Deserialize)]
pub(crate) struct WatchBody {
    pub(crate) creator: String,
    pub(crate) blob: String,
    #[serde(default)]
    pub(crate) byte_len: u64,
    #[serde(default)]
    pub(crate) member_tier_key_id: Option<String>,
}

pub(crate) async fn api_watch(
    State(state): State<Arc<UiState>>,
    Json(body): Json<WatchBody>,
) -> impl IntoResponse {
    let Ok(creator) = ChannelId::from_hex(body.creator.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid creator hex").into_response();
    };
    let Ok(blob) = BlobHash::from_hex(body.blob.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid blob hex").into_response();
    };
    let safety_policy = state.daemon.node().load_safety_policy();
    if safety_policy.is_blob_refused(&blob) || safety_policy.is_channel_refused(&creator) {
        return (
            StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS,
            "blob is blocked by your local safety refusal policy",
        )
            .into_response();
    }

    // Look up known metadata (byte length & member tier lock) if caller omitted either field.
    let mut total_size = body.byte_len;
    let mut member_tier = body
        .member_tier_key_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if total_size == 0 || member_tier.is_none() {
        let known = collect_all_known_creations(&state).await;
        let blob_hex = blob.to_hex();
        if let Some(found) = known.values().find(|c| c.blob == blob_hex) {
            if total_size == 0 {
                total_size = found.byte_len;
            }
            if member_tier.is_none() {
                member_tier = found.member_tier_key_id.clone();
            }
        }
    }

    if let Some(tier) = member_tier {
        if !state.daemon.node().has_member_access(&creator, &tier) {
            return (
                StatusCode::FORBIDDEN,
                format!("Members-only video (tier: {tier}). Import a creator LP_PASS1 pass to unlock."),
            )
                .into_response();
        }
        return (
            StatusCode::OK,
            Json(serde_json::json!({
                "stream_url": format!("/api/member-stream/{}/{}/{tier}", creator.to_hex(), blob.to_hex()),
                "fetched_from_network": creator != state.daemon.node().channel_id(),
                "progressive": false,
                "member_decrypted": true,
            })),
        )
            .into_response();
    }

    match state
        .daemon
        .node()
        .prepare_progressive_stream(creator, blob, total_size)
        .await
    {
        Ok(fetched_from_network) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "stream_url": state.daemon.node().http_blob_url(&blob),
                "fetched_from_network": fetched_from_network,
                "progressive": total_size > 0,
            })),
        )
            .into_response(),
        Err(e) => (StatusCode::BAD_GATEWAY, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct ChapterInput {
    pub(crate) start_ms: u64,
    #[serde(default)]
    pub(crate) end_ms: u64,
    pub(crate) title: String,
}

#[derive(Deserialize)]
pub(crate) struct PublishBody {
    pub(crate) file_path: String,
    #[serde(default)]
    pub(crate) thumbnail_path: Option<String>,
    #[serde(default)]
    pub(crate) caption_vtt_path: Option<String>,
    #[serde(default)]
    pub(crate) kind: String,
    #[serde(default)]
    pub(crate) optimize_mode: String,
    pub(crate) title: String,
    #[serde(default)]
    pub(crate) description_md: String,
    #[serde(default)]
    pub(crate) tags: Vec<String>,
    #[serde(default)]
    pub(crate) duration_ms: Option<u64>,
    #[serde(default)]
    pub(crate) chapters: Vec<ChapterInput>,
    #[serde(default)]
    pub(crate) youtube_mirror_video_id: Option<String>,
    #[serde(default)]
    pub(crate) member_tier_id: Option<String>,
    #[serde(default)]
    pub(crate) remixed_from: Vec<RemixCreditDto>,
    #[serde(default)]
    pub(crate) skip_auto_nsfw_tag: bool,
}

/// Optional local GPU / `-movflags +faststart` packaging before importing into `iroh-blobs`.
/// Returns `(effective_media_path, encoder_used, optional_temp_file_to_cleanup)`.
pub(crate) async fn maybe_optimize_media(
    state: &UiState,
    input: &StdPath,
    optimize_mode: &str,
) -> Result<(PathBuf, Option<String>, Option<PathBuf>), String> {
    let mode = optimize_mode.trim().to_ascii_lowercase();
    if mode.is_empty() || mode == "original" {
        return Ok((input.to_path_buf(), None, None));
    }

    let profile = match mode.as_str() {
        "faststart" => EncodeProfile {
            label: format!("faststart-{}", unix_now()),
            max_width: None,
            max_height: None,
            target_bitrate_bps: 0,
            stream_copy: true,
        },
        "gpu_av1" | "gpu_1080p" => EncodeProfile {
            label: format!("gpu1080p-{}", unix_now()),
            max_width: Some(1920),
            max_height: Some(1080),
            target_bitrate_bps: 4_500_000,
            stream_copy: false,
        },
        _ => return Ok((input.to_path_buf(), None, None)),
    };

    let stage_dir = state.daemon.node().data_dir().join("uploads");
    let pipeline = FfmpegMediaPipeline::default();
    let packaged = pipeline
        .package_vod(input, &stage_dir, &profile)
        .await
        .map_err(|e| format!("GPU/faststart optimization failed: {e}"))?;
    let out = packaged.output_path.clone();
    Ok((
        out.clone(),
        Some(packaged.encoder_used.ffmpeg_name().to_string()),
        Some(out),
    ))
}

pub(crate) async fn api_publish(
    State(state): State<Arc<UiState>>,
    Json(body): Json<PublishBody>,
) -> impl IntoResponse {
    let title = body.title.trim().to_string();
    if title.is_empty() || title.chars().count() > MAX_TITLE_CHARS {
        return (StatusCode::BAD_REQUEST, "title must be 1..200 characters").into_response();
    }
    if body.description_md.len() > MAX_DESC_BYTES {
        return (StatusCode::BAD_REQUEST, "description exceeds 256 KiB limit").into_response();
    }

    let opt_mode_lower = body.optimize_mode.trim().to_ascii_lowercase();
    let media_kind = parse_media_kind(&body.kind);
    let mut clean_tags = sanitize_tags(body.tags);
    let orig_media_path = PathBuf::from(body.file_path.trim());
    let (effective_media_path, encoder_used, opt_temp) =
        match maybe_optimize_media(&state, &orig_media_path, &body.optimize_mode).await {
            Ok(v) => v,
            Err(e) => return (StatusCode::BAD_REQUEST, e).into_response(),
        };

    // If creator requested `multi_rendition` on a public video, generate a best-effort local 720p
    // streaming rendition via FFmpeg BEFORE staging cleanup so viewers get a Quality Switcher!
    let extra_720p_temp = if opt_mode_lower == "multi_rendition"
        && body
            .member_tier_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_none()
        && media_kind == MediaKind::Video
    {
        let stage_dir = state.daemon.node().data_dir().join("uploads");
        let prof_720 = EncodeProfile {
            label: format!("720p-{}", unix_now()),
            max_width: Some(1280),
            max_height: Some(720),
            target_bitrate_bps: 2_500_000,
            stream_copy: false,
        };
        FfmpegMediaPipeline::default()
            .package_vod(&orig_media_path, &stage_dir, &prof_720)
            .await
            .ok()
            .map(|p| p.output_path)
    } else {
        None
    };

    let thumb_buf = body
        .thumbnail_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let vtt_buf = body
        .caption_vtt_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let chapters: Vec<ChapterSegment> = body
        .chapters
        .into_iter()
        .take(50)
        .filter(|c| !c.title.trim().is_empty())
        .map(|c| ChapterSegment {
            start_ms: c.start_ms,
            end_ms: c.end_ms.max(c.start_ms),
            title: c.title.trim().chars().take(80).collect(),
        })
        .collect();

    let member_tier = body
        .member_tier_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    // Compute 16-byte provenance `pHash` AND multi-frame decoded 128-bit visual `dHash`es
    // (`VULN-2`, up to 8 sampled timeline frames) BEFORE importing into `iroh-blobs` or signing
    // `CreationManifest` so refused/spliced files are rejected before touching the vault.
    let computed_phash = DefaultPerceptualHasher
        .compute_phash(&effective_media_path)
        .await
        .ok();
    let mut visual_frame_phashes = if matches!(media_kind, MediaKind::Video | MediaKind::ShortClip) {
        FfmpegMediaPipeline::default()
            .compute_visual_frame_phashes(&effective_media_path, 8, body.duration_ms)
            .await
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    // Enrich provenance with re-encode-resilient 2D luma DCT + audio energy hashes when FFmpeg
    // is available locally (zero C/GPL deps; gracefully skipped for synthetic/non-media inputs).
    if matches!(
        media_kind,
        MediaKind::Video | MediaKind::ShortClip | MediaKind::Audio
    ) {
        let dur_secs = body.duration_ms.unwrap_or(0) as f64 / 1000.0;
        let sample_ts: Vec<f64> = if matches!(media_kind, MediaKind::Audio) {
            Vec::new()
        } else if dur_secs >= 4.0 {
            vec![
                dur_secs * 0.15,
                dur_secs * 0.38,
                dur_secs * 0.62,
                dur_secs * 0.85,
            ]
        } else {
            vec![0.0]
        };
        if let Ok(fp) = FfmpegMediaPipeline::default()
            .compute_decoded_fingerprint(&effective_media_path, &sample_ts)
            .await
        {
            for h in fp.visual_dct_hashes {
                if !visual_frame_phashes.contains(&h) {
                    visual_frame_phashes.push(h);
                }
            }
            if let Some(audio_h) = fp.audio_energy_hash
                && !visual_frame_phashes.contains(&audio_h)
            {
                visual_frame_phashes.push(audio_h);
            }
        }
    }
    let pre_publish_safety = state.daemon.node().load_safety_policy();
    if pre_publish_safety.is_any_phash_refused(computed_phash.as_ref(), &visual_frame_phashes) {
        cleanup_staged_upload(&state, &orig_media_path).await;
        if let Some(ref opt) = opt_temp {
            cleanup_staged_upload(&state, opt).await;
        }
        if let Some(ref extra_720p) = extra_720p_temp {
            cleanup_staged_upload(&state, extra_720p).await;
        }
        if let Some(ref tp) = thumb_buf {
            cleanup_staged_upload(&state, tp).await;
        }
        if let Some(ref vp) = vtt_buf {
            cleanup_staged_upload(&state, vp).await;
        }
        return (
            StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS,
            "publish blocked: media frames match a refused perceptual hash in your local safety policy",
        )
            .into_response();
    }

    // 100% offline pre-publish visual NSFW / bait-and-switch check (`VULN-7`):
    // Never blocks a creator from publishing legal adult content; instead auto-tags unlabeled
    // explicit video uploads with `nsfw` (unless `skip_auto_nsfw_tag` is set) so Safe Mode
    // viewers see an honest blur while direct subscribers remain unaffected.
    let mut visual_nsfw_auto_tagged = false;
    let mut visual_nsfw_confidence_bps: u16 = 0;
    let already_nsfw_tagged = clean_tags
        .iter()
        .any(|t| matches!(t.as_str(), "nsfw" | "adult" | "18+" | "explicit"));
    if matches!(media_kind, MediaKind::Video | MediaKind::ShortClip)
        && !already_nsfw_tagged
        && !body.skip_auto_nsfw_tag
        && let Ok((vrep, _)) = localpeer_ai::scan_media_file_visual_nsfw(
            BlobHash::of_bytes(b"studio-pre-publish"),
            &effective_media_path,
            body.duration_ms,
            8,
        )
        .await
    {
        visual_nsfw_confidence_bps = vrep.max_confidence_bps;
        if vrep.flagged && clean_tags.len() < MAX_TAGS {
            clean_tags.push("nsfw".to_string());
            visual_nsfw_auto_tagged = true;
        }
    }

    let res = if let Some(tier_id) = member_tier {
        state
            .daemon
            .node()
            .publish_member_only_media(
                &effective_media_path,
                thumb_buf.as_deref(),
                vtt_buf.as_deref(),
                title,
                body.description_md,
                parse_media_kind(&body.kind),
                clean_tags,
                body.duration_ms,
                chapters,
                tier_id,
            )
            .await
    } else {
        state
            .daemon
            .node()
            .publish_media_full(
                &effective_media_path,
                thumb_buf.as_deref(),
                vtt_buf.as_deref(),
                title,
                body.description_md,
                parse_media_kind(&body.kind),
                None,
                clean_tags,
                body.duration_ms,
                chapters,
            )
            .await
    };

    let remix_refs: Vec<CreationRef> = body
        .remixed_from
        .into_iter()
        .take(12)
        .filter_map(|r| {
            let ch = ChannelId::from_hex(r.creator.trim()).ok()?;
            let slug = r.slug.trim().to_string();
            if slug.is_empty() {
                return None;
            }
            let ref_blob = BlobHash::of_bytes(format!("{}/{slug}", ch.to_hex()).as_bytes());
            Some(CreationRef {
                creator: ch,
                slug,
                blob: ref_blob,
            })
        })
        .collect();

    let transcript_for_search = if let Some(ref vp) = vtt_buf {
        tokio::fs::read_to_string(vp)
            .await
            .ok()
            .map(|raw| extract_plain_transcript(&raw))
            .filter(|t| !t.trim().is_empty())
    } else {
        None
    };

    cleanup_staged_upload(&state, &orig_media_path).await;
    if let Some(ref opt) = opt_temp {
        cleanup_staged_upload(&state, opt).await;
    }
    if let Some(ref tp) = thumb_buf {
        cleanup_staged_upload(&state, tp).await;
    }
    if let Some(ref vp) = vtt_buf {
        cleanup_staged_upload(&state, vp).await;
    }

    match res {
        Ok(mut env) => {
            if (computed_phash.is_some() || !visual_frame_phashes.is_empty())
                && let Ok(updated) = state
                    .daemon
                    .node()
                    .set_creation_visual_phashes(
                        &env.payload.slug,
                        computed_phash,
                        visual_frame_phashes,
                    )
                    .await
            {
                env = updated;
            }
            if !remix_refs.is_empty()
                && let Ok(updated) = state
                    .daemon
                    .node()
                    .set_creation_provenance_and_remixes(
                        &env.payload.slug,
                        None,
                        remix_refs,
                    )
                    .await
            {
                env = updated;
            }
            if let Some(ref extra_720p) = extra_720p_temp {
                if let Ok(updated) = state
                    .daemon
                    .node()
                    .add_creation_rendition(
                        &env.payload.slug,
                        "720p".to_string(),
                        extra_720p,
                        Some(1280),
                        Some(720),
                    )
                    .await
                {
                    env = updated;
                }
                cleanup_staged_upload(&state, extra_720p).await;
            }
            if let Some(yt_id) = body
                .youtube_mirror_video_id
                .as_deref()
                .and_then(normalize_youtube_video_id)
                && let Ok(updated) = state
                    .daemon
                    .node()
                    .set_creation_youtube_mirror_id(&env.payload.slug, Some(yt_id))
                    .await
            {
                env = updated;
            }
            let _ = state
                .search
                .index_creation(env.author, &env.payload, transcript_for_search.as_deref())
                .await;

            // Optional 24/7 creator-owned R2 / S3 / Blossom auto-mirror hook (`Phase C`).
            // Best-effort: local P2P publish ALWAYS succeeds even if the external bucket is offline.
            let mirror_cfg =
                localpeerd::mirror_sync::load_mirror_upload_config(state.daemon.node().data_dir());
            let (mirror_uploaded, mirror_error) =
                if mirror_cfg.enabled && env.payload.member_tier_key_id.is_none() {
                    match localpeerd::mirror_sync::mirror_creation_blobs(
                        state.daemon.node(),
                        &mirror_cfg,
                        &env.payload,
                    )
                    .await
                    {
                        Ok(rep) => {
                            let err_msg = if rep.errors.is_empty() {
                                None
                            } else {
                                Some(rep.errors.join("; "))
                            };
                            (rep.uploaded, err_msg)
                        }
                        Err(e) => (0, Some(e.to_string())),
                    }
                } else {
                    (0, None)
                };

            // Optional 1-click auto-announce hook to creator's configured Mastodon/Fediverse
            // instance (`W3-P1-4`). Best-effort and strictly skipped for members-only uploads.
            let social_cfg = load_social_announce_config(state.daemon.node().data_dir());
            let first_blob_hex = env
                .payload
                .renditions
                .first()
                .map(|r| r.blob.to_hex())
                .unwrap_or_default();
            let (announced_url, announce_error) = if social_cfg.auto_announce_on_publish
                && env.payload.member_tier_key_id.is_none()
                && social_cfg.validate_mastodon().is_ok()
            {
                let watch_url = if !social_cfg.public_base_url.trim().is_empty() {
                    format!(
                        "{}/watch/{}",
                        social_cfg.public_base_url.trim().trim_end_matches('/'),
                        env.payload.slug
                    )
                } else {
                    format!(
                        "https://ricafort.github.io/LocalPeer/#watch/{}/{}",
                        env.author.to_hex(),
                        first_blob_hex
                    )
                };
                let text = localpeer_bridge::build_announcement_text(
                    &env.payload.title,
                    &watch_url,
                    &env.payload.tags,
                );
                match localpeer_bridge::MastodonAnnouncer::new()
                    .post_status(&social_cfg, &text)
                    .await
                {
                    Ok(rec) => (rec.status_url.or(Some(rec.status_id)), None),
                    Err(e) => (None, Some(e.to_string())),
                }
            } else {
                (None, None)
            };

            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "slug": env.payload.slug,
                    "blob": first_blob_hex,
                    "rendition_count": env.payload.renditions.len(),
                    "has_thumbnail": env.payload.thumbnail_blob.is_some(),
                    "encoder_used": encoder_used,
                    "youtube_mirror_video_id": env.payload.youtube_mirror_video_id,
                    "mirror_uploaded": mirror_uploaded,
                    "mirror_error": mirror_error,
                    "announced_url": announced_url,
                    "announce_error": announce_error,
                    "visual_nsfw_auto_tagged": visual_nsfw_auto_tagged,
                    "visual_nsfw_confidence_bps": visual_nsfw_confidence_bps,
                })),
            )
                .into_response()
        }
        Err(e) => {
            if let Some(ref extra_720p) = extra_720p_temp {
                cleanup_staged_upload(&state, extra_720p).await;
            }
            (StatusCode::BAD_REQUEST, e.to_string()).into_response()
        }
    }
}

pub(crate) async fn batch_publish_media_files(
    state: &UiState,
    files: Vec<PathBuf>,
    tags: Vec<String>,
    optimize_mode: &str,
) -> (usize, usize) {
    let pipeline = FfmpegMediaPipeline::default();
    let thumb_dir = state.daemon.node().data_dir().join("uploads");
    let mut published = 0usize;
    let mut failed = 0usize;

    for file in files.into_iter().take(100) {
        let Some(kind) = is_supported_batch_media(&file) else {
            continue;
        };
        let title = clean_title_from_path(&file);
        let (media_path, _, opt_temp) = match maybe_optimize_media(state, &file, optimize_mode).await {
            Ok(v) => v,
            Err(_) => (file.clone(), None, None),
        };

        // Best-effort auto-thumbnail extraction via local FFmpeg for video files.
        let thumb_temp = if kind == MediaKind::Video {
            let t_dest = thumb_dir.join(format!("batch-thumb-{}-{published}.jpg", unix_now()));
            pipeline.extract_thumbnail(&media_path, &t_dest).await.ok()
        } else {
            None
        };

        let res = state
            .daemon
            .node()
            .publish_media_full(
                &media_path,
                thumb_temp.as_deref(),
                None,
                title,
                "Imported via LocalPeer Channel Insurance Batch Importer.".to_string(),
                kind,
                None,
                tags.clone(),
                None,
                vec![],
            )
            .await;

        if let Some(ref opt) = opt_temp {
            cleanup_staged_upload(state, opt).await;
        }
        if let Some(ref tp) = thumb_temp {
            cleanup_staged_upload(state, tp).await;
        }

        match res {
            Ok(env) => {
                let _ = state
                    .search
                    .index_creation(env.author, &env.payload, None)
                    .await;
                published += 1;
            }
            Err(_) => failed += 1,
        }
    }
    (published, failed)
}

#[derive(Deserialize)]
pub(crate) struct TakeoutZipBody {
    pub(crate) zip_path: String,
    #[serde(default)]
    pub(crate) tags: Vec<String>,
    #[serde(default)]
    pub(crate) optimize_mode: String,
}

/// 100% offline Google Takeout `.zip` archive batch importer (videos + playlists + subscriptions).
pub(crate) async fn api_import_takeout_zip(
    State(state): State<Arc<UiState>>,
    Json(body): Json<TakeoutZipBody>,
) -> impl IntoResponse {
    let zip_path = PathBuf::from(body.zip_path.trim());
    if !zip_path.exists() {
        return (StatusCode::BAD_REQUEST, "Takeout .zip file not found").into_response();
    }
    let stage = state
        .daemon
        .node()
        .data_dir()
        .join("uploads")
        .join(format!("takeout-{}", unix_now()));

    let report = match ZipTakeoutImporter::new()
        .import_takeout_zip(&zip_path, &stage)
        .await
    {
        Ok(r) => r,
        Err(e) => {
            cleanup_staged_upload(&state, &zip_path).await;
            return (StatusCode::BAD_REQUEST, e.to_string()).into_response();
        }
    };

    // Import extracted `subscriptions.csv` if present.
    let subs_csv = stage.join("subscriptions").join("subscriptions.csv");
    if let Ok(csv_bytes) = tokio::fs::read(&subs_csv).await
        && let Ok(parsed) = UniversalSubscriptionImporter::new().import_subscriptions(&csv_bytes)
    {
        let snapshot = {
            let mut guard = state.imported_subs.write().await;
            for item in parsed {
                if !guard
                    .iter()
                    .any(|e| e.external_channel_id == item.external_channel_id)
                {
                    guard.push(item);
                }
            }
            guard.clone()
        };
        let _ = save_imported_subscriptions(state.daemon.node().data_dir(), &snapshot);
    }

    let mut video_files = Vec::new();
    if let Ok(mut rd) = tokio::fs::read_dir(stage.join("videos")).await {
        while let Ok(Some(entry)) = rd.next_entry().await {
            let p = entry.path();
            if p.is_file() {
                video_files.push(p);
            }
        }
    }

    let clean_tags = sanitize_tags(body.tags);
    let (videos_published, failed) =
        batch_publish_media_files(&state, video_files, clean_tags, &body.optimize_mode).await;

    let _ = tokio::fs::remove_dir_all(&stage).await;
    cleanup_staged_upload(&state, &zip_path).await;

    (
        StatusCode::OK,
        Json(serde_json::json!({
            "videos_published": videos_published,
            "playlists_imported": report.playlists_imported,
            "subscriptions_imported": report.subscriptions_imported,
            "failed": failed,
        })),
    )
        .into_response()
}

#[derive(Deserialize)]
pub(crate) struct ImportFolderBody {
    pub(crate) folder_path: String,
    #[serde(default)]
    pub(crate) tags: Vec<String>,
    #[serde(default)]
    pub(crate) optimize_mode: String,
}

/// 1-click batch importer scanning a creator's local master video folder into their P2P vault.
pub(crate) async fn api_import_folder(
    State(state): State<Arc<UiState>>,
    Json(body): Json<ImportFolderBody>,
) -> impl IntoResponse {
    let dir = PathBuf::from(body.folder_path.trim());
    if !dir.is_dir() {
        return (StatusCode::BAD_REQUEST, "folder path does not exist or is not a directory")
            .into_response();
    }

    let mut media_files = Vec::new();
    if let Ok(mut rd) = tokio::fs::read_dir(&dir).await {
        while let Ok(Some(entry)) = rd.next_entry().await {
            let p = entry.path();
            if p.is_file() && is_supported_batch_media(&p).is_some() {
                media_files.push(p);
            }
        }
    }
    media_files.sort();
    let total_found = media_files.len();
    let clean_tags = sanitize_tags(body.tags);
    let (videos_published, failed) =
        batch_publish_media_files(&state, media_files, clean_tags, &body.optimize_mode).await;

    (
        StatusCode::OK,
        Json(serde_json::json!({
            "total_found": total_found,
            "videos_published": videos_published,
            "failed": failed,
        })),
    )
        .into_response()
}

/// Exports the channel's checksummed `LP1-...` recovery key (POST-only + CSRF-protected).
pub(crate) async fn api_recovery_export(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    Json(serde_json::json!({
        "channel_id": state.daemon.node().channel_id().to_hex(),
        "recovery_key": state.daemon.node().export_recovery_key(),
    }))
}

#[derive(Deserialize)]
pub(crate) struct RecoveryRestoreBody {
    /// Accepts either a checksummed `LP1-...` recovery key OR a 12+ word recovery passphrase.
    pub(crate) recovery_input: String,
}

/// Restores a channel identity into `<data_dir>/identity.key` (backing up any existing key first).
pub(crate) async fn api_recovery_restore(
    State(state): State<Arc<UiState>>,
    Json(body): Json<RecoveryRestoreBody>,
) -> impl IntoResponse {
    let trimmed = body.recovery_input.trim();
    let restored = if trimmed.to_ascii_uppercase().starts_with("LP1") {
        decode_recovery_key(trimmed)
    } else {
        derive_identity_from_passphrase(trimmed)
    };

    let identity = match restored {
        Ok(id) => id,
        Err(e) => return (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    };

    let data_dir = state.daemon.node().data_dir();
    let key_path = data_dir.join("identity.key");
    if key_path.exists() {
        let backup_path = data_dir.join(format!("identity.key.bak.{}", unix_now()));
        let old_bytes = match tokio::fs::read(&key_path).await {
            Ok(b) => b,
            Err(e) => {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("failed to read existing key for backup: {e}"),
                )
                    .into_response();
            }
        };
        if let Err(e) = localpeer_node::atomic_write_file(&backup_path, &old_bytes, true) {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("failed to back up existing key: {e}"),
            )
                .into_response();
        }
    }

    let mut seed = identity.to_seed_bytes();
    let write_res = localpeer_node::atomic_write_file(&key_path, &seed, true);
    seed.fill(0);
    if let Err(e) = write_res {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("failed to write restored key: {e}"),
        )
            .into_response();
    }

    // Clear any stale OS-keyring marker so the newly restored `identity.key` takes effect on restart.
    let marker_path = data_dir.join(localpeerd::keyring_store::KEYRING_MARKER_FILE);
    if marker_path.exists() {
        let _ = std::fs::remove_file(&marker_path);
    }

    (
        StatusCode::OK,
        Json(serde_json::json!({
            "restored_channel_id": identity.channel_id().to_hex(),
            "message": "Channel identity restored! Restart LocalPeer to activate your restored channel.",
        })),
    )
        .into_response()
}

#[derive(Deserialize)]
pub(crate) struct UpdateCreationBody {
    pub(crate) slug: String,
    pub(crate) title: String,
    #[serde(default)]
    pub(crate) description_md: String,
    #[serde(default)]
    pub(crate) tags: Vec<String>,
    #[serde(default)]
    pub(crate) thumbnail_path: Option<String>,
    #[serde(default)]
    pub(crate) youtube_mirror_video_id: Option<String>,
}

pub(crate) async fn api_update_creation(
    State(state): State<Arc<UiState>>,
    Json(body): Json<UpdateCreationBody>,
) -> impl IntoResponse {
    let title = body.title.trim().to_string();
    if title.is_empty() || title.chars().count() > MAX_TITLE_CHARS {
        return (StatusCode::BAD_REQUEST, "title must be 1..200 characters").into_response();
    }
    if body.description_md.len() > MAX_DESC_BYTES {
        return (StatusCode::BAD_REQUEST, "description exceeds 256 KiB limit").into_response();
    }
    let clean_tags = sanitize_tags(body.tags);
    let thumb_buf = body
        .thumbnail_path
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);

    let res = state
        .daemon
        .node()
        .update_creation_metadata(
            body.slug.trim(),
            title,
            body.description_md,
            clean_tags,
            thumb_buf.as_deref(),
        )
        .await;

    if let Some(ref tp) = thumb_buf {
        cleanup_staged_upload(&state, tp).await;
    }

    match res {
        Ok(mut env) => {
            if let Some(raw_yt) = body.youtube_mirror_video_id.as_deref() {
                let normalized = normalize_youtube_video_id(raw_yt);
                if let Ok(updated) = state
                    .daemon
                    .node()
                    .set_creation_youtube_mirror_id(&env.payload.slug, normalized)
                    .await
                {
                    env = updated;
                }
            }
            let _ = state
                .search
                .index_creation(env.author, &env.payload, None)
                .await;
            (StatusCode::OK, Json(serde_json::json!({ "slug": env.payload.slug }))).into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct DeleteCreationBody {
    pub(crate) slug: String,
}

pub(crate) async fn api_delete_creation(
    State(state): State<Arc<UiState>>,
    Json(body): Json<DeleteCreationBody>,
) -> impl IntoResponse {
    match state.daemon.node().delete_creation(body.slug.trim()) {
        Ok(deleted) => (StatusCode::OK, Json(serde_json::json!({ "deleted": deleted }))).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct SubscribeBody {
    pub(crate) peer_ticket: String,
    #[serde(default = "default_true")]
    pub(crate) auto_pin: bool,
    /// When `true`, subscribes locally only without emitting a public `SubscribeEntry` receipt.
    #[serde(default)]
    pub(crate) private_only: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_dto(creator: &str, slug: &str, wot_score: i64) -> CreationDto {
        CreationDto {
            creator: creator.to_string(),
            creator_handle: format!("@{creator}#aaaa"),
            creator_avatar_url: None,
            origin: "network".to_string(),
            kind: "video".to_string(),
            slug: slug.to_string(),
            title: slug.to_string(),
            description_md: String::new(),
            tags: vec![],
            blob: "00".repeat(32),
            byte_len: 1024,
            duration_ms: Some(1_000),
            thumbnail_url: None,
            caption_url: None,
            chapters: vec![],
            stream_url: String::new(),
            renditions: vec![],
            share_url: String::new(),
            published_at: 1_000,
            in_watch_later: false,
            youtube_mirror_video_id: None,
            member_tier_key_id: None,
            has_member_access: true,
            provenance_phash: None,
            frame_phashes: vec![],
            provenance_status: "original".to_string(),
            provenance_original_creator: None,
            provenance_original_slug: None,
            remixed_from: vec![],
            safety_blurred: false,
            safety_labels: vec![],
            safety_reasons: vec![],
            is_trusted_channel: true,
            wot_score,
        }
    }

    #[test]
    fn diversify_home_feed_interleaves_bulk_uploader_without_dropping_any_video() {
        let mut sorted = Vec::new();
        // Creator A bulk-imports 20 videos with high scores; Creators B and C have 3 videos each.
        for i in 0..20 {
            sorted.push(sample_dto("creator_a", &format!("a-{i}"), 1_000 - i));
        }
        for i in 0..3 {
            sorted.push(sample_dto("creator_b", &format!("b-{i}"), 800 - i));
        }
        for i in 0..3 {
            sorted.push(sample_dto("creator_c", &format!("c-{i}"), 700 - i));
        }

        let diversified = diversify_home_feed(sorted, 2);
        assert_eq!(diversified.len(), 26, "must preserve 100% of items");

        // First 6 slots on Page 1 must give 2 slots each to creator_a, creator_b, and creator_c!
        let first_six_creators: Vec<&str> = diversified
            .iter()
            .take(6)
            .map(|d| d.creator.as_str())
            .collect();
        assert_eq!(
            first_six_creators,
            vec![
                "creator_a",
                "creator_a",
                "creator_b",
                "creator_b",
                "creator_c",
                "creator_c"
            ]
        );
    }
}
