//! Pure Rust, `wasm32`-compatible primitives for Honest 3-Tier Privacy-Preserving View Analytics
//! (`SPEC.md` §2.5, `VISION_AND_PRD.md` §3.5, `v0.6.1`).
//!
//! Why unlinkable per-video keys matter:
//! Every viewer derives a deterministic, one-time Ed25519 keypair strictly scoped to
//! `(viewer_root_seed, creation_author, creation_slug, epoch_bucket)`.
//! - Watching the same video 50 times derives the exact same public key -> deduplicates cleanly
//!   to 1 unique view.
//! - Watching two different videos produces completely unrelated public keys -> zero cross-video
//!   viewing history profiling, and creators cannot link a view back to any subscriber's `@handle`.

use crate::{ChannelId, SigningIdentity};

/// Domain separation prefix for deriving unlinkable per-video Ed25519 view keys.
const UNLINKABLE_VIEW_KEY_DOMAIN: &str = "localpeer/v1/unlinkable-view-key";

/// Minimum active playback seconds required for a standard video (`>= 60s`) before emitting
/// an unlinkable `ViewReceipt`. Background auto-pinning NEVER emits a view receipt.
pub const MIN_VIEW_WATCH_SECS: u32 = 30;

/// Default BLAKE3 micro-PoW difficulty (bits) required on unlinkable `ViewReceipt`s (~15–30 ms).
pub const DEFAULT_VIEW_POW_BITS: u8 = 16;

/// Hard transfer ceiling (2 MiB) used by `direct_stream_view_threshold_bytes`.
pub const DIRECT_STREAM_MAX_THRESHOLD_BYTES: u64 = 2 * 1024 * 1024;

/// Derives an unlinkable per-video Ed25519 `SigningIdentity` for emitting a `ViewReceipt`.
///
/// The derived public key is deterministic for `(viewer_root_seed, creation_author, creation_slug,
/// epoch_bucket)` so repeat plays deduplicate to 1 view, while remaining cryptographically
/// unlinkable to `viewer_root_seed`'s real `ChannelId` and to views on any other video.
pub fn derive_unlinkable_view_identity(
    viewer_root_seed: &[u8; 32],
    creation_author: &ChannelId,
    creation_slug: &str,
    epoch_bucket: u32,
) -> SigningIdentity {
    let mut input = Vec::with_capacity(32 + 32 + 4 + creation_slug.len());
    input.extend_from_slice(viewer_root_seed);
    input.extend_from_slice(creation_author.as_bytes());
    input.extend_from_slice(&epoch_bucket.to_le_bytes());
    input.extend_from_slice(creation_slug.as_bytes());
    let derived_seed = blake3::derive_key(UNLINKABLE_VIEW_KEY_DOMAIN, &input);
    SigningIdentity::from_seed(derived_seed)
}

/// Returns `true` when active playback (`watch_secs`) meets LocalPeer's human-watch gate:
/// - `>= 30 seconds` for videos `>= 60 seconds` (or unknown duration), OR
/// - `>= 50%` of the clip's duration (minimum 3 seconds) for short clips under 60 seconds.
pub fn qualifies_for_view_receipt(watch_secs: u32, duration_ms: Option<u64>) -> bool {
    match duration_ms {
        Some(ms) if ms > 0 && ms < 60_000 => {
            let half_secs = ((ms / 1000) / 2).max(3) as u32;
            watch_secs >= half_secs
        }
        _ => watch_secs >= MIN_VIEW_WATCH_SECS,
    }
}

/// Computes the minimum cumulative payload bytes a remote peer must transfer in a 24-hour window
/// before counting as `+1` Direct P2P Stream: `min(2 MiB, max(1, total_byte_len / 5))`.
///
/// Why this threshold exists:
/// Filters out tiny `moov` header probes and prevents HTTP `206` 512 KiB progressive range-window
/// requests or timeline scrubbing from inflating one viewer into dozens of fake views.
pub fn direct_stream_view_threshold_bytes(total_byte_len: u64) -> u64 {
    if total_byte_len == 0 {
        return DIRECT_STREAM_MAX_THRESHOLD_BYTES;
    }
    (total_byte_len / 5).clamp(1, DIRECT_STREAM_MAX_THRESHOLD_BYTES)
}
