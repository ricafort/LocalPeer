//! Shared Studio API DTO types, protocol-to-JSON converters, and input normalization helpers.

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
use crate::middleware::*;
use crate::persistence::*;

#[derive(Clone, Serialize)]
pub(crate) struct ChapterDto {
    pub(crate) start_ms: u64,
    pub(crate) end_ms: u64,
    pub(crate) title: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct RemixCreditDto {
    pub(crate) creator: String,
    pub(crate) slug: String,
    pub(crate) relationship: String,
}

#[derive(Clone, Serialize)]
pub(crate) struct RenditionDto {
    pub(crate) label: String,
    pub(crate) mime_type: String,
    pub(crate) blob: String,
    pub(crate) byte_len: u64,
    pub(crate) width: Option<u32>,
    pub(crate) height: Option<u32>,
    pub(crate) stream_url: String,
}

#[derive(Clone, Serialize)]
pub(crate) struct CreationDto {
    pub(crate) creator: String,
    pub(crate) creator_handle: String,
    pub(crate) creator_avatar_url: Option<String>,
    pub(crate) origin: String,
    pub(crate) kind: String,
    pub(crate) slug: String,
    pub(crate) title: String,
    pub(crate) description_md: String,
    pub(crate) tags: Vec<String>,
    pub(crate) blob: String,
    pub(crate) byte_len: u64,
    pub(crate) duration_ms: Option<u64>,
    pub(crate) thumbnail_url: Option<String>,
    pub(crate) caption_url: Option<String>,
    pub(crate) chapters: Vec<ChapterDto>,
    pub(crate) stream_url: String,
    pub(crate) renditions: Vec<RenditionDto>,
    pub(crate) share_url: String,
    pub(crate) published_at: u64,
    pub(crate) in_watch_later: bool,
    pub(crate) youtube_mirror_video_id: Option<String>,
    pub(crate) member_tier_key_id: Option<String>,
    pub(crate) has_member_access: bool,
    pub(crate) provenance_phash: Option<String>,
    pub(crate) frame_phashes: Vec<String>,
    pub(crate) provenance_status: String,
    pub(crate) provenance_original_creator: Option<String>,
    pub(crate) provenance_original_slug: Option<String>,
    pub(crate) remixed_from: Vec<RemixCreditDto>,
    pub(crate) safety_blurred: bool,
    pub(crate) safety_labels: Vec<String>,
    pub(crate) safety_reasons: Vec<String>,
    pub(crate) is_trusted_channel: bool,
    pub(crate) wot_score: i64,
}

#[derive(Serialize)]
pub(crate) struct SponsorDto {
    pub(crate) campaign_id: String,
    pub(crate) sponsor_name: String,
    pub(crate) cta_title: String,
    pub(crate) cta_url: String,
    pub(crate) promo_code: Option<String>,
    pub(crate) target_mode: String,
    pub(crate) target_slugs: Vec<String>,
    pub(crate) active_from: u64,
    pub(crate) expires_at: u64,
    pub(crate) status: String,
}

/// Convert a signed `SponsorSlotManifest` into a UI-friendly DTO with live status (`active`,
/// `scheduled`, or `ended`) so Studio can manage multiple concurrent sponsor campaigns cleanly.
pub(crate) fn sponsor_to_dto(env: &SignedEnvelope<SponsorSlotManifest>, now: u64) -> SponsorDto {
    let p = &env.payload;
    let (target_mode, target_slugs) = match &p.target {
        SponsorTarget::AllCatalog => ("all".to_string(), Vec::new()),
        SponsorTarget::Slugs(slugs) => ("slugs".to_string(), slugs.clone()),
    };
    let status = if now >= p.expires_at {
        "ended"
    } else if now < p.active_from {
        "scheduled"
    } else {
        "active"
    };
    SponsorDto {
        campaign_id: p.campaign_id.clone(),
        sponsor_name: p.sponsor_name.clone(),
        cta_title: p.cta_title.clone(),
        cta_url: p.cta_url.clone(),
        promo_code: p.promo_code.clone(),
        target_mode,
        target_slugs,
        active_from: p.active_from,
        expires_at: p.expires_at,
        status: status.to_string(),
    }
}

/// Append privacy-preserving UTM query parameters to a sponsor CTA URL if they are not already
/// present so brands can verify clicks and conversions directly on their own analytics server
/// without LocalPeer embedding any viewer-tracking pixels.
pub(crate) fn append_utm_params(raw_url: &str, campaign_slug: &str) -> String {
    let trimmed = raw_url.trim();
    if trimmed.contains("utm_source=") {
        return trimmed.to_string();
    }
    let clean_campaign: String = campaign_slug
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .take(48)
        .collect();
    let sep = if trimmed.contains('?') { '&' } else { '?' };
    format!(
        "{trimmed}{sep}utm_source=localpeer&utm_medium=creator&utm_campaign={}",
        if clean_campaign.is_empty() {
            "sponsor"
        } else {
            clean_campaign.as_str()
        }
    )
}

/// JSON-friendly representation of a discovered P2P peer (always exposes hex `channel_id`
/// instead of raw `[u8; 32]` byte arrays so UI peer chips render cleanly and click through).
#[derive(Serialize)]
pub(crate) struct PeerDto {
    pub(crate) channel_id: String,
    pub(crate) handle: Option<String>,
    pub(crate) display_name: Option<String>,
    pub(crate) avatar_url: Option<String>,
    pub(crate) source: String,
    pub(crate) online: bool,
    pub(crate) last_seen_unix: u64,
}

pub(crate) fn peer_to_dto(p: &localpeer_node::DiscoveredPeer) -> PeerDto {
    let ch_hex = p.channel_id.to_hex();
    let avatar_url = p
        .avatar_blob
        .map(|b| format!("/api/thumb/{}/{}", ch_hex, b.to_hex()));
    PeerDto {
        channel_id: ch_hex,
        handle: p.handle.clone(),
        display_name: p.display_name.clone(),
        avatar_url,
        source: p.source.clone(),
        online: p.online,
        last_seen_unix: p.last_seen_unix,
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct PaymentLinkDto {
    pub(crate) kind: String,
    pub(crate) label: String,
    pub(crate) value: String,
}

pub(crate) fn payment_to_dto(p: &PaymentMethod) -> PaymentLinkDto {
    match p {
        PaymentMethod::FiatLink { label, url } => PaymentLinkDto {
            kind: "fiat".to_string(),
            label: label.clone(),
            value: url.clone(),
        },
        PaymentMethod::Bolt12Offer { offer } => PaymentLinkDto {
            kind: "bolt12".to_string(),
            label: "Bitcoin Lightning (BOLT 12)".to_string(),
            value: offer.clone(),
        },
        PaymentMethod::Monero { address } => PaymentLinkDto {
            kind: "monero".to_string(),
            label: "Monero (XMR)".to_string(),
            value: address.clone(),
        },
    }
}

pub(crate) fn kind_to_str(kind: &MediaKind) -> &'static str {
    match kind {
        MediaKind::Video => "video",
        MediaKind::ShortClip => "short",
        MediaKind::LiveStream => "live",
        MediaKind::Audio => "audio",
        MediaKind::Article => "article",
        MediaKind::AssetBundle => "bundle",
    }
}

pub(crate) fn parse_media_kind(raw: &str) -> MediaKind {
    match raw.trim().to_ascii_lowercase().as_str() {
        "short" | "shortclip" => MediaKind::ShortClip,
        "audio" | "podcast" => MediaKind::Audio,
        "article" => MediaKind::Article,
        "bundle" => MediaKind::AssetBundle,
        _ => MediaKind::Video,
    }
}

pub(crate) struct PeerVisualMeta {
    pub(crate) handle: String,
    pub(crate) avatar_url: Option<String>,
    /// Creator's own canonical zero-install HTTPS web portal base URL (populated only for
    /// `self_ch` so Copy Share Link upgrades automatically to `{base}/watch/<slug>.html`).
    pub(crate) public_base_url: Option<String>,
}

/// Validates a creator-supplied `public_base_url` used for zero-install web watch links.
/// Allows strictly `https://` URLs (or loopback `http://127.0.0.1` / `http://localhost` for
/// offline tests) with no embedded credentials, query string, or fragment.
pub(crate) fn sanitize_public_base_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    let parsed = reqwest::Url::parse(trimmed).ok()?;
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return None;
    }
    let host = parsed.host_str()?;
    let is_loopback = host.eq_ignore_ascii_case("localhost")
        || host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    match parsed.scheme() {
        "https" => Some(trimmed.to_string()),
        "http" if is_loopback => Some(trimmed.to_string()),
        _ => None,
    }
}

pub(crate) async fn build_visual_meta_map(state: &UiState) -> HashMap<ChannelId, PeerVisualMeta> {
    let mut map = HashMap::new();
    let self_ch = state.daemon.node().channel_id();
    let (local_handle, _, _, local_avatar, _, _) = current_local_profile(state).await;
    let social_cfg = load_social_announce_config(state.daemon.node().data_dir());
    let local_public_base = sanitize_public_base_url(&social_cfg.public_base_url);
    map.insert(
        self_ch,
        PeerVisualMeta {
            handle: local_handle,
            avatar_url: local_avatar,
            public_base_url: local_public_base,
        },
    );
    for peer in state.daemon.node().discovered_peers() {
        let hex = peer.channel_id.to_hex();
        let handle = peer
            .handle
            .unwrap_or_else(|| format!("{}…", &hex[..12]));
        let avatar_url = peer
            .avatar_blob
            .map(|b| format!("/api/thumb/{}/{}", hex, b.to_hex()));
        map.insert(
            peer.channel_id,
            PeerVisualMeta {
                handle,
                avatar_url,
                public_base_url: None,
            },
        );
    }
    map
}

pub(crate) fn watch_later_key_set(state: &UiState) -> HashSet<(String, String)> {
    state
        .daemon
        .node()
        .store()
        .list_watch_later()
        .unwrap_or_default()
        .into_iter()
        .map(|(ch, slug, _)| (ch.to_hex(), slug))
        .collect()
}

pub(crate) fn manifest_to_dto(
    state: &UiState,
    env: SignedEnvelope<CreationManifest>,
    origin: &str,
    meta_map: &HashMap<ChannelId, PeerVisualMeta>,
    wl_set: &HashSet<(String, String)>,
) -> Option<CreationDto> {
    let first = env.payload.renditions.first()?;
    let blob_hex = first.blob.to_hex();
    let creator_hex = env.author.to_hex();
    let (creator_handle, creator_avatar_url) = match meta_map.get(&env.author) {
        Some(m) => (m.handle.clone(), m.avatar_url.clone()),
        None => (format!("{}…", &creator_hex[..12]), None),
    };
    let thumbnail_url = env
        .payload
        .thumbnail_blob
        .map(|tb| format!("/api/thumb/{}/{}", creator_hex, tb.to_hex()));
    let caption_url = env
        .payload
        .captions
        .first()
        .map(|c| format!("/api/vtt/{}/{}", creator_hex, c.vtt_blob.to_hex()));
    let chapters = env
        .payload
        .chapters
        .into_iter()
        .map(|c| ChapterDto {
            start_ms: c.start_ms,
            end_ms: c.end_ms,
            title: c.title,
        })
        .collect();
    let in_watch_later = wl_set.contains(&(creator_hex.clone(), env.payload.slug.clone()));

    let has_member_access = match env.payload.member_tier_key_id.as_deref() {
        Some(tier) => state.daemon.node().has_member_access(&env.author, tier),
        None => true,
    };
    let stream_url = match env.payload.member_tier_key_id.as_deref() {
        Some(tier) => format!("/api/member-stream/{creator_hex}/{blob_hex}/{tier}"),
        None => state.daemon.node().http_blob_url(&first.blob),
    };
    let renditions: Vec<RenditionDto> = env
        .payload
        .renditions
        .iter()
        .map(|r| {
            let r_blob = r.blob.to_hex();
            let r_stream = match env.payload.member_tier_key_id.as_deref() {
                Some(tier) => format!("/api/member-stream/{creator_hex}/{r_blob}/{tier}"),
                None => state.daemon.node().http_blob_url(&r.blob),
            };
            RenditionDto {
                label: r.label.clone(),
                mime_type: r.mime_type.clone(),
                blob: r_blob,
                byte_len: r.byte_len,
                width: r.width,
                height: r.height,
                stream_url: r_stream,
            }
        })
        .collect();

    let provenance_phash = env.payload.provenance_phash.map(|p| p.to_hex());
    let frame_phashes: Vec<String> = env
        .payload
        .frame_phashes
        .iter()
        .map(|p| p.to_hex())
        .collect();
    let remixed_from = env
        .payload
        .remixed_from
        .into_iter()
        .map(|r| RemixCreditDto {
            creator: r.creator.to_hex(),
            slug: r.slug,
            relationship: "remix".to_string(),
        })
        .collect();

    // When the creator has configured their own Zero-Install Web URL (`public_base_url`),
    // default Copy Share Link on their own PUBLIC creations to `{base}/watch/<slug>.html`
    // (works seamlessly on both Static Channel Site Exports and `--public-web` portals).
    // Members-only encrypted creations and other creators' videos always use the P2P launcher
    // hash link without any `?m=` parameter (preserving safe-harbor isolation).
    let share_url = if env.author == state.daemon.node().channel_id()
        && env.payload.member_tier_key_id.is_none()
        && let Some(base) = meta_map
            .get(&env.author)
            .and_then(|m| m.public_base_url.as_deref())
    {
        format!("{base}/watch/{}.html", env.payload.slug)
    } else {
        format!("{SHARE_LINK_BASE}{creator_hex}/{blob_hex}")
    };

    Some(CreationDto {
        share_url,
        creator: creator_hex,
        creator_handle,
        creator_avatar_url,
        origin: origin.to_string(),
        kind: kind_to_str(&env.payload.kind).to_string(),
        slug: env.payload.slug,
        title: env.payload.title,
        description_md: env.payload.description_md,
        tags: env.payload.tags,
        byte_len: first.byte_len,
        duration_ms: env.payload.duration_ms,
        thumbnail_url,
        caption_url,
        chapters,
        stream_url,
        renditions,
        blob: blob_hex,
        published_at: env.payload.published_at,
        in_watch_later,
        youtube_mirror_video_id: env.payload.youtube_mirror_video_id,
        member_tier_key_id: env.payload.member_tier_key_id,
        has_member_access,
        provenance_phash,
        frame_phashes,
        provenance_status: "original".to_string(),
        provenance_original_creator: None,
        provenance_original_slug: None,
        remixed_from,
        safety_blurred: false,
        safety_labels: Vec::new(),
        safety_reasons: Vec::new(),
        is_trusted_channel: origin == "local" || origin == "subscription",
        wot_score: 0,
    })
}

pub(crate) async fn current_local_profile(
    state: &UiState,
) -> (
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    Vec<PaymentLinkDto>,
) {
    let ch = state.daemon.node().channel_id();
    let ch_hex = ch.to_hex();
    if let Ok(Some(prof)) = state.daemon.node().store().get_channel_profile(&ch).await {
        let handle = format_handle(&prof.payload.slug, &ch).unwrap_or_else(|_| "@creator".into());
        let avatar_url = prof
            .payload
            .avatar_blob
            .map(|b| format!("/api/thumb/{}/{}", ch_hex, b.to_hex()));
        let banner_url = prof
            .payload
            .banner_blob
            .map(|b| format!("/api/thumb/{}/{}", ch_hex, b.to_hex()));
        let payments = prof
            .payload
            .payment_links
            .iter()
            .map(payment_to_dto)
            .collect();
        return (
            handle,
            prof.payload.display_name,
            prof.payload.bio,
            avatar_url,
            banner_url,
            payments,
        );
    }
    let fallback = state
        .daemon
        .status()
        .await
        .map(|s| s.handle)
        .unwrap_or_else(|_| "@creator".into());
    (
        fallback,
        "LocalPeer Creator".to_string(),
        String::new(),
        None,
        None,
        vec![],
    )
}

pub(crate) async fn collect_channel_creations(
    state: &UiState,
    channel: &ChannelId,
    origin: &str,
    meta_map: &HashMap<ChannelId, PeerVisualMeta>,
    wl_set: &HashSet<(String, String)>,
) -> Vec<CreationDto> {
    state
        .daemon
        .node()
        .store()
        .list_creations(channel)
        .await
        .unwrap_or_default()
        .into_iter()
        .filter_map(|env| manifest_to_dto(state, env, origin, meta_map, wl_set))
        .collect()
}

/// Collect a unified map of ALL creations known to this node (local + subscriptions + network).
pub(crate) async fn collect_all_known_creations(state: &UiState) -> HashMap<(String, String), CreationDto> {
    let meta_map = build_visual_meta_map(state).await;
    let wl_set = watch_later_key_set(state);
    let self_ch = state.daemon.node().channel_id();
    let subs = state
        .daemon
        .node()
        .store()
        .list_subscriptions()
        .await
        .unwrap_or_default();

    let mut out: HashMap<(String, String), CreationDto> = HashMap::new();

    for env in state.daemon.node().discovered_creations() {
        let origin = if subs.contains(&env.author) {
            "subscription"
        } else {
            "network"
        };
        if let Some(dto) = manifest_to_dto(state, env, origin, &meta_map, &wl_set) {
            out.insert((dto.creator.clone(), dto.slug.clone()), dto);
        }
    }
    for sub in &subs {
        if *sub == self_ch {
            continue;
        }
        for dto in collect_channel_creations(state, sub, "subscription", &meta_map, &wl_set).await {
            out.insert((dto.creator.clone(), dto.slug.clone()), dto);
        }
    }
    for dto in collect_channel_creations(state, &self_ch, "local", &meta_map, &wl_set).await {
        out.insert((dto.creator.clone(), dto.slug.clone()), dto);
    }

    // Evaluate first-seen perceptual provenance (`pHash`) across all known creations so later
    // freebooter re-uploads point viewers back to the original creator without central bans.
    let mut registry = ProvenanceRegistry::new();
    for dto in out.values() {
        if let Some(ref phex) = dto.provenance_phash
            && let Some(phash) = parse_phash_hex(phex)
            && let Ok(ch) = ChannelId::from_hex(&dto.creator)
        {
            registry.register(ProvenanceRecord {
                creator: ch,
                slug: dto.slug.clone(),
                first_seen_at: dto.published_at,
                phash,
            });
        }
    }
    for dto in out.values_mut() {
        if let Some(ref phex) = dto.provenance_phash
            && let Some(phash) = parse_phash_hex(phex)
            && let Ok(ch) = ChannelId::from_hex(&dto.creator)
            && let ProvenanceVerdict::LikelyFreebooterRip {
                original_creator,
                original_slug,
                ..
            } = registry.evaluate(&ch, &phash, dto.published_at)
        {
            dto.provenance_status = "likely_rip".to_string();
            dto.provenance_original_creator = Some(original_creator.to_hex());
            dto.provenance_original_slug = Some(original_slug);
        }
    }
    out
}

pub(crate) fn parse_phash_hex(hex: &str) -> Option<localpeer_proto::PerceptualHash> {
    let clean = hex.trim();
    if clean.len() != 32 {
        return None;
    }
    let mut arr = [0u8; 16];
    for (i, chunk) in clean.as_bytes().as_chunks::<2>().0.iter().enumerate() {
        let s = std::str::from_utf8(chunk).ok()?;
        arr[i] = u8::from_str_radix(s, 16).ok()?;
    }
    Some(localpeer_proto::PerceptualHash::from_bytes(arr))
}

pub(crate) fn sanitize_tags(raw_tags: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    for raw in raw_tags {
        let clean: String = raw
            .trim()
            .trim_start_matches('#')
            .to_ascii_lowercase()
            .chars()
            .take(32)
            .collect();
        if !clean.is_empty() && !out.contains(&clean) {
            out.push(clean);
            if out.len() >= MAX_TAGS {
                break;
            }
        }
    }
    out
}

pub(crate) fn default_upload_name() -> String {
    "upload.mp4".to_string()
}

pub(crate) fn sanitize_filename(raw: &str) -> String {
    let base = StdPath::new(raw)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("media.mp4");
    let clean: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(96)
        .collect();
    if clean.is_empty() {
        "media.mp4".to_string()
    } else {
        clean
    }
}

/// Extracts a clean YouTube video ID from either a full YouTube URL (`watch?v=`, `youtu.be/`,
/// `shorts/`) or a bare 11-character ID. Strictly local string parsing — zero network calls.
pub fn normalize_youtube_video_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let candidate = if let Some(after_v) = trimmed.split("v=").nth(1) {
        after_v.split(&['&', '#', '?'][..]).next().unwrap_or("")
    } else if let Some(after_short) = trimmed.split("youtu.be/").nth(1) {
        after_short.split(&['&', '#', '?', '/'][..]).next().unwrap_or("")
    } else if let Some(after_shorts) = trimmed.split("/shorts/").nth(1) {
        after_shorts.split(&['&', '#', '?', '/'][..]).next().unwrap_or("")
    } else {
        trimmed
    };
    let clean = candidate.trim();
    if clean.len() >= 6
        && clean.len() <= 24
        && clean
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        Some(clean.to_string())
    } else {
        None
    }
}

pub(crate) fn clean_title_from_path(path: &StdPath) -> String {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Imported Video");
    let cleaned = stem.replace(['_', '-'], " ");
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "Imported Video".to_string()
    } else {
        trimmed.chars().take(MAX_TITLE_CHARS).collect()
    }
}

pub(crate) fn is_supported_batch_media(path: &StdPath) -> Option<MediaKind> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "mp4" | "mkv" | "webm" | "mov" | "m4v" => Some(MediaKind::Video),
        "flac" | "mp3" | "opus" | "m4a" | "wav" => Some(MediaKind::Audio),
        _ => None,
    }
}

pub(crate) fn default_true() -> bool {
    true
}

/// Normalize a creator-entered domain or URL (e.g. `https://ricafort.github.io/LocalPeer` -> `ricafort.github.io`).
pub fn normalize_domain_name(raw: &str) -> Option<String> {
    let mut s = raw.trim().to_ascii_lowercase();
    for prefix in ["https://", "http://"] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.to_string();
        }
    }
    let host = s.split('/').next().unwrap_or("").trim().trim_end_matches('.');
    // Strip optional port only if non-empty host remains (reject IP literals & spaces).
    let host_no_port = host.split(':').next().unwrap_or("");
    if host_no_port.len() < 4 || host_no_port.len() > 253 || !host_no_port.contains('.') {
        return None;
    }
    if !host_no_port
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.')
    {
        return None;
    }
    if host_no_port.starts_with('.')
        || host_no_port.starts_with('-')
        || host_no_port.contains("..")
    {
        return None;
    }
    Some(host_no_port.to_string())
}

/// Normalized verification target supporting:
/// - Bare domains (`yourdomain.com`, `ricafort.github.io`)
/// - Project GitHub/GitLab/Codeberg Pages (`ricafort.github.io/LocalPeer`)
/// - GitHub Repos or Profile READMEs (`github.com/ricafort/LocalPeer`, `github.com/ricafort`)
///
/// Why preserve exact case on `path_prefix`: GitHub Pages project URLs (`/LocalPeer`) and
/// `raw.githubusercontent.com` paths are case-sensitive, whereas DNS hostnames are case-insensitive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NormalizedVerificationTarget {
    pub host: String,
    pub path_prefix: Option<String>,
    pub display_target: String,
    pub well_known_url: String,
    pub github_raw_readme_url: Option<String>,
    pub target_kind: &'static str,
}

/// Normalize a creator-entered domain, Project Pages URL, or GitHub repo/profile URL.
pub fn normalize_verification_target(raw: &str) -> Option<NormalizedVerificationTarget> {
    let mut s = raw.trim().trim_start_matches('@').to_string();
    for prefix in ["https://", "http://", "HTTPS://", "HTTP://"] {
        if let Some(rest) = s.strip_prefix(prefix) {
            s = rest.to_string();
            break;
        }
    }
    // Strip query string / fragment and trailing slashes.
    let without_frag = s.split('#').next().unwrap_or("");
    let without_query = without_frag.split('?').next().unwrap_or("");
    let trimmed = without_query.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }

    let (raw_host, raw_path) = match trimmed.split_once('/') {
        Some((h, p)) => (h, Some(p)),
        None => (trimmed, None),
    };
    let mut host = normalize_domain_name(raw_host)?;
    if host == "www.github.com" {
        host = "github.com".to_string();
    }

    let path_prefix = if let Some(p) = raw_path {
        let mut segs = Vec::new();
        for seg in p.split('/').filter(|part| !part.is_empty()) {
            if seg == "."
                || seg == ".."
                || seg.len() > 80
                || !seg
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            {
                return None;
            }
            segs.push(seg);
        }
        if segs.len() > 4 {
            return None;
        }
        if segs.is_empty() {
            None
        } else {
            let joined = segs.join("/");
            if joined.len() > 120 {
                return None;
            }
            Some(joined)
        }
    } else {
        None
    };

    // Detect `github.com/<owner>` (profile README repo `<owner>/<owner>`) or `github.com/<owner>/<repo>`.
    let github_raw_readme_url = if host == "github.com" {
        let segs: Vec<&str> = path_prefix
            .as_deref()
            .map(|p| p.split('/').collect())
            .unwrap_or_default();
        match segs.as_slice() {
            [owner] => Some(format!(
                "https://raw.githubusercontent.com/{owner}/{owner}/HEAD/README.md"
            )),
            [owner, repo] => Some(format!(
                "https://raw.githubusercontent.com/{owner}/{repo}/HEAD/README.md"
            )),
            _ => return None,
        }
    } else {
        None
    };

    let display_target = match &path_prefix {
        Some(p) => format!("{host}/{p}"),
        None => host.clone(),
    };
    let well_known_url = format!("https://{display_target}/.well-known/localpeer.json");
    let target_kind = if github_raw_readme_url.is_some() {
        "github_readme"
    } else if path_prefix.is_some() {
        "project_pages"
    } else {
        "domain"
    };

    Some(NormalizedVerificationTarget {
        host,
        path_prefix,
        display_target,
        well_known_url,
        github_raw_readme_url,
        target_kind,
    })
}

pub(crate) fn default_privacy_unlisted() -> String {
    "unlisted".to_string()
}

pub(crate) fn normalize_optional_https_base(raw: Option<&str>) -> Option<String> {
    let s = raw?.trim().trim_end_matches('/');
    if s.is_empty() {
        return None;
    }
    if s.starts_with("https://") || s.starts_with("http://") {
        Some(s.to_string())
    } else {
        Some(format!("https://{s}"))
    }
}

pub(crate) fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// === v0.5.2 Zero-Server Safety Suite (Family PIN Mode, Composable Safety Labelers, Mute & Refusal Lists) ===

pub(crate) fn safety_policy_redacted_json(policy: &localpeer_node::LocalSafetyPolicy) -> serde_json::Value {
    let labelers: Vec<serde_json::Value> = policy
        .subscribed_labelers
        .iter()
        .map(|env| {
            serde_json::json!({
                "author": env.author.to_hex(),
                "list_name": env.payload.list_name,
                "description": env.payload.description,
                "entry_count": env.payload.entries.len(),
                "seq": env.payload.seq,
            })
        })
        .collect();
    serde_json::json!({
        "safe_mode_default": policy.safe_mode_default,
        "wot_ranking_enabled": policy.wot_ranking_enabled,
        "discover_trusted_only_default": policy.discover_trusted_only_default,
        "watch_privately": policy.watch_privately,
        "family_mode_enabled": policy.family_mode_enabled,
        "has_family_pin": policy.has_family_pin(),
        "family_allowlist": policy.family_allowlist,
        "family_hide_comments": policy.family_hide_comments,
        "family_disable_global_search": policy.family_disable_global_search,
        "muted_channels": policy.muted_channels,
        "refused_blobs": policy.refused_blobs,
        "refused_opaque_blobs": policy.refused_opaque_blobs,
        "refused_phashes": policy.refused_phashes,
        "subscribed_labelers": labelers,
    })
}

pub(crate) fn default_365() -> u64 {
    365
}

pub(crate) fn default_wot_limit() -> usize {
    12
}
