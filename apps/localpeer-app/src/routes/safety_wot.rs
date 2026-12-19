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
    pub(crate) discover_trusted_only_default: Option<bool>,
    pub(crate) watch_privately: Option<bool>,
    pub(crate) muted_channels: Option<Vec<String>>,
    pub(crate) refused_blobs: Option<Vec<String>>,
    pub(crate) refused_opaque_blobs: Option<Vec<String>>,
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
    if let Some(v) = req.discover_trusted_only_default {
        policy.discover_trusted_only_default = v;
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
    if let Some(list) = req.refused_opaque_blobs {
        policy.refused_opaque_blobs = localpeer_node::normalize_hex_list(list);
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
    let opaque_hex = localpeer_proto::opaque_deny_hash_blob(&bh).to_hex();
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
        if !policy.refused_opaque_blobs.contains(&opaque_hex) {
            policy.refused_opaque_blobs.push(opaque_hex);
        }
    } else {
        policy.refused_blobs.retain(|b| b != &hex);
        policy.refused_opaque_blobs.retain(|b| b != &opaque_hex);
    }
    if let Err(e) = state.daemon.node().save_safety_policy(&policy) {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }
    if req.refused
        && let Ok((_, scrubbed)) = state.daemon.node().purge_refused_blob(bh).await
    {
        for (author, slug) in scrubbed {
            let _ = state.search.remove_creation(author, &slug).await;
        }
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
    let blobs_to_purge: Vec<BlobHash> = env
        .payload
        .entries
        .iter()
        .filter_map(|e| {
            if e.kind == localpeer_proto::SafetyLabelKind::RefusedContent
                && let localpeer_proto::SafetyLabelTarget::Blob(bh) = e.target
            {
                Some(bh)
            } else {
                None
            }
        })
        .collect();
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
    for bh in blobs_to_purge {
        if let Ok((_, scrubbed)) = state.daemon.node().purge_refused_blob(bh).await {
            for (author, slug) in scrubbed {
                let _ = state.search.remove_creation(author, &slug).await;
            }
        }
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
    #[serde(default)]
    pub(crate) opaque: bool,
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
        let target = if req.opaque {
            localpeer_proto::SafetyLabelTarget::OpaqueChannel(
                localpeer_proto::opaque_deny_hash_channel(&ch),
            )
        } else {
            localpeer_proto::SafetyLabelTarget::Channel(ch)
        };
        entries.push(localpeer_proto::SafetyLabelEntry {
            target,
            kind: label_kind,
            reason: req.reason.trim().to_string(),
        });
    }
    if let Some(b_raw) = req.target_blob.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let Ok(bh) = BlobHash::from_hex(b_raw) else {
            return (StatusCode::BAD_REQUEST, "invalid target_blob hex").into_response();
        };
        let target = if req.opaque {
            localpeer_proto::SafetyLabelTarget::OpaqueBlob(
                localpeer_proto::opaque_deny_hash_blob(&bh),
            )
        } else {
            localpeer_proto::SafetyLabelTarget::Blob(bh)
        };
        entries.push(localpeer_proto::SafetyLabelEntry {
            target,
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

#[derive(Deserialize)]
pub(crate) struct BlockAndReportReq {
    pub(crate) blob_hash: String,
    #[serde(default)]
    pub(crate) channel_id: Option<String>,
    #[serde(default)]
    pub(crate) slug: Option<String>,
    #[serde(default)]
    pub(crate) provenance_phash: Option<String>,
    #[serde(default)]
    pub(crate) frame_phashes: Vec<String>,
    #[serde(default)]
    pub(crate) reason: String,
}

/// 1-Click Zero-Custody "Block, Purge Disk & Report Illegal Content" endpoint (`VULN-5` + `VULN-8`).
///
/// Why zero media bytes are ever transmitted:
/// Under criminal CSAM statutes (18 U.S.C. § 2252A, UK PCA 1978, Australian Criminal Code
/// Div 474.22), volunteers and open-source developers are strictly forbidden from receiving or
/// reviewing prohibited files. This endpoint:
/// 1. Refuses `blob_hash`, its irreversible BadBits `opaque_deny_hash_blob`, and all known
///    `provenance_phash` / multi-frame `frame_phashes` locally.
/// 2. Locally mutes & unsubscribes `channel_id` so auto-pinning stops immediately.
/// 3. Physically purges any cached bytes from `FsStore`, `HttpRangeGateway`, SQLite, and `tantivy`.
/// 4. Returns a metadata-only cryptographic forensic receipt + direct statutory hotline links
///    (Australia eSafety, AFP ACCCE, US NCMEC CyberTipline, UK IWF, and INHOPE) plus a BadBits
///    double-hashed `SignedEnvelope<SafetyLabelList>` containing zero cleartext content hashes.
pub(crate) async fn api_block_and_report_illegal(
    State(state): State<Arc<UiState>>,
    Json(req): Json<BlockAndReportReq>,
) -> impl IntoResponse {
    let Ok(bh) = BlobHash::from_hex(req.blob_hash.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid 64-hex blob_hash").into_response();
    };
    let blob_hex = bh.to_hex();
    let opaque_blob = localpeer_proto::opaque_deny_hash_blob(&bh);
    let opaque_blob_hex = opaque_blob.to_hex();

    // Gather any known perceptual hashes (`provenance_phash` + `frame_phashes`) for this item
    // BEFORE purging its metadata from SQLite/discovery so re-encodes are also blocked!
    let known = collect_all_known_creations(&state).await;
    let matched_dto = known
        .values()
        .find(|c| {
            c.blob == blob_hex
                || (req
                    .channel_id
                    .as_deref()
                    .is_some_and(|ch| c.creator.eq_ignore_ascii_case(ch.trim()))
                    && req.slug.as_deref().is_some_and(|s| c.slug == s.trim()))
        })
        .cloned();

    let mut policy = state.daemon.node().load_safety_policy();
    // Note: Blocking & purging suspected illegal content is ALWAYS permitted even while Family Mode
    // is locked (only *weakening* safety settings requires the parental PIN!).
    if !policy.refused_blobs.contains(&blob_hex) {
        policy.refused_blobs.push(blob_hex.clone());
    }
    if !policy.refused_opaque_blobs.contains(&opaque_blob_hex) {
        policy.refused_opaque_blobs.push(opaque_blob_hex.clone());
    }

    let mut parsed_ch: Option<ChannelId> = None;
    let raw_ch_candidate = req
        .channel_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| matched_dto.as_ref().map(|d| d.creator.as_str()));
    if let Some(ch_raw) = raw_ch_candidate {
        let Ok(ch) = ChannelId::from_hex(ch_raw) else {
            return (StatusCode::BAD_REQUEST, "invalid 64-hex channel_id").into_response();
        };
        if ch != state.daemon.node().channel_id() {
            let ch_hex = ch.to_hex();
            if !policy.muted_channels.contains(&ch_hex) {
                policy.muted_channels.push(ch_hex);
            }
            let _ = state.daemon.node().unsubscribe_channel(ch, false).await;
        }
        parsed_ch = Some(ch);
    }

    let mut collected_phashes: Vec<localpeer_proto::PerceptualHash> = Vec::new();
    let mut push_phash = |raw: &str| {
        if let Ok(p) = localpeer_proto::PerceptualHash::from_hex(raw.trim())
            && !collected_phashes.contains(&p)
        {
            collected_phashes.push(p);
        }
    };
    if let Some(ref p) = req.provenance_phash {
        push_phash(p);
    }
    for fp in &req.frame_phashes {
        push_phash(fp);
    }
    if let Some(ref dto) = matched_dto {
        if let Some(ref p) = dto.provenance_phash {
            push_phash(p);
        }
        for fp in &dto.frame_phashes {
            push_phash(fp);
        }
    }
    for p in &collected_phashes {
        let p_hex = p.to_hex();
        if !policy.refused_phashes.contains(&p_hex) {
            policy.refused_phashes.push(p_hex);
        }
    }

    if let Err(e) = state.daemon.node().save_safety_policy(&policy) {
        return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response();
    }

    let (disk_purged, scrubbed) = match state.daemon.node().purge_refused_blob(bh).await {
        Ok(res) => res,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    };
    for (author, slug) in &scrubbed {
        let _ = state.search.remove_creation(*author, slug).await;
    }
    if let (Some(ch), Some(slug)) = (
        parsed_ch,
        req.slug
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| matched_dto.as_ref().map(|d| d.slug.as_str())),
    ) {
        let _ = state.search.remove_creation(ch, slug).await;
    }

    let clean_reason = if req.reason.trim().is_empty() {
        "Blocked and purged locally via zero-custody illegal content report".to_string()
    } else {
        req.reason.trim().chars().take(240).collect()
    };

    // Build an irreversible BadBits double-hashed `SafetyLabelList` envelope so community stewards
    // can share an opaque refusal pack without exposing raw illegal hashes in cleartext (`VULN-4`).
    let mut opaque_entries = vec![localpeer_proto::SafetyLabelEntry {
        target: localpeer_proto::SafetyLabelTarget::OpaqueBlob(opaque_blob),
        kind: localpeer_proto::SafetyLabelKind::RefusedContent,
        reason: clean_reason.clone(),
    }];
    if let Some(ch) = parsed_ch {
        opaque_entries.push(localpeer_proto::SafetyLabelEntry {
            target: localpeer_proto::SafetyLabelTarget::OpaqueChannel(
                localpeer_proto::opaque_deny_hash_channel(&ch),
            ),
            kind: localpeer_proto::SafetyLabelKind::RefusedContent,
            reason: clean_reason.clone(),
        });
    }
    for p in &collected_phashes {
        opaque_entries.push(localpeer_proto::SafetyLabelEntry {
            target: localpeer_proto::SafetyLabelTarget::OpaquePerceptualHash(
                localpeer_proto::opaque_deny_hash_phash(p),
            ),
            kind: localpeer_proto::SafetyLabelKind::RefusedContent,
            reason: clean_reason.clone(),
        });
    }
    let signed_opaque_pack = state
        .daemon
        .node()
        .sign_safety_label_list(localpeer_proto::SafetyLabelList {
            list_name: "Opaque Illegal-Content Refusal Pack (BadBits Double-Hashed)".to_string(),
            description: "Irreversible BLAKE3 double-hashed RefusedContent entries (zero cleartext hashes)."
                .to_string(),
            entries: opaque_entries,
            seq: unix_now(),
        })
        .ok();

    let effective_slug = req
        .slug
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| matched_dto.map(|d| d.slug))
        .or_else(|| scrubbed.first().map(|(_, s)| s.clone()));

    let receipt = localpeer_proto::ZeroCustodyEvidenceReceipt {
        schema: "localpeer/zero-custody-safety-evidence/v1".to_string(),
        zero_media_bytes_policy:
            "ZERO media bytes or thumbnails included. Submit cryptographic hashes directly to statutory authorities below; never send prohibited files to open-source developers."
                .to_string(),
        reported_at_unix: unix_now(),
        blob_hash_blake3: blob_hex,
        opaque_badbits_hash: opaque_blob_hex,
        channel_id_ed25519: parsed_ch.map(|c| c.to_hex()),
        opaque_channel_hash: parsed_ch
            .map(|c| localpeer_proto::opaque_deny_hash_channel(&c).to_hex()),
        slug: effective_slug,
        provenance_phash: collected_phashes.first().map(|p| p.to_hex()),
        frame_phashes: collected_phashes.iter().map(|p| p.to_hex()).collect(),
        reason: clean_reason,
        local_disk_purged: disk_purged,
        official_hotlines: localpeer_proto::official_illegal_content_hotlines(),
    };

    Json(serde_json::json!({
        "ok": true,
        "local_disk_purged": disk_purged,
        "scrubbed_creations": scrubbed.len(),
        "receipt": receipt,
        "signed_opaque_pack": signed_opaque_pack,
    }))
    .into_response()
}

#[derive(Deserialize)]
pub(crate) struct ScanVisualFrameReq {
    pub(crate) blob_hash: String,
    #[serde(default)]
    pub(crate) creator_id: Option<String>,
    /// Hex-encoded `64×64` `RGBA` (`32,768` hex chars) or `RGB24` (`24,576` hex chars) frame sample
    /// captured locally from the loopback Watch player for unverified channels (`VULN-7`).
    pub(crate) frame_hex: String,
}

/// On-device playback visual frame guard (`VULN-7`, catches `"gts6"` bait-and-switch explicit
/// frames hidden behind a clean title or fake cover on unverified / unsubscribed channels).
///
/// Non-ban & zero-telemetry invariants:
/// - Runs 100% on `127.0.0.1` in `< 0.5 ms` with zero outbound network calls.
/// - Direct subscriptions and own videos ALWAYS return `should_pause_and_blur: false`.
/// - Never deletes or refuses legal content — only caches an advisory `"visual-nsfw"` blur in
///   the viewer's local `safety_policy.json` when Safe Mode is enabled.
pub(crate) async fn api_scan_visual_frame(
    State(state): State<Arc<UiState>>,
    Json(req): Json<ScanVisualFrameReq>,
) -> impl IntoResponse {
    let Ok(bh) = BlobHash::from_hex(req.blob_hash.trim()) else {
        return (StatusCode::BAD_REQUEST, "invalid 64-hex blob_hash").into_response();
    };
    let clean_hex = req.frame_hex.trim();
    let expected_rgb_hex = localpeer_ai::RGB64_FRAME_BYTES * 2;
    let expected_rgba_hex = localpeer_ai::RGBA64_FRAME_BYTES * 2;
    if clean_hex.len() != expected_rgb_hex && clean_hex.len() != expected_rgba_hex {
        return (
            StatusCode::BAD_REQUEST,
            "frame_hex must be 64x64 RGB24 (24576 hex chars) or RGBA (32768 hex chars)",
        )
            .into_response();
    }
    let Some(raw_bytes) = decode_hex_exact(clean_hex) else {
        return (StatusCode::BAD_REQUEST, "invalid hex in frame_hex").into_response();
    };
    let rgb_frame = if raw_bytes.len() == localpeer_ai::RGBA64_FRAME_BYTES {
        match localpeer_ai::rgba64_to_rgb64(&raw_bytes) {
            Ok(f) => f,
            Err(e) => return (StatusCode::BAD_REQUEST, e.to_string()).into_response(),
        }
    } else {
        let mut f = [0u8; localpeer_ai::RGB64_FRAME_BYTES];
        f.copy_from_slice(&raw_bytes);
        f
    };

    let self_ch = state.daemon.node().channel_id();
    let parsed_creator = req
        .creator_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| ChannelId::from_hex(s).ok());
    let is_self = parsed_creator == Some(self_ch);
    let is_subscribed = if let Some(ch) = parsed_creator {
        state
            .daemon
            .node()
            .store()
            .list_subscriptions()
            .await
            .unwrap_or_default()
            .contains(&ch)
    } else {
        false
    };
    let bypass_blur = is_self || is_subscribed;

    let (report, _) = localpeer_ai::scan_rgb64_frames(bh, &[rgb_frame]);
    let mut policy = state.daemon.node().load_safety_policy();
    if report.flagged && !bypass_blur && policy.mark_blob_visual_nsfw(&bh) {
        let _ = state.daemon.node().save_safety_policy(&policy);
    }

    Json(serde_json::json!({
        "ok": true,
        "flagged": report.flagged,
        "max_confidence_bps": report.max_confidence_bps,
        "should_pause_and_blur": report.flagged && !bypass_blur && policy.safe_mode_default,
        "bypassed_for_subscription": bypass_blur,
        "label": if report.flagged { Some(localpeer_ai::VISUAL_NSFW_LABEL) } else { None },
    }))
    .into_response()
}

fn decode_hex_exact(hex_str: &str) -> Option<Vec<u8>> {
    if !hex_str.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(hex_str.len() / 2);
    for pair in hex_str.as_bytes().as_chunks::<2>().0 {
        let hi = (pair[0] as char).to_digit(16)? as u8;
        let lo = (pair[1] as char).to_digit(16)? as u8;
        out.push((hi << 4) | lo);
    }
    Some(out)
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
