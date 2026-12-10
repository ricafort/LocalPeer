//! Pure Rust, `wasm32`-compatible protocol schemas, cryptography, micro-PoW, and
//! handle resolution primitives for `LocalPeer`.
//!
//! Why this crate has zero networking, OS, or filesystem dependencies:
//! Every binary (`localpeerd`, `localpeer-app`, and future browser WASM players) MUST
//! compute byte-identical canonical CBOR encodings, Ed25519 signatures, BLAKE3 PoW
//! stamps, and `@slug#tag` handles across Windows, macOS, Linux, Android, and WASM.

pub mod bytes;
pub mod device_sync;
pub mod envelope;
pub mod handle;
pub mod identity;
pub mod pow;
pub mod recovery;
pub mod safety;
pub mod schema;
pub mod views;
pub mod wot_search;

use thiserror::Error;

/// Current canonical wire protocol version.
pub const PROTOCOL_VERSION: u16 = 1;

/// Errors returned by `localpeer-proto` parsing, canonicalization, or verification.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ProtoError {
    /// Unsupported envelope version.
    #[error("unsupported protocol version: {0}")]
    UnsupportedVersion(u16),

    /// Public key bytes do not represent a valid compressed Ed25519 point.
    #[error("invalid Ed25519 public key")]
    InvalidPublicKey,

    /// Ed25519 signature verification failed (tampered payload, wrong signer, or cross-type replay).
    #[error("invalid Ed25519 signature")]
    InvalidSignature,

    /// Canonical CBOR serialization or deserialization failed.
    #[error("canonical CBOR codec error: {0}")]
    CborCodec(String),

    /// Hex string had invalid length or non-hex characters.
    #[error("invalid hex encoding: {0}")]
    InvalidHex(String),

    /// Channel handle or slug violated format constraints.
    #[error("invalid handle format: {0}")]
    InvalidHandle(String),

    /// DNS TXT vanity verification record was malformed.
    #[error("invalid vanity DNS TXT record: {0}")]
    InvalidVanityRecord(String),

    /// BLAKE3 micro-PoW stamp was missing or below the required difficulty threshold.
    #[error("proof-of-work failed: required >= {required} leading zero bits, got {actual}")]
    InvalidPow {
        /// Minimum leading-zero bit count demanded by the verifier.
        required: u8,
        /// Actual leading-zero bit count produced by the stamp.
        actual: u8,
    },

    /// Requested PoW difficulty exceeded the 255-bit BLAKE3 output width or search bound.
    #[error("invalid proof-of-work difficulty: {0}")]
    InvalidPowDifficulty(u8),

    /// Reaction vote must be `-1` (dislike), `0` (clear), or `+1` (like).
    #[error("invalid reaction vote value: {0} (expected -1, 0, or 1)")]
    InvalidReactionVote(i8),
}

pub use bytes::{BlobHash, ChannelId, PerceptualHash, SignatureBytes};
pub use device_sync::{
    compute_pairing_sas_digits, derive_sync_bundle_key, is_device_grant_active,
};
pub use envelope::{SignablePayload, SignedEnvelope, canonical_cbor_bytes};
pub use handle::{
    LookalikeAssessment, LookalikeInput, ParsedHandle, VanityDomainProof, assess_lookalike,
    derive_tag, format_dns_txt_record, format_handle, normalize_slug, parse_dns_txt_record,
    parse_handle, verify_handle_matches,
};
pub use identity::{SigningIdentity, verify_raw};
pub use pow::{PowStamp, compute_pow, leading_zero_bits, pow_digest, verify_pow};
pub use recovery::{decode_recovery_key, derive_identity_from_passphrase, encode_recovery_key};
pub use safety::{
    SafetyHotlineInfo, WotScoreInput, ZeroCustodyEvidenceReceipt, class1a_deterrence_helplines,
    compute_wot_discover_score, hash_family_pin, is_channel_owner_comment,
    is_prohibited_class1a_search_query, official_illegal_content_hotlines, opaque_deny_hash_blob,
    opaque_deny_hash_channel, opaque_deny_hash_phash, verify_family_pin,
};
pub use schema::{
    AdvisoryLabel, CaptionTrack, ChannelProfile, ChannelRoutingMode, ChapterSegment, CommentEntry,
    CreationManifest, CreationRef, CuratedLinkEntry, DeviceSubKeyGrant, DeviceSubKeyRole,
    DisputeNotice, LicenseKind, LifeboatClaim, LifeboatVerificationTier, LiveSegmentAnnouncement,
    MediaKind, MediaRendition, MembershipPass, PaymentMethod, ReactionEntry, ReleaseArtifact,
    ReleaseManifest, SafetyLabelEntry, SafetyLabelKind, SafetyLabelList, SafetyLabelTarget,
    SearchPackManifest, SignedBoost, SponsorSlotManifest, SponsorTarget, SubscribeEntry,
    ThreadModerationList, ViewReceipt,
};
pub use views::{
    DEFAULT_VIEW_POW_BITS, DIRECT_STREAM_MAX_THRESHOLD_BYTES, MIN_VIEW_WATCH_SECS,
    derive_unlinkable_view_identity, direct_stream_view_threshold_bytes,
    qualifies_for_view_receipt,
};
pub use wot_search::{
    MAX_CURATED_SNIPPET_CHARS, MAX_CURATED_TITLE_CHARS, MAX_CURATED_URL_CHARS, WotTrustTier,
    canonicalize_curated_url, curated_link_id, score_curated_link, wot_trust_weight,
};
