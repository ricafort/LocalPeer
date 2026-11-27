//! Local hardware-accelerated media pipeline for `LocalPeer`.
//!
//! Why this crate exists:
//! Moves 100% of video transcoding, faststart packaging, CMAF live segmentation, and
//! perceptual anti-freebooter fingerprinting onto the creator's own GPU/CPU so cloud
//! transcoding costs stay `$0`.

use std::future::Future;
use std::path::{Path, PathBuf};

use localpeer_proto::PerceptualHash;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Hardware (or software fallback) video encoders probed via local `ffmpeg`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HardwareEncoder {
    /// NVIDIA NVENC AV1 (RTX 40/50 series).
    Av1Nvenc,
    /// NVIDIA NVENC HEVC.
    HevcNvenc,
    /// NVIDIA NVENC H.264.
    H264Nvenc,
    /// AMD Radeon AMF AV1 (e.g., Minisforum UM890 Pro Radeon 780M).
    Av1Amf,
    /// AMD Radeon AMF HEVC.
    HevcAmf,
    /// AMD Radeon AMF H.264.
    H264Amf,
    /// Intel QuickSync AV1.
    Av1Qsv,
    /// Intel QuickSync HEVC.
    HevcQsv,
    /// Intel QuickSync H.264.
    H264Qsv,
    /// Apple Silicon VideoToolbox HEVC (note: M4/M5/M6 lack HW AV1 encode).
    HevcVideoToolbox,
    /// Apple Silicon VideoToolbox H.264.
    H264VideoToolbox,
    /// Portable CPU fallback (SVT-AV1).
    SvtAv1Software,
    /// Portable CPU fallback (libx264).
    X264Software,
}

/// Target encoding profile produced by `MediaPipeline`.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EncodeProfile {
    /// Human-readable rendition label (e.g., `"1080p-av1"`).
    pub label: String,
    /// Target video width in pixels (`None` preserves source dimensions).
    pub max_width: Option<u32>,
    /// Target video height in pixels (`None` preserves source dimensions).
    pub max_height: Option<u32>,
    /// Target average video bitrate in bits per second.
    pub target_bitrate_bps: u32,
    /// If true, remux without re-encoding (`-c copy -movflags +faststart`).
    pub stream_copy: bool,
}

/// Errors returned by local FFmpeg probing, encoding, or fingerprinting.
#[derive(Debug, Error)]
pub enum MediaError {
    /// `ffmpeg` binary was not found on `PATH` or configured location.
    #[error("ffmpeg executable not found")]
    FfmpegNotFound,

    /// Subprocess execution or encoding failure.
    #[error("media processing failed: {0}")]
    ProcessingFailed(String),

    /// Filesystem I/O error.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// Output produced by encoding/packaging a source media file for P2P seeding.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PackagedMedia {
    /// Path to the faststart-ready output file.
    pub output_path: PathBuf,
    /// MIME type of the packaged output (e.g., `"video/mp4"`).
    pub mime_type: String,
    /// Encoder chosen by hardware capability probing.
    pub encoder_used: HardwareEncoder,
    /// Duration in milliseconds if probed.
    pub duration_ms: Option<u64>,
    /// 16-byte perceptual fingerprint for first-seen anti-freebooter provenance.
    pub perceptual_hash: PerceptualHash,
}

/// Local GPU/CPU transcoding and packaging pipeline contract.
pub trait MediaPipeline: Send + Sync {
    /// Probe the host machine for available hardware encoders in priority order.
    fn probe_encoders(&self) -> impl Future<Output = Result<Vec<HardwareEncoder>, MediaError>> + Send;

    /// Encode or remux `input` into a faststart-optimized file ready for `iroh-blobs`.
    fn package_vod(
        &self,
        input: &Path,
        output_dir: &Path,
        profile: &EncodeProfile,
    ) -> impl Future<Output = Result<PackagedMedia, MediaError>> + Send;
}

/// Computes deterministic 16-byte perceptual digests for anti-freebooter provenance.
pub trait PerceptualHasher: Send + Sync {
    /// Compute a 16-byte perceptual fingerprint from an audio/video or image file.
    fn compute_phash(
        &self,
        input: &Path,
    ) -> impl Future<Output = Result<PerceptualHash, MediaError>> + Send;
}

// TODO(M2): Implement `FfmpegMediaPipeline` (hardware probe + `-movflags +faststart` +
// 2s CMAF segmenter) and `DefaultPerceptualHasher`.
