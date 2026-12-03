//! Atomic disk persistence helpers for LocalPeer Studio settings, imported subscriptions,
//! verified domains, network relay settings, syndication config, and social announce config.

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
use crate::routes::network_sync::*;

/// Persisted external/imported subscriptions filename inside `<data_dir>`.
pub(crate) const IMPORTED_SUBS_FILENAME: &str = "imported_subscriptions.json";

pub(crate) fn load_imported_subscriptions(data_dir: &StdPath) -> Vec<ImportedSubscription> {
    let path = data_dir.join(IMPORTED_SUBS_FILENAME);
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<Vec<ImportedSubscription>>(&raw).ok())
        .unwrap_or_default()
}

pub(crate) fn save_imported_subscriptions(
    data_dir: &StdPath,
    subs: &[ImportedSubscription],
) -> Result<(), String> {
    let path = data_dir.join(IMPORTED_SUBS_FILENAME);
    let json = serde_json::to_string_pretty(subs)
        .map_err(|e| format!("serialize {IMPORTED_SUBS_FILENAME}: {e}"))?;
    localpeer_node::atomic_write_file(&path, json.as_bytes(), false)
        .map_err(|e| format!("write {IMPORTED_SUBS_FILENAME}: {e}"))
}

pub(crate) async fn cleanup_staged_upload(state: &UiState, candidate: &StdPath) {
    // Use `tokio::fs::canonicalize` on BOTH `uploads_root` and `candidate` so `..` segments
    // and symlinks on Unix can NEVER escape `<data_dir>/uploads` (`W3-P0-4`).
    let Ok(uploads_root) = tokio::fs::canonicalize(state.daemon.node().data_dir().join("uploads")).await else {
        return;
    };
    let Ok(canon_candidate) = tokio::fs::canonicalize(candidate).await else {
        return;
    };
    if canon_candidate.starts_with(&uploads_root) && canon_candidate != uploads_root {
        let _ = tokio::fs::remove_file(canon_candidate).await;
    }
}

/// Load persisted verified-domain mappings from `<data_dir>/verified_domains.json` so
/// creators keep their green `✓ Verified` badge across app restarts.
pub(crate) fn load_verified_domains(data_dir: &StdPath) -> HashMap<ChannelId, String> {
    let path = data_dir.join("verified_domains.json");
    let Ok(text) = std::fs::read_to_string(path) else {
        return HashMap::new();
    };
    let Ok(raw) = serde_json::from_str::<HashMap<String, String>>(&text) else {
        return HashMap::new();
    };
    raw.into_iter()
        .filter_map(|(hex, dom)| ChannelId::from_hex(&hex).ok().map(|ch| (ch, dom)))
        .collect()
}

/// Persist verified domains to `<data_dir>/verified_domains.json` atomically (`W3-P0-8`).
pub(crate) async fn record_verified_domain(state: &UiState, ch: ChannelId, domain: String) {
    let snapshot: HashMap<String, String> = {
        let mut map = state.verified_domains.write().await;
        map.insert(ch, domain);
        map.iter().map(|(k, v)| (k.to_hex(), v.clone())).collect()
    };
    let path = state.daemon.node().data_dir().join("verified_domains.json");
    if let Ok(json) = serde_json::to_string_pretty(&snapshot) {
        let _ = localpeer_node::atomic_write_file(&path, json.as_bytes(), false);
    }
}

pub(crate) fn load_sync_config(state: &UiState) -> (SyncConfigDto, Option<String>) {
    let store = state.daemon.node().store();
    let direction = store
        .get_setting("sync_direction")
        .ok()
        .flatten()
        .filter(|d| matches!(d.as_str(), "localpeer_to_youtube" | "youtube_to_localpeer" | "bidirectional"))
        .unwrap_or_else(|| "bidirectional".to_string());
    let youtube_channel_id = store
        .get_setting("sync_youtube_channel_id")
        .ok()
        .flatten()
        .unwrap_or_default();
    let upload_api_base_url = store
        .get_setting("sync_upload_api_base_url")
        .ok()
        .flatten()
        .unwrap_or_default();
    let bearer = store
        .get_setting("sync_bearer_token")
        .ok()
        .flatten()
        .filter(|s| !s.trim().is_empty());
    let outbox_folder = store
        .get_setting("sync_outbox_folder")
        .ok()
        .flatten()
        .unwrap_or_default();

    let dto = SyncConfigDto {
        direction,
        youtube_channel_id,
        upload_api_base_url,
        has_bearer_token: bearer.is_some(),
        outbox_folder,
    };
    (dto, bearer)
}

/// Persisted node-level network scaling settings stored in `<data_dir>/network_settings.json`.
///
/// Why persisted separately from `ChannelProfile`:
/// Relay topology (`default` vs. self-hosted `custom` `iroh-relay` URLs vs. `disabled`) is a
/// local transport setting read before `LocalPeerNode::start` boots the QUIC endpoint, whereas
/// `blossom_mirrors` lives on the creator's publicly signed `ChannelProfile`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PersistedNetworkSettings {
    /// `"default"` | `"custom"` | `"disabled"`
    #[serde(default)]
    pub relay_mode: String,
    /// Self-hosted or regional `iroh-relay` HTTPS/HTTP URLs used when `relay_mode == "custom"`.
    #[serde(default)]
    pub custom_relay_urls: Vec<String>,
    /// Privacy Mode: hide home IP by stripping direct IPv4/IPv6 UDP transports (`clear_ip_transports`).
    #[serde(default)]
    pub relay_only: bool,
}

/// Load persisted relay settings from `<data_dir>/network_settings.json` (defaults cleanly if missing).
pub fn load_persisted_network_settings(data_dir: &std::path::Path) -> PersistedNetworkSettings {
    let path = data_dir.join("network_settings.json");
    let mut cfg: PersistedNetworkSettings = std::fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();
    if cfg.relay_mode.trim().is_empty() {
        cfg.relay_mode = "default".to_string();
    }
    cfg
}

/// Convert persisted network settings into a `localpeer_node::RelaySetting` for node startup.
pub fn relay_setting_from_persisted(cfg: &PersistedNetworkSettings) -> localpeer_node::RelaySetting {
    match cfg.relay_mode.trim().to_ascii_lowercase().as_str() {
        "disabled" => localpeer_node::RelaySetting::Disabled,
        "custom" if !cfg.custom_relay_urls.is_empty() => {
            localpeer_node::RelaySetting::Custom(cfg.custom_relay_urls.clone())
        }
        _ => localpeer_node::RelaySetting::Default,
    }
}

pub(crate) fn save_persisted_network_settings(
    data_dir: &std::path::Path,
    cfg: &PersistedNetworkSettings,
) -> Result<(), String> {
    let path = data_dir.join("network_settings.json");
    let json = serde_json::to_string_pretty(cfg)
        .map_err(|e| format!("serialize network_settings.json: {e}"))?;
    localpeer_node::atomic_write_file(&path, json.as_bytes(), true)
        .map_err(|e| format!("write network_settings.json: {e}"))
}

pub(crate) fn load_social_announce_config(data_dir: &StdPath) -> localpeer_bridge::SocialAnnounceConfig {
    let path = data_dir.join("social_announce.json");
    let Ok(raw) = std::fs::read_to_string(path) else {
        return localpeer_bridge::SocialAnnounceConfig::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

pub(crate) fn save_social_announce_config(
    data_dir: &StdPath,
    cfg: &localpeer_bridge::SocialAnnounceConfig,
) -> Result<(), String> {
    std::fs::create_dir_all(data_dir).map_err(|e| format!("create data_dir: {e}"))?;
    let path = data_dir.join("social_announce.json");
    let raw = serde_json::to_string_pretty(cfg)
        .map_err(|e| format!("serialize social_announce.json: {e}"))?;
    // Atomic write with restrictive `0600` permissions BEFORE writing Mastodon bearer token (`W3-P0-8`).
    localpeer_node::atomic_write_file(&path, raw.as_bytes(), true)
        .map_err(|e| format!("write social_announce.json: {e}"))?;
    Ok(())
}
