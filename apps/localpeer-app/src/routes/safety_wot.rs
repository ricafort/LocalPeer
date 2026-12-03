//! Safety policy, Family Mode PIN, labelers, multi-device sync/pairing, WoT search packs & view receipts.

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
use crate::routes::social_live::*;
use crate::routes::studio_core::*;

pub(crate) async fn api_get_safety_policy(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let policy = state.daemon.node().load_safety_policy();
    Json(safety_policy_redacted_json(&policy))
}

#[derive(Deserialize)]
pub(crate) struct SaveSafetyPolicyReq {
    pub(crate) safe_mode_default: Option<bool>,
    pub(crate) wot_ranking_enabled: Option<bool>,
    pub(crate) watch_privately: Option<bool>,
    pub(crate) muted_channels: Option<Vec<String>>,
    pub(crate) refused_blobs: Option<Vec<String>>,
    pub(crate) refused_phashes: Option<Vec<String>>,
}

pub(crate) async fn api_save_safety_policy(
    State(state): State<Arc<UiState>>,
    Json(req): Json<SaveSafetyPolicyReq>,
) -> impl IntoResponse {
    let mut policy = state.daemon.node().load_safety_policy();
    if policy.family_mode_enabled {
        return (
            StatusCode::FORBIDDEN,
            "Unlock Family Mode with your PIN before modifying global safety settings",
        )
            .into_response();
    }
    if let Some(v) = req.safe_mode_default {
        policy.safe_mode_default = v;
    }
    if let Some(v) = req.wot_ranking_enabled {
        policy.wot_ranking_enabled = v;
    }
    if let Some(v) = req.watch_privately {
        policy.watch_privately = v;
    }
    if let Some(list) = req.muted_channels {
        policy.muted_channels = localpeer_node::normalize_hex_list(list);
    }
    if let Some(list) = req.refused_blobs {
        policy.refused_blobs = localpeer_node::normalize_hex_list(list);
    }
    if let Some(list) = req.refused_phashes {
        policy.refused_phashes = localpeer_node::normalize_hex_list(list);
    }
    if let Err(e) = state.daemon.node().save_safety_policy(&policy) {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    Json(safety_policy_redacted_json(&policy)).into_response()
}

#[derive(Deserialize)]
pub(crate) struct FamilyModeReq {
    pub(crate) enable: bool,
    pub(crate) pin: String,
    #[serde(default)]
    pub(crate) allowlist: Vec<String>,
    #[serde(default = "default_true")]
    pub(crate) hide_comments: bool,
    #[serde(default = "default_true")]
    pub(crate) disable_global_search: bool,
}

pub(crate) async fn api_set_family_mode(
    State(state): State<Arc<UiState>>,
    Json(req): Json<FamilyModeReq>,
) -> impl IntoResponse {
    let mut policy = state.daemon.node().load_safety_policy();
    if req.enable {
        // Security boundary (`W3-P0-3`): NEVER allow overwriting a locked Family Mode PIN or
        // allowlist without unlocking with the existing PIN first!
        if policy.family_mode_enabled {
            return (
                StatusCode::FORBIDDEN,
                "Family Mode is already locked. Unlock it with your current PIN before modifying the PIN or allowlist.",
            )
                .into_response();
        }
        if let Err(e) = policy.enable_family_mode(
            &req.pin,
            req.allowlist,
            req.hide_comments,
            req.disable_global_search,
        ) {
            return (StatusCode::BAD_REQUEST, e.to_string()).into_response();
        }
    } else if let Err(e) = policy.disable_family_mode(&req.pin) {
        return (StatusCode::FORBIDDEN, e.to_string()).into_response();
    }
    if let Err(e) = state.daemon.node().save_safety_policy(&policy) {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    Json(safety_policy_redacted_json(&policy)).into_response()
}

#[derive(Deserialize)]
pub(crate) struct MuteChannelReq {
    pub(crate) channel_id: String,
    #[serde(default = "default_true")]
    pub(crate) muted: bool,
}

pub(crate) async fn api_mute_channel(
    State(state): State<Arc<UiState>>,
    Json(req): Json<MuteChannelReq>,
) -> impl IntoResponse {
    let Ok(ch) = ChannelId::from_hex(req.channel_id.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid 64-hex channel_id").into_response();
    };
    let hex = ch.to_hex();
    let mut policy = state.daemon.node().load_safety_policy();
    if policy.family_mode_enabled {
        return (
            StatusCode::FORBIDDEN,
            "Unlock Family Mode with your PIN before modifying muted channels",
        )
            .into_response();
    }
    if req.muted {
        if !policy.muted_channels.contains(&hex) {
            policy.muted_channels.push(hex);
        }
    } else {
        policy.muted_channels.retain(|c| c != &hex);
    }
    if let Err(e) = state.daemon.node().save_safety_policy(&policy) {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    Json(safety_policy_redacted_json(&policy)).into_response()
}

#[derive(Deserialize)]
pub(crate) struct RefuseBlobReq {
    pub(crate) blob_hash: String,
    #[serde(default = "default_true")]
    pub(crate) refused: bool,
}

pub(crate) async fn api_refuse_blob(
    State(state): State<Arc<UiState>>,
    Json(req): Json<RefuseBlobReq>,
) -> impl IntoResponse {
    let Ok(bh) = BlobHash::from_hex(req.blob_hash.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid 64-hex blob_hash").into_response();
    };
    let hex = bh.to_hex();
    let mut policy = state.daemon.node().load_safety_policy();
    if policy.family_mode_enabled {
        return (
            StatusCode::FORBIDDEN,
            "Unlock Family Mode with your PIN before modifying refused blobs",
        )
            .into_response();
    }
    if req.refused {
        if !policy.refused_blobs.contains(&hex) {
            policy.refused_blobs.push(hex);
        }
    } else {
        policy.refused_blobs.retain(|b| b != &hex);
    }
    if let Err(e) = state.daemon.node().save_safety_policy(&policy) {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    Json(safety_policy_redacted_json(&policy)).into_response()
}

#[derive(Deserialize)]
pub(crate) struct ImportLabelerReq {
    pub(crate) envelope_json: String,
}

pub(crate) async fn api_import_safety_labeler(
    State(state): State<Arc<UiState>>,
    Json(req): Json<ImportLabelerReq>,
) -> impl IntoResponse {
    let env: SignedEnvelope<localpeer_proto::SafetyLabelList> =
        match serde_json::from_str(req.envelope_json.trim()) {
            Ok(e) => e,
            Err(e) => {
                return (
                    StatusCode::BAD_REQUEST,
                    format!("invalid SafetyLabelList JSON: {e}"),
                )
                    .into_response();
            }
        };
    let mut policy = state.daemon.node().load_safety_policy();
    if policy.family_mode_enabled {
        return (
            StatusCode::FORBIDDEN,
            "Unlock Family Mode with your PIN before modifying Safety Labelers",
        )
            .into_response();
    }
    if let Err(e) = policy.import_signed_labeler(env) {
        return (
            StatusCode::BAD_REQUEST,
            format!("SafetyLabelList signature verification failed: {e}"),
        )
            .into_response();
    }
    if let Err(e) = state.daemon.node().save_safety_policy(&policy) {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    Json(safety_policy_redacted_json(&policy)).into_response()
}

#[derive(Deserialize)]
pub(crate) struct RemoveLabelerReq {
    pub(crate) author: String,
}

pub(crate) async fn api_remove_safety_labeler(
    State(state): State<Arc<UiState>>,
    Json(req): Json<RemoveLabelerReq>,
) -> impl IntoResponse {
    let mut policy = state.daemon.node().load_safety_policy();
    if policy.family_mode_enabled {
        return (
            StatusCode::FORBIDDEN,
            "Unlock Family Mode with your PIN before modifying Safety Labelers",
        )
            .into_response();
    }
    policy.remove_labeler_by_author(&req.author);
    if let Err(e) = state.daemon.node().save_safety_policy(&policy) {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    Json(safety_policy_redacted_json(&policy)).into_response()
}

#[derive(Deserialize)]
pub(crate) struct SignLabelerReq {
    pub(crate) list_name: String,
    #[serde(default)]
    pub(crate) description: String,
    pub(crate) target_channel: Option<String>,
    pub(crate) target_blob: Option<String>,
    pub(crate) kind: String,
    #[serde(default)]
    pub(crate) reason: String,
}

pub(crate) async fn api_sign_safety_labeler(
    State(state): State<Arc<UiState>>,
    Json(req): Json<SignLabelerReq>,
) -> impl IntoResponse {
    let Some(label_kind) = localpeer_proto::SafetyLabelKind::parse_loose(&req.kind) else {
        return (StatusCode::BAD_REQUEST, "invalid safety label kind").into_response();
    };
    let mut entries = Vec::new();
    if let Some(ch_raw) = req.target_channel.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let Ok(ch) = ChannelId::from_hex(ch_raw) else {
            return (StatusCode::BAD_REQUEST, "invalid target_channel hex").into_response();
        };
        entries.push(localpeer_proto::SafetyLabelEntry {
            target: localpeer_proto::SafetyLabelTarget::Channel(ch),
            kind: label_kind,
            reason: req.reason.trim().to_string(),
        });
    }
    if let Some(b_raw) = req.target_blob.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let Ok(bh) = BlobHash::from_hex(b_raw) else {
            return (StatusCode::BAD_REQUEST, "invalid target_blob hex").into_response();
        };
        entries.push(localpeer_proto::SafetyLabelEntry {
            target: localpeer_proto::SafetyLabelTarget::Blob(bh),
            kind: label_kind,
            reason: req.reason.trim().to_string(),
        });
    }
    if entries.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            "provide target_channel and/or target_blob",
        )
            .into_response();
    }
    let list = localpeer_proto::SafetyLabelList {
        list_name: if req.list_name.trim().is_empty() {
            "Community Safety Pack".to_string()
        } else {
            req.list_name.trim().to_string()
        },
        description: req.description.trim().to_string(),
        entries,
        seq: unix_now(),
    };
    match state.daemon.node().sign_safety_label_list(list) {
        Ok(env) => Json(env).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

// === v0.5.2 Zero-Server Encrypted Multi-Device Sync HTTP APIs ===

#[derive(Deserialize)]
pub(crate) struct DeviceSyncExportReq {
    pub(crate) passphrase: String,
}

pub(crate) async fn api_device_sync_export(
    State(state): State<Arc<UiState>>,
    Json(req): Json<DeviceSyncExportReq>,
) -> impl IntoResponse {
    match state
        .daemon
        .node()
        .export_encrypted_sync_bundle(&req.passphrase)
        .await
    {
        Ok(bundle) => Json(bundle).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct DeviceSyncImportReq {
    pub(crate) passphrase: String,
    pub(crate) bundle_json: String,
}

pub(crate) async fn api_device_sync_import(
    State(state): State<Arc<UiState>>,
    Json(req): Json<DeviceSyncImportReq>,
) -> impl IntoResponse {
    let bundle: localpeer_node::EncryptedSyncBundle =
        match serde_json::from_str(req.bundle_json.trim()) {
            Ok(b) => b,
            Err(e) => {
                return (
                    StatusCode::BAD_REQUEST,
                    format!("invalid .lpsync bundle JSON: {e}"),
                )
                    .into_response();
            }
        };
    match state
        .daemon
        .node()
        .import_encrypted_sync_bundle(&bundle, &req.passphrase)
        .await
    {
        Ok(rep) => Json(rep).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct PairCreateReq {
    #[serde(default)]
    pub(crate) device_name: String,
    #[serde(default)]
    pub(crate) role: String,
}

pub(crate) async fn api_device_sync_pair_create(
    State(state): State<Arc<UiState>>,
    Json(req): Json<PairCreateReq>,
) -> impl IntoResponse {
    let role = localpeer_proto::DeviceSubKeyRole::parse_loose(&req.role)
        .unwrap_or(localpeer_proto::DeviceSubKeyRole::ViewerSync);
    match state
        .daemon
        .node()
        .create_ephemeral_pairing_offer(req.device_name, role)
        .await
    {
        Ok(offer) => Json(offer).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct PairRedeemReq {
    pub(crate) pairing_code: String,
    #[serde(default)]
    pub(crate) expected_sas: Option<String>,
}

pub(crate) async fn api_device_sync_pair_redeem(
    State(state): State<Arc<UiState>>,
    Json(req): Json<PairRedeemReq>,
) -> impl IntoResponse {
    match state
        .daemon
        .node()
        .redeem_ephemeral_pairing_code(&req.pairing_code, req.expected_sas.as_deref())
        .await
    {
        Ok(rep) => Json(rep).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

pub(crate) async fn api_device_sync_list_devices(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let now = unix_now();
    let devices: Vec<serde_json::Value> = state
        .daemon
        .node()
        .list_device_subkeys()
        .into_iter()
        .map(|g| {
            let active = localpeer_proto::is_device_grant_active(&g, now);
            serde_json::json!({
                "root_channel": g.payload.root_channel.to_hex(),
                "device_key": g.payload.device_key.to_hex(),
                "device_name": g.payload.device_name,
                "role": g.payload.role.as_str(),
                "issued_at": g.payload.issued_at,
                "expires_at": g.payload.expires_at,
                "revoked": g.payload.revoked,
                "active": active,
                "seq": g.payload.seq,
            })
        })
        .collect();
    Json(serde_json::json!({ "devices": devices }))
}

#[derive(Deserialize)]
pub(crate) struct AuthorizeDeviceReq {
    pub(crate) device_key: String,
    #[serde(default)]
    pub(crate) device_name: String,
    #[serde(default)]
    pub(crate) role: String,
    #[serde(default = "default_365")]
    pub(crate) valid_days: u64,
}

pub(crate) async fn api_device_sync_authorize_device(
    State(state): State<Arc<UiState>>,
    Json(req): Json<AuthorizeDeviceReq>,
) -> impl IntoResponse {
    let Ok(key) = ChannelId::from_hex(req.device_key.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid 64-hex device_key").into_response();
    };
    let role = localpeer_proto::DeviceSubKeyRole::parse_loose(&req.role)
        .unwrap_or(localpeer_proto::DeviceSubKeyRole::ViewerSync);
    match state
        .daemon
        .node()
        .authorize_device_subkey(key, req.device_name, role, req.valid_days)
    {
        Ok(env) => Json(serde_json::json!({
            "authorized": true,
            "device_key": env.payload.device_key.to_hex(),
            "device_name": env.payload.device_name,
            "seq": env.payload.seq,
        }))
        .into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct RevokeDeviceReq {
    pub(crate) device_key: String,
}

pub(crate) async fn api_device_sync_revoke_device(
    State(state): State<Arc<UiState>>,
    Json(req): Json<RevokeDeviceReq>,
) -> impl IntoResponse {
    let Ok(key) = ChannelId::from_hex(req.device_key.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid 64-hex device_key").into_response();
    };
    match state.daemon.node().revoke_device_subkey(key) {
        Ok(env) => Json(serde_json::json!({
            "revoked": true,
            "device_key": env.payload.device_key.to_hex(),
            "seq": env.payload.seq,
        }))
        .into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

// === v0.6.0 Web-of-Trust Curated Links & Swarm-Seeded Offline Knowledge Packs APIs ===

#[derive(Deserialize)]
pub(crate) struct WotSearchQuery {
    #[serde(default)]
    pub(crate) q: String,
    #[serde(default)]
    pub(crate) include_unverified: bool,
    #[serde(default = "default_wot_limit")]
    pub(crate) limit: usize,
}

pub(crate) async fn api_wot_search(
    State(state): State<Arc<UiState>>,
    Query(query): Query<WotSearchQuery>,
) -> impl IntoResponse {
    let safety = state.daemon.node().load_safety_policy();
    if safety.family_mode_enabled && safety.family_disable_global_search {
        return Json(serde_json::json!({
            "links": [],
            "knowledge_hits": [],
            "query_ms": 0.0,
            "pack_count": 0,
            "link_count": 0,
            "family_mode_blocked": true,
        }))
        .into_response();
    }

    let t0 = std::time::Instant::now();
    let node = state.daemon.node();
    let self_ch = node.channel_id();
    let links = node.list_curated_links();
    let packs = node.list_search_packs();
    let limit = query.limit.clamp(1, 50);

    let (direct_subs, two_hop) = node.wot_follow_graph().await;
    let curated_hits = localpeer_ai::search_curated_links_wot(
        &links,
        &query.q,
        limit,
        query.include_unverified,
        |author| localpeer_node::resolve_wot_tier(&self_ch, &direct_subs, &two_hop, author),
    )
    .unwrap_or_default();

    let mut knowledge_hits = Vec::new();
    let q_trimmed = query.q.trim();
    if !q_trimmed.is_empty() {
        let data_dir = node.data_dir();
        for env in &packs {
            let zip_path = localpeer_node::search_pack_zip_path(data_dir, &env.payload);
            if !zip_path.exists() {
                continue;
            }
            let mount_dir = localpeer_node::search_pack_mount_dir(data_dir, &env.payload);
            // Reuse cached `Arc<MountedKnowledgePack>` instead of re-opening Tantivy on every
            // search query (`W3-P1-4`).
            let cached_pack = { state.mounted_packs.read().await.get(&mount_dir).cloned() };
            let pack = match cached_pack {
                Some(p) => Some(p),
                None => {
                    let z = zip_path.clone();
                    let m = mount_dir.clone();
                    let pslug = env.payload.pack_slug.clone();
                    let ptitle = env.payload.title.clone();
                    match tokio::task::spawn_blocking(move || {
                        localpeer_ai::MountedKnowledgePack::extract_and_mount(
                            &z, &m, &pslug, &ptitle,
                        )
                    })
                    .await
                    .ok()
                    .and_then(|r| r.ok())
                    {
                        Some(mounted) => {
                            let arc = Arc::new(mounted);
                            let mut map = state.mounted_packs.write().await;
                            if map.len() >= 32 {
                                map.clear();
                            }
                            map.insert(mount_dir, arc.clone());
                            Some(arc)
                        }
                        None => None,
                    }
                }
            };
            if let Some(pack) = pack
                && let Ok(mut hits) = pack.search(q_trimmed, limit)
            {
                knowledge_hits.append(&mut hits);
            }
        }
        knowledge_hits.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        knowledge_hits.truncate(limit);
    }

    let query_ms = t0.elapsed().as_secs_f64() * 1000.0;
    Json(serde_json::json!({
        "links": curated_hits,
        "knowledge_hits": knowledge_hits,
        "query_ms": (query_ms * 100.0).round() / 100.0,
        "pack_count": packs.len(),
        "link_count": links.iter().filter(|l| l.payload.endorsed).count(),
    }))
    .into_response()
}

pub(crate) async fn api_wot_list_links(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let links = state.daemon.node().list_curated_links();
    Json(serde_json::json!({ "links": links }))
}

#[derive(Deserialize)]
pub(crate) struct EndorseLinkReq {
    pub(crate) url: String,
    pub(crate) title: String,
    #[serde(default)]
    pub(crate) snippet: String,
    #[serde(default)]
    pub(crate) tags: Vec<String>,
}

pub(crate) async fn api_wot_endorse_link(
    State(state): State<Arc<UiState>>,
    Json(req): Json<EndorseLinkReq>,
) -> impl IntoResponse {
    match state
        .daemon
        .node()
        .endorse_curated_link(&req.url, req.title, req.snippet, req.tags)
    {
        Ok(env) => Json(env).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct RetractLinkReq {
    pub(crate) link_id: String,
}

pub(crate) async fn api_wot_retract_link(
    State(state): State<Arc<UiState>>,
    Json(req): Json<RetractLinkReq>,
) -> impl IntoResponse {
    let Ok(bh) = BlobHash::from_hex(req.link_id.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid 64-hex link_id").into_response();
    };
    match state.daemon.node().retract_curated_link(bh) {
        Ok(env) => Json(env).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct ImportLinksReq {
    pub(crate) envelopes_json: String,
}

pub(crate) async fn api_wot_import_links(
    State(state): State<Arc<UiState>>,
    Json(req): Json<ImportLinksReq>,
) -> impl IntoResponse {
    let trimmed = req.envelopes_json.trim();
    let parsed: Vec<SignedEnvelope<localpeer_proto::CuratedLinkEntry>> =
        if trimmed.starts_with('[') {
            match serde_json::from_str(trimmed) {
                Ok(v) => v,
                Err(e) => {
                    return (StatusCode::BAD_REQUEST, format!("invalid curated links JSON array: {e}"))
                        .into_response();
                }
            }
        } else {
            match serde_json::from_str::<SignedEnvelope<localpeer_proto::CuratedLinkEntry>>(trimmed) {
                Ok(one) => vec![one],
                Err(e) => {
                    return (StatusCode::BAD_REQUEST, format!("invalid curated link JSON: {e}"))
                        .into_response();
                }
            }
        };
    match state.daemon.node().import_curated_links(parsed) {
        Ok(merged) => Json(serde_json::json!({ "merged": merged })).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

pub(crate) async fn api_wot_list_packs(State(state): State<Arc<UiState>>) -> impl IntoResponse {
    let packs = state.daemon.node().list_search_packs();
    Json(serde_json::json!({ "packs": packs }))
}

#[derive(Deserialize)]
pub(crate) struct BuildPackReq {
    pub(crate) source_path: String,
    pub(crate) pack_slug: String,
    pub(crate) title: String,
    #[serde(default)]
    pub(crate) description: String,
    #[serde(default)]
    pub(crate) base_url: Option<String>,
    #[serde(default)]
    pub(crate) topics: Vec<String>,
    #[serde(default)]
    pub(crate) source_license: String,
}

pub(crate) async fn api_wot_build_pack(
    State(state): State<Arc<UiState>>,
    Json(req): Json<BuildPackReq>,
) -> impl IntoResponse {
    let src = PathBuf::from(req.source_path.trim());
    if !src.exists() {
        return (StatusCode::BAD_REQUEST, "source_path does not exist").into_response();
    }
    let node = state.daemon.node();
    let tmp_zip = node
        .data_dir()
        .join(localpeer_node::SEARCH_PACKS_DIR)
        .join(format!("build-{}.zip", unix_now()));
    let (doc_count, _bytes) = match localpeer_ai::build_knowledge_pack_from_path(
        &src,
        req.base_url.as_deref(),
        &tmp_zip,
    ) {
        Ok(r) => r,
        Err(e) => return (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    };
    let pub_res = node
        .publish_search_pack(
            req.pack_slug,
            req.title,
            req.description,
            req.topics,
            req.source_license,
            doc_count,
            &tmp_zip,
        )
        .await;
    let _ = tokio::fs::remove_file(&tmp_zip).await;
    match pub_res {
        Ok(env) => {
            // Pre-mount read-only immediately so search is instant on first query.
            let zip_path = localpeer_node::search_pack_zip_path(node.data_dir(), &env.payload);
            let mount_dir = localpeer_node::search_pack_mount_dir(node.data_dir(), &env.payload);
            let _ = localpeer_ai::MountedKnowledgePack::extract_and_mount(
                &zip_path,
                &mount_dir,
                &env.payload.pack_slug,
                &env.payload.title,
            );
            Json(env).into_response()
        }
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct InstallPackReq {
    pub(crate) manifest_json: String,
    #[serde(default)]
    pub(crate) peer_ticket: Option<String>,
}

pub(crate) async fn api_wot_install_pack(
    State(state): State<Arc<UiState>>,
    Json(req): Json<InstallPackReq>,
) -> impl IntoResponse {
    let env: SignedEnvelope<localpeer_proto::SearchPackManifest> =
        match serde_json::from_str(req.manifest_json.trim()) {
            Ok(e) => e,
            Err(e) => {
                return (
                    StatusCode::BAD_REQUEST,
                    format!("invalid SearchPackManifest JSON: {e}"),
                )
                    .into_response();
            }
        };
    let node = state.daemon.node();
    match node
        .install_search_pack(env.clone(), req.peer_ticket.as_deref())
        .await
    {
        Ok(zip_path) => {
            let mount_dir = localpeer_node::search_pack_mount_dir(node.data_dir(), &env.payload);
            if let Err(e) = localpeer_ai::MountedKnowledgePack::extract_and_mount(
                &zip_path,
                &mount_dir,
                &env.payload.pack_slug,
                &env.payload.title,
            ) {
                return (
                    StatusCode::BAD_REQUEST,
                    format!("pack extracted/mounted with error: {e}"),
                )
                    .into_response();
            }
            Json(serde_json::json!({
                "installed": true,
                "pack_slug": env.payload.pack_slug,
                "title": env.payload.title,
                "doc_count": env.payload.doc_count,
                "archive_blob": env.payload.archive_blob.to_hex(),
            }))
            .into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}

#[derive(Deserialize)]
pub(crate) struct ViewReceiptReq {
    pub(crate) creator: String,
    pub(crate) slug: String,
    pub(crate) watch_secs: u32,
    #[serde(default)]
    pub(crate) duration_ms: Option<u64>,
}

/// Emits a privacy-preserving, unlinkable per-video `ViewReceipt` after `>= 30s` (or `>= 50%`
/// of a short clip) of active playback — automatically skipped when `watch_privately` is enabled.
pub(crate) async fn api_emit_view_receipt(
    State(state): State<Arc<UiState>>,
    Json(req): Json<ViewReceiptReq>,
) -> impl IntoResponse {
    let Ok(creator) = ChannelId::from_hex(req.creator.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid creator hex").into_response();
    };
    let slug = req.slug.trim().to_string();
    if slug.is_empty() {
        return (StatusCode::BAD_REQUEST, "slug required").into_response();
    }
    match state
        .daemon
        .node()
        .emit_view_receipt_and_sync(creator, slug, req.watch_secs, req.duration_ms)
        .await
    {
        Ok(Some((env, delivered))) => Json(serde_json::json!({
            "recorded": true,
            "delivered_to_creator": delivered,
            "unlinkable_key": env.author.to_hex(),
        }))
        .into_response(),
        Ok(None) => Json(serde_json::json!({
            "recorded": false,
            "reason": "watch_privately_or_below_threshold",
        }))
        .into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
    }
}
