//! Non-exclusive YouTube backup, migration, and companion bridges for `LocalPeer`.
//!
//! STRICT GOOGLE / YOUTUBE QUARANTINE:
//! This crate NEVER embeds Google OAuth client secrets, NEVER requires a live Google
//! account login, and NEVER calls authenticated `googleapis.com` endpoints in tests or
//! dev defaults. All syndication and simulcast tests run 100% offline against
//! `crates/mock-youtube` and local `127.0.0.1` servers.

pub mod mirror_upload;
pub mod nostr_blossom;
pub mod rss;
pub mod social_announce;
pub mod subscriptions;
pub mod syndication;
pub mod takeout;

use std::future::Future;
use std::path::Path;

use localpeer_proto::ChannelId;
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use mirror_upload::{
    MirrorUploadConfig, MirrorUploadMode, MirrorUploadReceipt, MirrorUploader, sign_aws_v4,
    utc_amz_timestamps,
};
pub use nostr_blossom::{
    BlossomMirrorClient, Nip71EventTemplate, build_nip71_video_event, sha256_hex,
};
pub use social_announce::{
    MastodonAnnouncer, SocialAnnounceConfig, SocialAnnounceReceipt, SocialShareIntents,
    build_announcement_text, build_share_intents,
};

pub use rss::{UnauthenticatedAtomPoller, parse_atom_xml};
pub use subscriptions::{
    UniversalSubscriptionImporter, extract_lifeboat_handle, parse_freetube_ndjson,
    parse_newpipe_json, parse_opml, parse_takeout_csv,
};
pub use syndication::ResumableUploadClient;
pub use takeout::ZipTakeoutImporter;

/// External subscription entry imported from Google Takeout CSV, FreeTube, NewPipe, or OPML.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportedSubscription {
    /// Upstream channel identifier (e.g., YouTube `UC...` ID or feed URL).
    pub external_channel_id: String,
    /// Human-readable channel name.
    pub title: String,
    /// Public unauthenticated Atom/RSS feed URL when available.
    pub feed_url: Option<String>,
    /// Verified LocalPeer `ChannelId` if a cryptographic "Lifeboat Link" was resolved.
    pub linked_localpeer_channel: Option<ChannelId>,
}

/// Summary returned after importing a local Google Takeout `.zip` archive.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TakeoutImportReport {
    /// Number of video files discovered and prepared for local P2P seeding.
    pub videos_imported: usize,
    /// Number of playlists parsed from `playlists/*.json`.
    pub playlists_imported: usize,
    /// Number of subscriptions parsed from `subscriptions/subscriptions.csv`.
    pub subscriptions_imported: usize,
}

/// Metadata passed to a creator-configured external `SyndicationTarget` during dual-publish.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SyndicationRequest {
    /// Video title.
    pub title: String,
    /// Video description.
    pub description: String,
    /// Topic tags.
    pub tags: Vec<String>,
    /// MIME type of the media file (e.g., `"video/mp4"`).
    pub mime_type: String,
    /// Visibility hint (`"public"`, `"unlisted"`, `"private"`).
    pub privacy_status: String,
}

/// Result returned after uploading a local render to an external `SyndicationTarget`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SyndicationReceipt {
    /// Target identifier (e.g., `"mock-youtube"` or `"youtube-v3"`).
    pub target_name: String,
    /// Remote video ID returned by the target endpoint.
    pub remote_id: String,
    /// Remote upload status string (e.g., `"uploaded"`).
    pub status: String,
}

/// Item parsed from an unauthenticated public Atom XML channel feed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AtomFeedItem {
    /// External video identifier.
    pub video_id: String,
    /// External channel identifier.
    pub channel_id: String,
    /// Video title.
    pub title: String,
    /// Public watch URL.
    pub watch_url: String,
    /// RFC 3339 publish timestamp string.
    pub published_rfc3339: String,
}

/// Errors returned by offline importers, RSS parsers, or syndication bridges.
#[derive(Debug, Error)]
pub enum BridgeError {
    /// Archive or import file is malformed.
    #[error("invalid import format: {0}")]
    InvalidFormat(String),

    /// Network/HTTP error when communicating with a configured local or public endpoint.
    #[error("http error: {0}")]
    Http(String),

    /// Filesystem I/O error.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// Parses a local Google Takeout `.zip` (`Takeout/YouTube and YouTube Music/...`) offline.
pub trait TakeoutImporter: Send + Sync {
    /// Extract metadata, videos, playlists, and subscriptions from `zip_path` into `output_dir`.
    fn import_takeout_zip(
        &self,
        zip_path: &Path,
        output_dir: &Path,
    ) -> impl Future<Output = Result<TakeoutImportReport, BridgeError>> + Send;
}

/// Parses viewer subscription backups from CSV, FreeTube, NewPipe, or OPML files.
pub trait SubscriptionImporter: Send + Sync {
    /// Parse subscriptions from raw file bytes without making any network requests.
    fn import_subscriptions(&self, data: &[u8]) -> Result<Vec<ImportedSubscription>, BridgeError>;
}

/// Polls public unauthenticated Atom XML feeds (zero cookies, zero Google login).
pub trait RssPoller: Send + Sync {
    /// Fetch and parse a public Atom XML feed URL (pointed at `mock-youtube` in tests).
    fn poll_atom_feed(
        &self,
        feed_url: &str,
    ) -> impl Future<Output = Result<Vec<AtomFeedItem>, BridgeError>> + Send;
}

/// Optional dual-publish destination configured strictly with creator-supplied credentials.
///
/// Why a trait:
/// Allows single-folder dual publishing to be verified 100% offline against
/// `crates/mock-youtube` (`http://127.0.0.1:<port>`) without ever touching `googleapis.com`.
pub trait SyndicationTarget: Send + Sync {
    /// Upload a local media file using resumable HTTP semantics and return a receipt.
    fn upload_resumable(
        &self,
        media_path: &Path,
        req: &SyndicationRequest,
    ) -> impl Future<Output = Result<SyndicationReceipt, BridgeError>> + Send;
}

// TODO(M2): Implement `ZipTakeoutImporter`, `CsvNewPipeFreeTubeOpmlImporter`,
// `UnauthenticatedAtomPoller`, and `ResumableUploadClient` tested against `mock-youtube`.
// TODO(M4): Add local RTMP-to-P2P single-encode simulcast splitter (`127.0.0.1:19350`) and
// optional Nostr NIP-71 + Blossom BUD-01/04 exporter.
