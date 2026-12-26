//! Canonical LocalPeer wire schemas (`SPEC.md` §2.4–2.6).
//!
//! Every top-level signed record implements `SignablePayload` with a distinct domain tag
//! so `SignedEnvelope<T>` guarantees canonical CBOR serialization and prevents cross-type
//! signature replay attacks.

use serde::{Deserialize, Serialize};

use crate::{
    BlobHash, ChannelId, PerceptualHash, PowStamp, ProtoError, SignablePayload, SignatureBytes,
    SigningIdentity, canonical_cbor_bytes, verify_raw,
};

/// Non-custodial payment endpoint advertised in a creator's signed `ChannelProfile`.
///
/// Zero-custody invariant: LocalPeer software never holds, routes, or taxes funds.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PaymentMethod {
    /// Direct Stripe Payment Link, Ko-fi, or PayPal URL.
    FiatLink { label: String, url: String },
    /// Serverless static Bitcoin Lightning BOLT 12 offer (`lno1...`).
    Bolt12Offer { offer: String },
    /// Static Monero (`XMR`) donation address.
    Monero { address: String },
}

/// Signed creator channel metadata synced via gossip/blobs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelProfile {
    /// Human-readable display name.
    pub display_name: String,
    /// Normalized Layer-1 handle slug (`[a-z0-9_-]{3,32}`).
    pub slug: String,
    /// Optional Layer-2 verified vanity domain (`ricafortlabs.com` or `ricafort.github.io`).
    pub vanity_domain: Option<String>,
    /// Channel biography / links in plain text or Markdown.
    pub bio: String,
    /// Optional avatar image blob.
    pub avatar_blob: Option<BlobHash>,
    /// Optional perceptual avatar hash used by Layer-3 Lookalike shield.
    pub avatar_phash: Option<PerceptualHash>,
    /// Optional channel banner image blob.
    pub banner_blob: Option<BlobHash>,
    /// Discovery topic tags (e.g., `"local-ai"`, `"gamedev"`).
    pub topics: Vec<String>,
    /// Optional creator-owned passive HTTP / Blossom fallback mirror base URLs (e.g., BYO R2).
    pub blossom_mirrors: Vec<String>,
    /// Direct non-custodial viewer-to-creator payment links/offers.
    pub payment_links: Vec<PaymentMethod>,
    /// Monotonic sequence number for Last-Write-Wins updates.
    pub seq: u64,
}

impl SignablePayload for ChannelProfile {
    const TYPE_TAG: &'static str = "channel_profile";
}

/// Supported creation formats unified under one `ChannelId`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MediaKind {
    /// Long-form horizontal VOD (4K/1440p/1080p MP4/CMAF/AV1/HEVC/H.264).
    Video,
    /// Vertical or short-form video clip.
    ShortClip,
    /// Live broadcast (transitions to VOD replay on stream end).
    LiveStream,
    /// Lossless (FLAC/WAV) or compressed (Opus/MP3/M4A) audio track or podcast.
    Audio,
    /// Native Markdown devlog/article with embedded LocalPeer media references.
    Article,
    /// Downloadable `.zip` indie game build, WASM demo, `.blend`/`.glb` 3D asset, or source archive.
    AssetBundle,
}

/// Machine-readable license attached to every creation manifest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LicenseKind {
    /// Standard copyright with no blanket redistribution license.
    AllRightsReserved,
    /// Creative Commons Attribution 4.0 International.
    CcBy4,
    /// Creative Commons Attribution-ShareAlike 4.0 International.
    CcBySa4,
    /// MIT License.
    Mit,
    /// Apache License 2.0.
    Apache2,
    /// Explicitly open for derivative remixes with automatic attribution cards.
    RemixAllowed { attribution_required: bool },
}

/// Single encoded rendition or downloadable file belonging to a `CreationManifest`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaRendition {
    /// Rendition identifier (e.g., `"1080p-av1"`, `"720p-h264"`, `"lossless-flac"`).
    pub label: String,
    /// Standard MIME type (e.g., `"video/mp4"`, `"audio/flac"`, `"application/zip"`).
    pub mime_type: String,
    /// `iroh-blobs` BLAKE3 root hash.
    pub blob: BlobHash,
    /// Exact file size in bytes (used for HTTP `206 Partial Content` range headers).
    pub byte_len: u64,
    /// Video/image width in pixels when applicable.
    pub width: Option<u32>,
    /// Video/image height in pixels when applicable.
    pub height: Option<u32>,
    /// Average bitrate in bits per second when applicable.
    pub bitrate_bps: Option<u32>,
    /// Optional SHA-256 hash enabling passive Blossom BUD-01 HTTP fallback mirrors.
    pub sha256_mirror: Option<BlobHash>,
}

/// WebVTT subtitle track attached to a creation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptionTrack {
    /// BCP-47 language tag (e.g., `"en"`, `"ja"`, `"es"`).
    pub lang: String,
    /// Human-readable label (e.g., `"English (Local Whisper)"`).
    pub label: String,
    /// BLAKE3 hash of the `.vtt` file.
    pub vtt_blob: BlobHash,
}

/// Interactive timeline chapter marker.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChapterSegment {
    /// Inclusive start timestamp in milliseconds.
    pub start_ms: u64,
    /// Exclusive end timestamp in milliseconds.
    pub end_ms: u64,
    /// Chapter heading shown on the hover scrubber.
    pub title: String,
}

/// Reference to an upstream creation used to render `"Built with @Creator"` remix cards.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreationRef {
    /// Upstream creator's permanent `ChannelId`.
    pub creator: ChannelId,
    /// Upstream creation's stable slug.
    pub slug: String,
    /// Specific BLAKE3 blob referenced.
    pub blob: BlobHash,
}

/// Canonical manifest for a published video, livestream VOD, audio track, article, or bundle.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreationManifest {
    /// Creator-scoped stable slug (allows metadata edits without breaking links or comments).
    pub slug: String,
    /// Creation media classification.
    pub kind: MediaKind,
    /// Creation title.
    pub title: String,
    /// Markdown description or full article body.
    pub description_md: String,
    /// Initial publish timestamp (Unix seconds).
    pub published_at: u64,
    /// Last metadata update timestamp (Unix seconds).
    pub updated_at: u64,
    /// Total media duration in milliseconds when applicable.
    pub duration_ms: Option<u64>,
    /// Available media renditions / asset blobs (supports multi-bitrate ladders).
    pub renditions: Vec<MediaRendition>,
    /// Optional poster/thumbnail blob.
    pub thumbnail_blob: Option<BlobHash>,
    /// Attached `.vtt` caption tracks.
    pub captions: Vec<CaptionTrack>,
    /// Timeline chapter segments.
    pub chapters: Vec<ChapterSegment>,
    /// Topic tags used for decentralized gossip discovery.
    pub tags: Vec<String>,
    /// Machine-readable copyright/remix license.
    pub license: LicenseKind,
    /// 16-byte perceptual digest for first-seen anti-freebooter provenance.
    pub provenance_phash: Option<PerceptualHash>,
    /// Optional multi-frame decoded visual perceptual hashes sampled across the video timeline
    /// (`v0.7.2+`) to catch re-encodes, crops, and spliced clean-intro evasion attacks.
    /// Omitted from canonical CBOR when empty so existing `v0.1`–`v0.7.1` signatures verify unchanged.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub frame_phashes: Vec<PerceptualHash>,
    /// Upstream creations remixed or credited by this work.
    pub remixed_from: Vec<CreationRef>,
    /// If `Some`, renditions are encrypted with `XChaCha20-Poly1305` for holders of this tier.
    pub member_tier_key_id: Option<String>,
    /// Optional YouTube video ID when mirrored via a creator's own `SyndicationTarget`.
    pub youtube_mirror_video_id: Option<String>,
}

impl SignablePayload for CreationManifest {
    const TYPE_TAG: &'static str = "creation_manifest";
}

/// Threaded Markdown comment on a creation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommentEntry {
    /// Creator of the creation being commented on.
    pub creation_author: ChannelId,
    /// Stable slug of the creation being commented on.
    pub creation_slug: String,
    /// Deterministic 32-byte comment ID (allows edits/deletes to replace the same slot).
    pub comment_id: BlobHash,
    /// Optional parent comment ID for threaded replies.
    pub parent_id: Option<BlobHash>,
    /// Comment text in Markdown (sharing external links NEVER triggers an account ban).
    pub body_md: String,
    /// Optional clickable `MM:SS` timestamp offset in milliseconds.
    pub timestamp_ref_ms: Option<u64>,
    /// Tombstone flag allowing an author to soft-delete their own comment.
    pub deleted: bool,
    /// Monotonic edit sequence number for this `comment_id`.
    pub seq: u64,
    /// Optional BLAKE3 micro-PoW stamp required when commenter is outside viewer's Web-of-Trust.
    pub pow: Option<PowStamp>,
}

impl SignablePayload for CommentEntry {
    const TYPE_TAG: &'static str = "comment_entry";
}

impl CommentEntry {
    /// Returns canonical CBOR bytes binding the comment's author, type tag, target, content, and
    /// sequence number (excluding `pow`) so a mined `PowStamp` cannot be replayed across keys.
    pub fn pow_binding_bytes(&self, author: &ChannelId) -> Result<Vec<u8>, ProtoError> {
        let mut stripped = self.clone();
        stripped.pow = None;
        canonical_cbor_bytes(&(Self::TYPE_TAG, author, stripped))
    }
}

/// Deterministic single-slot Like (`+1`), Dislike (`-1`), or Clear (`0`) per `(creation, voter)`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReactionEntry {
    /// Creator of the target creation.
    pub creation_author: ChannelId,
    /// Stable slug of the target creation.
    pub creation_slug: String,
    /// `+1` = Like, `-1` = Dislike, `0` = Cleared.
    pub vote: i8,
    /// Monotonic sequence number for toggling votes cleanly.
    pub seq: u64,
    /// Optional BLAKE3 micro-PoW stamp required for unknown keys.
    pub pow: Option<PowStamp>,
}

impl SignablePayload for ReactionEntry {
    const TYPE_TAG: &'static str = "reaction_entry";
}

impl ReactionEntry {
    /// Validates that `vote` is strictly one of `-1`, `0`, or `+1`.
    pub fn validate_vote(&self) -> Result<(), ProtoError> {
        match self.vote {
            -1..=1 => Ok(()),
            other => Err(ProtoError::InvalidReactionVote(other)),
        }
    }

    /// Returns canonical CBOR bytes binding the voter's `author` key, type tag, target, vote, and
    /// sequence number (excluding `pow`) so one mined `PowStamp` cannot be replayed across Sybil keys.
    pub fn pow_binding_bytes(&self, author: &ChannelId) -> Result<Vec<u8>, ProtoError> {
        self.validate_vote()?;
        let mut stripped = self.clone();
        stripped.pow = None;
        canonical_cbor_bytes(&(Self::TYPE_TAG, author, stripped))
    }
}

/// Cryptographically signed per-channel public subscription receipt (LWW toggle).
///
/// Why per-channel scoped instead of a global follow-list dossier:
/// Sending a signed receipt strictly to `creator`'s sync stream lets creators and viewers see
/// unfakeable, BLAKE3 Micro-PoW-protected subscriber counts without exposing a global public
/// dossier of every channel a viewer follows. Privacy-sensitive viewers may still subscribe
/// locally without emitting a `SubscribeEntry`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubscribeEntry {
    /// Target creator's permanent `ChannelId`.
    pub creator: ChannelId,
    /// `true` = Subscribed, `false` = Unsubscribed.
    pub active: bool,
    /// Monotonic sequence number for clean subscribe/unsubscribe toggling.
    pub seq: u64,
    /// Optional BLAKE3 micro-PoW stamp required to deter fake-follower Sybil farms.
    pub pow: Option<PowStamp>,
}

impl SignablePayload for SubscribeEntry {
    const TYPE_TAG: &'static str = "subscribe_entry";
}

impl SubscribeEntry {
    /// Returns canonical CBOR bytes binding the subscriber's `author` key, type tag, target creator,
    /// and sequence number (excluding `pow`) so Sybil bot farms cannot reuse one mined `PowStamp`.
    pub fn pow_binding_bytes(&self, author: &ChannelId) -> Result<Vec<u8>, ProtoError> {
        let mut stripped = self.clone();
        stripped.pow = None;
        canonical_cbor_bytes(&(Self::TYPE_TAG, author, stripped))
    }
}

/// Thread-scoped "living-room" moderation list signed ONLY by the creation's own author.
///
/// Non-ban invariant:
/// Hiding a comment here ONLY affects the default view of THIS creation thread and is
/// architecturally incapable of banning or penalizing the commenter's own channel.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadModerationList {
    /// Creation slug owned by the signing author.
    pub creation_slug: String,
    /// Optional comment pinned to the top of the thread.
    pub pinned_comment: Option<BlobHash>,
    /// Comments hearted by the creator.
    pub hearted_comments: Vec<BlobHash>,
    /// Comments tucked out of default view (viewers retain a local toggle to inspect them).
    pub hidden_comments: Vec<BlobHash>,
    /// Monotonic sequence number.
    pub seq: u64,
}

impl SignablePayload for ThreadModerationList {
    const TYPE_TAG: &'static str = "thread_moderation_list";
}

/// Client-side advisory moderation label emitted by local AI or opt-in Web-of-Trust labelers.
/// Never deletes blobs or bans channels; viewers toggle label filters locally.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdvisoryLabel {
    /// Target creation or comment hash.
    pub target_hash: BlobHash,
    /// Machine-readable label (e.g., `"spam-link"`, `"nsfw"`, `"ai-slop"`).
    pub label: String,
    /// Confidence in basis points (`0..=10000`).
    pub confidence_bps: u16,
}

impl SignablePayload for AdvisoryLabel {
    const TYPE_TAG: &'static str = "advisory_label";
}

/// Category carried by an opt-in community `SafetyLabelList` entry.
///
/// Why strictly advisory/local:
/// Community labelers NEVER ban accounts globally; viewers choose which labeler public keys
/// to subscribe to, and each viewer's device decides whether to blur, hide, or refuse co-seeding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SafetyLabelKind {
    /// Adult / explicit content (blurred by default when Safe Mode is enabled).
    Nsfw,
    /// Phishing links, malware payloads, or financial scam channels.
    ScamPhishing,
    /// Channel posing as another creator or brand without domain verification.
    Impersonator,
    /// Automated spam or synthetic slop flood.
    Spam,
    /// Client-side refusal entry (e.g., illegal content hashes a viewer refuses to view or co-seed).
    RefusedContent,
}

impl SafetyLabelKind {
    /// Canonical lowercase wire/UI slug for this safety label category.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Nsfw => "nsfw",
            Self::ScamPhishing => "scam_phishing",
            Self::Impersonator => "impersonator",
            Self::Spam => "spam",
            Self::RefusedContent => "refused_content",
        }
    }

    /// Parses common human/CLI aliases into a `SafetyLabelKind`.
    pub fn parse_loose(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "nsfw" | "adult" | "explicit" => Some(Self::Nsfw),
            "scam" | "phishing" | "scam_phishing" | "malware" => Some(Self::ScamPhishing),
            "impersonator" | "impersonation" | "fake" => Some(Self::Impersonator),
            "spam" | "slop" => Some(Self::Spam),
            "refused" | "refused_content" | "illegal" | "refuse" => Some(Self::RefusedContent),
            _ => None,
        }
    }
}

/// Target identified by a composable `SafetyLabelEntry`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum SafetyLabelTarget {
    /// Advisory label attached to a specific `ChannelId`.
    Channel(ChannelId),
    /// Advisory label or refusal attached to an exact `BLAKE3` media blob hash.
    Blob(BlobHash),
    /// Advisory label or refusal attached to a perceptual media hash (`pHash`).
    PerceptualHash(PerceptualHash),
    /// IPFS `BadBits`-style double-hashed `BlobHash` (`opaque_deny_hash_blob`) so illegal-content
    /// refusal feeds can never be scraped or reversed into a directory of prohibited hashes.
    OpaqueBlob(BlobHash),
    /// IPFS `BadBits`-style double-hashed `ChannelId` (`opaque_deny_hash_channel`).
    OpaqueChannel(BlobHash),
    /// IPFS `BadBits`-style double-hashed exact `PerceptualHash` (`opaque_deny_hash_phash`).
    OpaquePerceptualHash(BlobHash),
}

/// Single signed entry inside a community-curated `SafetyLabelList`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SafetyLabelEntry {
    /// Target channel, BLAKE3 blob hash, or perceptual hash.
    pub target: SafetyLabelTarget,
    /// Advisory category (NSFW, scam/phishing, impersonator, spam, or refused content).
    pub kind: SafetyLabelKind,
    /// Human-readable transparency note explaining why this labeler applied the tag.
    pub reason: String,
}

/// Opt-in, Ed25519-signed composable safety label feed published by any community steward,
/// parent group, or security researcher (`VISION_AND_PRD.md` Zero-Server Safety Suite).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SafetyLabelList {
    /// Human-readable name of the labeler pack (e.g., `"Open Family Safe Pack"`).
    pub list_name: String,
    /// Short description of this labeler's policy and scope.
    pub description: String,
    /// Signed label entries evaluated strictly on the subscribing viewer's own device.
    pub entries: Vec<SafetyLabelEntry>,
    /// Monotonic sequence number for list updates.
    pub seq: u64,
}

impl SignablePayload for SafetyLabelList {
    const TYPE_TAG: &'static str = "safety_label_list";
}

/// Permission scope granted to a secondary device sub-key without exposing the root `LP1-...` key.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceSubKeyRole {
    /// Secondary phone/tablet/laptop viewer syncing subscriptions, playlists, passes & history.
    ViewerSync,
    /// Always-on headless mini-PC/NAS seedbox co-seeding the creator's public vault.
    SeedboxMirror,
}

impl DeviceSubKeyRole {
    /// Canonical lowercase role slug.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ViewerSync => "viewer_sync",
            Self::SeedboxMirror => "seedbox_mirror",
        }
    }

    /// Parses CLI/UI aliases into a `DeviceSubKeyRole`.
    pub fn parse_loose(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "viewer" | "viewer_sync" | "sync" => Some(Self::ViewerSync),
            "seedbox" | "seedbox_mirror" | "mirror" => Some(Self::SeedboxMirror),
            _ => None,
        }
    }
}

/// Cryptographically signed delegation authorizing a revocable secondary device sub-key.
///
/// Why revocable sub-keys beat copying the root seed:
/// If a phone or laptop is lost or stolen, the owner signs a higher-`seq` `DeviceSubKeyGrant`
/// with `revoked: true`—revoking that device cleanly without ever rotating their root `ChannelId`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceSubKeyGrant {
    /// Owner's permanent root `ChannelId` (must match `SignedEnvelope.author`).
    pub root_channel: ChannelId,
    /// Secondary device's own Ed25519 public key (`ChannelId`).
    pub device_key: ChannelId,
    /// Human-friendly label (e.g., `"Living Room Tablet"`, `"Garage Seedbox"`).
    pub device_name: String,
    /// Scoped permission role for this secondary device.
    pub role: DeviceSubKeyRole,
    /// Unix timestamp (seconds) when this grant was issued.
    pub issued_at: u64,
    /// Unix timestamp (seconds) when this grant expires automatically.
    pub expires_at: u64,
    /// True if the root owner has permanently revoked this device sub-key.
    pub revoked: bool,
    /// Monotonic sequence number (higher `seq` supersedes older grants for the same `device_key`).
    pub seq: u64,
}

impl SignablePayload for DeviceSubKeyGrant {
    const TYPE_TAG: &'static str = "device_subkey_grant";
}

/// Human-curated web or protocol link endorsement signed by an Ed25519 channel (`v0.6.0`).
///
/// Why human-signed links replace residential web crawlers:
/// Viewers rank results strictly by their own 1-hop / 2-hop Ed25519 Web-of-Trust follow graph,
/// eliminating residential IP WAF bans and permissionless DHT SEO spam.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CuratedLinkEntry {
    /// Deterministic `BLAKE3(canonical_url)` identifier.
    pub link_id: BlobHash,
    /// Canonical `https://` or `http://` destination URL.
    pub url: String,
    /// Human-readable page/resource title (max 200 chars).
    pub title: String,
    /// Short human commentary or excerpt explaining why this link is worth reading (max 500 chars).
    pub snippet: String,
    /// Topic tags for filtering & full-text matching (e.g. `["rust", "local-ai", "docs"]`).
    pub tags: Vec<String>,
    /// `true` = active endorsement; `false` = soft retraction by the signing author.
    pub endorsed: bool,
    /// Monotonic sequence number for updates or retractions.
    pub seq: u64,
}

impl SignablePayload for CuratedLinkEntry {
    const TYPE_TAG: &'static str = "curated_link";
}

/// Signed manifest for a swarm-seeded, offline read-only `tantivy` Knowledge Pack (`v0.6.0`).
///
/// Communities package high-signal public corpora (`docs.rs`, Wikipedia subsets, Arch Wiki,
/// indie engineering guides) as BLAKE3-addressed `.zip` `tantivy` index shards distributed over
/// `iroh-blobs` so viewers query them in `< 10 ms` completely offline.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchPackManifest {
    /// Stable pack slug (e.g. `"rust-docs-2026-12"`).
    pub pack_slug: String,
    /// Human-readable pack title (e.g. `"Rust & Iroh Offline Engineering Docs"`).
    pub title: String,
    /// Short overview of what corpus this pack indexes.
    pub description: String,
    /// Discovery topic tags (e.g. `["rust", "p2p", "docs"]`).
    pub topics: Vec<String>,
    /// Total indexed documents inside the read-only `tantivy` shard.
    pub doc_count: u64,
    /// Exact `BLAKE3` hash of the compressed `.zip` `tantivy` segment archive in `iroh-blobs`.
    pub archive_blob: BlobHash,
    /// Exact byte size of `archive_blob`.
    pub byte_len: u64,
    /// Unix publish timestamp (seconds).
    pub published_at: u64,
    /// Open source / open content license of the indexed corpus (e.g. `"CC-BY-SA-4.0"`).
    pub source_license: String,
}

impl SignablePayload for SearchPackManifest {
    const TYPE_TAG: &'static str = "search_pack";
}

/// Privacy-preserving, unlinkable swarm playback receipt (`SPEC.md` §2.5, `v0.6.1`).
///
/// Signed by a per-video derived ephemeral Ed25519 key (`derive_unlinkable_view_identity`) so
/// repeat plays deduplicate to 1 unique view without ever revealing the viewer's real `ChannelId`
/// or allowing cross-video viewing history correlation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewReceipt {
    /// Channel that published the watched creation.
    pub creation_author: ChannelId,
    /// Stable creation slug that was watched.
    pub creation_slug: String,
    /// Optional month bucket (`YYYYMM`) or `0` for lifetime-unique deduplication.
    pub epoch_bucket: u32,
    /// Active playback seconds reached before emitting (`>= 30s`, or `>= 50%` for short clips).
    pub watch_secs: u32,
    /// Anti-Sybil BLAKE3 micro-PoW stamp (`16-bit` default).
    pub pow: Option<PowStamp>,
}

impl SignablePayload for ViewReceipt {
    const TYPE_TAG: &'static str = "view_receipt";
}

impl ViewReceipt {
    /// Canonical CBOR bytes (with `pow = None`) bound to this receipt's BLAKE3 micro-PoW stamp.
    pub fn pow_binding_bytes(&self, signer_pubkey: &ChannelId) -> Result<Vec<u8>, ProtoError> {
        #[derive(Serialize)]
        struct ViewPowBinding<'a> {
            signer: &'a ChannelId,
            creation_author: &'a ChannelId,
            creation_slug: &'a str,
            epoch_bucket: u32,
            watch_secs: u32,
        }
        canonical_cbor_bytes(&ViewPowBinding {
            signer: signer_pubkey,
            creation_author: &self.creation_author,
            creation_slug: &self.creation_slug,
            epoch_bucket: self.epoch_bucket,
            watch_secs: self.watch_secs,
        })
    }
}

/// Scope targeted by a dynamic, hot-swappable `SponsorSlotManifest`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SponsorTarget {
    /// Applies dynamically across the creator's entire back catalog (`["*"]`).
    AllCatalog,
    /// Applies strictly to the listed creation slugs.
    Slugs(Vec<String>),
}

/// Hot-swappable dynamic sponsor clip & CPA card synced without re-encoding master videos.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SponsorSlotManifest {
    /// Unique campaign identifier.
    pub campaign_id: String,
    /// Which creations receive this sponsor slot.
    pub target: SponsorTarget,
    /// Sponsor brand name shown transparently to the viewer.
    pub sponsor_name: String,
    /// Optional short sponsor video/audio clip (`iroh-blobs` hash).
    pub clip_blob: Option<BlobHash>,
    /// Preferred chapter index at which to insert the sponsor spot.
    pub insert_at_chapter_index: Option<u32>,
    /// Fallback millisecond timestamp if no chapter index matches.
    pub insert_at_ms: Option<u64>,
    /// Call-to-action card headline.
    pub cta_title: String,
    /// Call-to-action destination URL.
    pub cta_url: String,
    /// Optional viewer promo/discount code for conversion-based (CPA) payouts.
    pub promo_code: Option<String>,
    /// Inclusive campaign start timestamp (Unix seconds).
    pub active_from: u64,
    /// Exclusive campaign expiry timestamp (Unix seconds); stops rendering automatically.
    pub expires_at: u64,
    /// Monotonic sequence number for instant campaign swaps.
    pub seq: u64,
}

impl SignablePayload for SponsorSlotManifest {
    const TYPE_TAG: &'static str = "sponsor_slot_manifest";
}

impl SponsorSlotManifest {
    /// Returns `true` when this sponsor slot applies to `creation_slug` at `now_unix`.
    pub fn matches_creation(&self, creation_slug: &str, now_unix: u64) -> bool {
        if now_unix < self.active_from || now_unix >= self.expires_at {
            return false;
        }
        match &self.target {
            SponsorTarget::AllCatalog => true,
            SponsorTarget::Slugs(slugs) => slugs.iter().any(|s| s == creation_slug),
        }
    }
}

/// Unspoofable SuperChat / paid boost verified by the creator's 24/7 node.
///
/// Security invariant:
/// Players and local OBS Browser Source alerts (`/obs-alerts`) MUST reject any `SignedBoost`
/// whose `creator_countersig` fails `verify_countersig()` against `creation_author`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedBoost {
    /// Creator receiving the tip and countersigning the receipt.
    pub creation_author: ChannelId,
    /// Target creation or live stream slug.
    pub creation_slug: String,
    /// Viewer/supporter public key.
    pub sender: ChannelId,
    /// Highlighted chat message.
    pub message: String,
    /// Human-readable display amount (e.g., `"5.00 USD"`, `"5000 sats"`).
    pub display_amount: String,
    /// Payment rail identifier (`"bolt12"`, `"stripe"`, `"kofi"`).
    pub payment_rail: String,
    /// Hash of the underlying payment preimage or webhook event ID (never exposes raw secrets).
    pub receipt_hash: BlobHash,
    /// Unix timestamp (seconds) when the creator node verified payment.
    pub verified_at: u64,
    /// Ed25519 signature by `creation_author` proving the payment actually settled.
    pub creator_countersig: SignatureBytes,
}

#[derive(Serialize)]
struct SignedBoostBody<'a> {
    creation_author: &'a ChannelId,
    creation_slug: &'a str,
    sender: &'a ChannelId,
    message: &'a str,
    display_amount: &'a str,
    payment_rail: &'a str,
    receipt_hash: &'a BlobHash,
    verified_at: u64,
}

impl SignedBoost {
    const BOOST_DOMAIN: &'static [u8] = b"localpeer/v1/signed_boost\0";

    /// Construct and countersign a `SignedBoost` using the creator's `SigningIdentity`.
    #[allow(clippy::too_many_arguments)]
    pub fn issue(
        creator_identity: &SigningIdentity,
        creation_slug: String,
        sender: ChannelId,
        message: String,
        display_amount: String,
        payment_rail: String,
        receipt_hash: BlobHash,
        verified_at: u64,
    ) -> Result<Self, ProtoError> {
        let creation_author = creator_identity.channel_id();
        let signing_input = Self::build_countersig_input(
            &creation_author,
            &creation_slug,
            &sender,
            &message,
            &display_amount,
            &payment_rail,
            &receipt_hash,
            verified_at,
        )?;
        let creator_countersig = creator_identity.sign_raw(&signing_input);
        Ok(Self {
            creation_author,
            creation_slug,
            sender,
            message,
            display_amount,
            payment_rail,
            receipt_hash,
            verified_at,
            creator_countersig,
        })
    }

    /// Strictly verifies `creator_countersig` against `self.creation_author`.
    pub fn verify_countersig(&self) -> Result<(), ProtoError> {
        let signing_input = Self::build_countersig_input(
            &self.creation_author,
            &self.creation_slug,
            &self.sender,
            &self.message,
            &self.display_amount,
            &self.payment_rail,
            &self.receipt_hash,
            self.verified_at,
        )?;
        verify_raw(&self.creation_author, &signing_input, &self.creator_countersig)
    }

    #[allow(clippy::too_many_arguments)]
    fn build_countersig_input(
        creation_author: &ChannelId,
        creation_slug: &str,
        sender: &ChannelId,
        message: &str,
        display_amount: &str,
        payment_rail: &str,
        receipt_hash: &BlobHash,
        verified_at: u64,
    ) -> Result<Vec<u8>, ProtoError> {
        let body = SignedBoostBody {
            creation_author,
            creation_slug,
            sender,
            message,
            display_amount,
            payment_rail,
            receipt_hash,
            verified_at,
        };
        let cbor = canonical_cbor_bytes(&body)?;
        let mut out = Vec::with_capacity(Self::BOOST_DOMAIN.len() + cbor.len());
        out.extend_from_slice(Self::BOOST_DOMAIN);
        out.extend_from_slice(&cbor);
        Ok(out)
    }
}

/// Time-bound paid membership pass signed by a creator to unlock encrypted member blobs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MembershipPass {
    /// Creator issuing the membership tier.
    pub creator: ChannelId,
    /// Supporter receiving decryption rights and a verified member badge.
    pub member: ChannelId,
    /// Creator-defined tier identifier (e.g., `"supporter-tier-1"`).
    pub tier_id: String,
    /// Pass expiration timestamp (Unix seconds).
    pub valid_until: u64,
    /// `XChaCha20-Poly1305` tier content key sealed to the member's X25519 key.
    pub encrypted_tier_key: Vec<u8>,
}

impl SignablePayload for MembershipPass {
    const TYPE_TAG: &'static str = "membership_pass";
}

impl MembershipPass {
    /// Returns `true` if this pass is valid at `now_unix`.
    pub fn is_active_at(&self, now_unix: u64) -> bool {
        now_unix < self.valid_until
    }
}

/// Signed peer-to-peer copyright dispute delivered directly to a creator's Studio Inbox.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisputeNotice {
    /// Specific BLAKE3 blob hash in dispute.
    pub target_blob: BlobHash,
    /// Creation slug containing the disputed blob.
    pub target_slug: String,
    /// Claimant's legal or creator name.
    pub claimant_name: String,
    /// Direct contact URI (email or handle) for human resolution.
    pub claimant_contact: String,
    /// Summary of the copyright claim.
    pub claim_summary: String,
    /// Optional URL or manifest proof supporting first-seen ownership.
    pub evidence_url: Option<String>,
    /// Target creator `ChannelId` addressed by this notice (`v0.8.0+`, omitted when `None` for wire compat).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_creator: Option<ChannelId>,
    /// Anti-spam BLAKE3 micro-PoW stamp for unknown remote claimants (`v0.8.0+`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pow: Option<PowStamp>,
}

impl SignablePayload for DisputeNotice {
    const TYPE_TAG: &'static str = "dispute_notice";
}

impl DisputeNotice {
    /// Canonical domain-separated bytes bound by `pow`, committing to `author` and `target_creator`
    /// so a mined stamp cannot be replayed across different signer keys or target creators.
    pub fn pow_binding_bytes(&self, author: &ChannelId) -> Result<Vec<u8>, ProtoError> {
        #[derive(Serialize)]
        struct DisputePowBinding<'a> {
            domain: &'static [u8],
            author: &'a ChannelId,
            target_creator: Option<&'a ChannelId>,
            target_blob: &'a BlobHash,
            target_slug: &'a str,
            claimant_name: &'a str,
            claimant_contact: &'a str,
            claim_summary: &'a str,
            evidence_url: Option<&'a str>,
        }
        canonical_cbor_bytes(&DisputePowBinding {
            domain: b"localpeer/pow/dispute_notice/v1",
            author,
            target_creator: self.target_creator.as_ref(),
            target_blob: &self.target_blob,
            target_slug: &self.target_slug,
            claimant_name: &self.claimant_name,
            claimant_contact: &self.claimant_contact,
            claim_summary: &self.claim_summary,
            evidence_url: self.evidence_url.as_deref(),
        })
    }
}

/// Signed announcement for a rolling 2-second CMAF/fMP4 live stream segment (`ChunkedBlobLive`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveSegmentAnnouncement {
    /// Stable slug of the active live stream.
    pub stream_slug: String,
    /// Monotonically increasing segment sequence index (`0, 1, 2, ...`).
    pub segment_seq: u64,
    /// `iroh-blobs` BLAKE3 hash of the encoded CMAF segment.
    pub segment_blob: BlobHash,
    /// Segment duration in milliseconds (nominally `2000`).
    pub duration_ms: u32,
    /// True if this segment is the final segment before VOD archival.
    pub is_final: bool,
}

impl SignablePayload for LiveSegmentAnnouncement {
    const TYPE_TAG: &'static str = "live_segment_announcement";
}

/// Signed cryptographic "Lifeboat Claim" binding a legacy YouTube `UC...` Channel ID
/// to a permanent `ChannelId` over deterministic Mainline DHT keys.
///
/// Why this survives a YouTube ban:
/// Even after YouTube deletes a channel page (404), subscribers' Takeout `subscriptions.csv`,
/// FreeTube `.db`, and NewPipe `.json` exports retain the `UC...` ID, allowing automatic
/// channel recovery when verified via Tier 1 (pre-ban bio witness) or Tier 2 (verified
/// `@domain` + original `pHash` proof) while blocking Tier-3 hijackers from auto-redirecting.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LifeboatClaim {
    /// Permanent legacy YouTube Channel ID (e.g., `"UC29czJJhZSwKqMWJceoVOiA"`).
    pub youtube_channel_id: String,
    /// Optional Layer-2 verified vanity domain (`"ricafort.github.io"`) for Tier-2 post-ban proof.
    pub verified_vanity_domain: Option<String>,
    /// Monotonic sequence number for claim updates.
    pub seq: u64,
}

impl SignablePayload for LifeboatClaim {
    const TYPE_TAG: &'static str = "lifeboat_claim";
}

/// Per-channel viewer routing preference when a creator exists on both YouTube and LocalPeer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChannelRoutingMode {
    /// Default: stream native LocalPeer P2P whenever mirrored; fall back to public RSS for older videos.
    #[default]
    PreferLocalPeer,
    /// Watch via YouTube normally; auto-switch to LocalPeer on block, takedown, age-gate, or ban.
    FailoverOnly,
    /// Quietly co-seed newest LocalPeer releases in the background regardless of player used.
    VaultCoSeed,
}

/// Client-side anti-hijack verification tier for a `LifeboatClaim` discovered over the DHT.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LifeboatVerificationTier {
    /// Pre-ban witness cached while the YouTube bio listed the creator's LocalPeer handle -> silent auto-redirect.
    Tier1PreBanWitness,
    /// Post-ban verified `@domain` / GitHub proof + original master `pHash` match -> auto-redirect with Verified Recovery badge.
    Tier2PostBanDomainAndArchiveProof,
    /// Unverified DHT claim -> block automatic redirect and show a manual warning banner.
    Tier3Unverified,
}

impl LifeboatVerificationTier {
    /// Returns `true` ONLY when automatic traffic redirection is cryptographically safe.
    pub const fn allows_auto_redirect(self) -> bool {
        matches!(
            self,
            Self::Tier1PreBanWitness | Self::Tier2PostBanDomainAndArchiveProof
        )
    }
}

/// Single platform binary entry inside a signed `ReleaseManifest` for dual-rail updates.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseArtifact {
    /// Target triple (e.g., `"x86_64-pc-windows-msvc"`, `"aarch64-apple-darwin"`, `"x86_64-unknown-linux-gnu"`, `"aarch64-linux-android"`).
    pub target_triple: String,
    /// Filename (Obtainium-compatible for Android `.apk`, Tauri updater compatible for desktop).
    pub filename: String,
    /// Exact BLAKE3 hash shared by both GitHub Releases HTTP download and P2P `iroh-blobs` seeding.
    pub blob_hash: BlobHash,
    /// Exact artifact byte length.
    pub byte_len: u64,
    /// Optional GitHub Releases HTTPS mirror URL (peer `iroh-blobs` remains valid if GitHub is offline).
    pub https_mirror_url: Option<String>,
}

/// Offline Ed25519-signed release manifest powering LocalPeer's dual-rail updater (`VISION_AND_PRD.md` §4.2).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseManifest {
    /// Semantic version string (e.g., `"0.1.0"`).
    pub version: String,
    /// Release notes in Markdown.
    pub notes_md: String,
    /// Unix publish timestamp (seconds).
    pub published_at: u64,
    /// Platform-specific binary artifacts verified by `blob_hash`.
    pub artifacts: Vec<ReleaseArtifact>,
}

impl SignablePayload for ReleaseManifest {
    const TYPE_TAG: &'static str = "release_manifest";
}
