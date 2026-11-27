//! Local hardware-accelerated media pipeline for `LocalPeer`.
//!
//! Why this crate exists:
//! Moves 100% of video transcoding, `-movflags +faststart` packaging, CMAF live
//! segmentation, and perceptual anti-freebooter fingerprinting onto the creator's own
//! GPU/CPU so cloud transcoding costs stay `$0`.

use std::future::Future;
use std::path::{Path, PathBuf};

use localpeer_proto::PerceptualHash;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::process::Command;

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

impl HardwareEncoder {
    /// Returns the exact `ffmpeg -c:v <name>` encoder identifier.
    pub const fn ffmpeg_name(self) -> &'static str {
        match self {
            Self::Av1Nvenc => "av1_nvenc",
            Self::HevcNvenc => "hevc_nvenc",
            Self::H264Nvenc => "h264_nvenc",
            Self::Av1Amf => "av1_amf",
            Self::HevcAmf => "hevc_amf",
            Self::H264Amf => "h264_amf",
            Self::Av1Qsv => "av1_qsv",
            Self::HevcQsv => "hevc_qsv",
            Self::H264Qsv => "h264_qsv",
            Self::HevcVideoToolbox => "hevc_videotoolbox",
            Self::H264VideoToolbox => "h264_videotoolbox",
            Self::SvtAv1Software => "libsvtav1",
            Self::X264Software => "libx264",
        }
    }
}

/// Priority-ordered encoder probe table (`SPEC.md` §4.1).
const ENCODER_PRIORITY: &[HardwareEncoder] = &[
    HardwareEncoder::Av1Nvenc,
    HardwareEncoder::HevcNvenc,
    HardwareEncoder::H264Nvenc,
    HardwareEncoder::Av1Amf,
    HardwareEncoder::HevcAmf,
    HardwareEncoder::H264Amf,
    HardwareEncoder::Av1Qsv,
    HardwareEncoder::HevcQsv,
    HardwareEncoder::H264Qsv,
    HardwareEncoder::HevcVideoToolbox,
    HardwareEncoder::H264VideoToolbox,
    HardwareEncoder::SvtAv1Software,
    HardwareEncoder::X264Software,
];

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

/// Pure parser turning `ffmpeg -hide_banner -encoders` stdout into priority-ordered encoders.
pub fn parse_ffmpeg_encoders(stdout: &str) -> Vec<HardwareEncoder> {
    let mut found = Vec::new();
    for &enc in ENCODER_PRIORITY {
        let needle = enc.ffmpeg_name();
        if stdout
            .lines()
            .any(|line| line.split_whitespace().nth(1) == Some(needle))
        {
            found.push(enc);
        }
    }
    found
}

/// FFmpeg-backed local GPU media pipeline enforcing `-movflags +faststart` (`SPEC.md` §8.5).
#[derive(Clone, Debug)]
pub struct FfmpegMediaPipeline {
    ffmpeg_bin: String,
    hasher: DefaultPerceptualHasher,
}

impl Default for FfmpegMediaPipeline {
    fn default() -> Self {
        Self::new("ffmpeg")
    }
}

impl FfmpegMediaPipeline {
    /// Construct a pipeline using the given `ffmpeg` binary name or absolute path.
    pub fn new(ffmpeg_bin: impl Into<String>) -> Self {
        Self {
            ffmpeg_bin: ffmpeg_bin.into(),
            hasher: DefaultPerceptualHasher,
        }
    }

    /// Extracts a single 16:9 JPEG thumbnail frame (at ~1.5s) from `input` into `output_jpg`.
    /// Useful for batch-imported Google Takeout `.zip` and local folder archives.
    pub async fn extract_thumbnail(
        &self,
        input: &Path,
        output_jpg: &Path,
    ) -> Result<PathBuf, MediaError> {
        if let Some(parent) = output_jpg.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let out = Command::new(&self.ffmpeg_bin)
            .args(["-y", "-hide_banner", "-ss", "1.5", "-i"])
            .arg(input)
            .args([
                "-vframes",
                "1",
                "-vf",
                "scale=640:360:force_original_aspect_ratio=decrease,pad=640:360:(ow-iw)/2:(oh-ih)/2",
                "-q:v",
                "3",
            ])
            .arg(output_jpg)
            .output()
            .await
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    MediaError::FfmpegNotFound
                } else {
                    MediaError::Io(e)
                }
            })?;
        if !out.status.success() || !output_jpg.exists() {
            // Retry at 0.0s in case the clip is shorter than 1.5s.
            let retry = Command::new(&self.ffmpeg_bin)
                .args(["-y", "-hide_banner", "-ss", "0", "-i"])
                .arg(input)
                .args(["-vframes", "1", "-q:v", "3"])
                .arg(output_jpg)
                .output()
                .await?;
            if !retry.status.success() || !output_jpg.exists() {
                return Err(MediaError::ProcessingFailed(
                    String::from_utf8_lossy(&retry.stderr).into_owned(),
                ));
            }
        }
        Ok(output_jpg.to_path_buf())
    }
}

impl MediaPipeline for FfmpegMediaPipeline {
    async fn probe_encoders(&self) -> Result<Vec<HardwareEncoder>, MediaError> {
        let output = Command::new(&self.ffmpeg_bin)
            .args(["-hide_banner", "-encoders"])
            .output()
            .await
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    MediaError::FfmpegNotFound
                } else {
                    MediaError::Io(e)
                }
            })?;
        if !output.status.success() {
            return Err(MediaError::ProcessingFailed(
                String::from_utf8_lossy(&output.stderr).into_owned(),
            ));
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(parse_ffmpeg_encoders(&stdout))
    }

    async fn package_vod(
        &self,
        input: &Path,
        output_dir: &Path,
        profile: &EncodeProfile,
    ) -> Result<PackagedMedia, MediaError> {
        tokio::fs::create_dir_all(output_dir).await?;
        let stem = input
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("creation");
        let output_path = output_dir.join(format!("{stem}-{}.mp4", profile.label));

        let probed = self.probe_encoders().await?;
        let encoder = probed
            .first()
            .copied()
            .unwrap_or(HardwareEncoder::X264Software);

        let mut cmd = Command::new(&self.ffmpeg_bin);
        cmd.arg("-y").arg("-hide_banner").arg("-i").arg(input);

        if profile.stream_copy {
            cmd.args(["-c", "copy"]);
        } else {
            cmd.args(["-c:v", encoder.ffmpeg_name()]);
            if profile.target_bitrate_bps > 0 {
                cmd.args(["-b:v", &profile.target_bitrate_bps.to_string()]);
            }
            if let (Some(w), Some(h)) = (profile.max_width, profile.max_height) {
                cmd.args([
                    "-vf",
                    &format!("scale=min(iw\\,{w}):min(ih\\,{h}):force_original_aspect_ratio=decrease"),
                ]);
            }
            cmd.args(["-c:a", "aac", "-b:a", "192k"]);
        }

        // Critical for P2P HTTP 206 seeking: places the MP4 `moov` atom at byte 0 so players
        // never have to download tail chunks before playback starts (`SPEC.md` §8.5).
        cmd.args(["-movflags", "+faststart"]).arg(&output_path);

        let out = cmd.output().await.map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                MediaError::FfmpegNotFound
            } else {
                MediaError::Io(e)
            }
        })?;
        if !out.status.success() {
            return Err(MediaError::ProcessingFailed(
                String::from_utf8_lossy(&out.stderr).into_owned(),
            ));
        }

        let perceptual_hash = self.hasher.compute_phash(&output_path).await?;
        Ok(PackagedMedia {
            output_path,
            mime_type: "video/mp4".to_string(),
            encoder_used: encoder,
            duration_ms: None,
            perceptual_hash,
        })
    }
}

/// Configuration for local OBS Studio -> FFmpeg RTMP ingest & 2-second CMAF live segmentation.
///
/// Why local FFmpeg `-listen 1` RTMP ingest:
/// Lets OBS Studio point at `rtmp://127.0.0.1:19350/live` with zero external servers or cloud
/// transcoding, outputting 2-second fragmented CMAF/fMP4 segments ready for `ChunkedBlobLive`
/// AND optionally forwarding the exact same bitstream to an external RTMP target (single-encode
/// zero-overhead simulcast via FFmpeg's `tee` muxer).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LiveIngestConfig {
    /// Loopback RTMP listen endpoint (e.g., `"rtmp://127.0.0.1:19350/live"`).
    pub rtmp_base_url: String,
    /// Per-session secret stream key entered in OBS Studio.
    pub stream_key: String,
    /// Local staging directory where `init.mp4` and `seg_%06d.m4s` CMAF chunks are written.
    pub output_dir: PathBuf,
    /// Target segment duration in seconds (default `2` per `SPEC.md`).
    pub segment_secs: u8,
    /// Optional creator-supplied external RTMP simulcast destination (e.g., local `mock-youtube`
    /// RTMP sink or another RTMP server). Must start with `rtmp://` or `rtmps://`.
    pub simulcast_rtmp_url: Option<String>,
}

/// Pure FFmpeg CLI argument builder for single-encode RTMP-to-CMAF live ingest (unit-testable offline).
pub fn build_rtmp_ingest_args(cfg: &LiveIngestConfig) -> Vec<String> {
    let base = cfg.rtmp_base_url.trim_end_matches('/');
    let listen_url = format!("{base}/{}", cfg.stream_key.trim());
    let seg_secs = cfg.segment_secs.clamp(1, 10).to_string();
    let seg_pattern = cfg
        .output_dir
        .join("seg_%06d.m4s")
        .to_string_lossy()
        .replace('\\', "/");
    let playlist_path = cfg
        .output_dir
        .join("playlist.m3u8")
        .to_string_lossy()
        .replace('\\', "/");

    let mut args = vec![
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "warning".to_string(),
        "-listen".to_string(),
        "1".to_string(),
        "-i".to_string(),
        listen_url,
        "-c".to_string(),
        "copy".to_string(),
    ];

    if let Some(ref ext) = cfg.simulcast_rtmp_url {
        let trimmed = ext.trim();
        if trimmed.starts_with("rtmp://") || trimmed.starts_with("rtmps://") {
            // Single-encode `tee` muxer: splits OBS bitstream to local CMAF + external RTMP at 0% extra GPU cost.
            let tee_spec = format!(
                "[f=hls:hls_time={seg_secs}:hls_segment_type=fmp4:hls_fmp4_init_filename=init.mp4:hls_segment_filename={seg_pattern}]{playlist_path}|[f=flv:onfail=ignore]{trimmed}"
            );
            args.extend([
                "-map".to_string(),
                "0".to_string(),
                "-f".to_string(),
                "tee".to_string(),
                tee_spec,
            ]);
            return args;
        }
    }

    args.extend([
        "-f".to_string(),
        "hls".to_string(),
        "-hls_time".to_string(),
        seg_secs,
        "-hls_list_size".to_string(),
        "0".to_string(),
        "-hls_segment_type".to_string(),
        "fmp4".to_string(),
        "-hls_fmp4_init_filename".to_string(),
        "init.mp4".to_string(),
        "-hls_segment_filename".to_string(),
        seg_pattern,
        playlist_path,
    ]);
    args
}

/// Running local FFmpeg RTMP listener child process handle.
pub struct FfmpegLiveIngest {
    child: tokio::process::Child,
    output_dir: PathBuf,
}

impl FfmpegLiveIngest {
    /// Spawn a local FFmpeg RTMP listener (`-listen 1`) writing 2s CMAF chunks into `cfg.output_dir`.
    pub async fn spawn(ffmpeg_bin: &str, cfg: &LiveIngestConfig) -> Result<Self, MediaError> {
        tokio::fs::create_dir_all(&cfg.output_dir).await?;
        let args = build_rtmp_ingest_args(cfg);
        let child = Command::new(ffmpeg_bin)
            .args(&args)
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    MediaError::FfmpegNotFound
                } else {
                    MediaError::Io(e)
                }
            })?;
        Ok(Self {
            child,
            output_dir: cfg.output_dir.clone(),
        })
    }

    /// Directory receiving `init.mp4` and `seg_000000.m4s`, `seg_000001.m4s`, ...
    pub fn output_dir(&self) -> &Path {
        &self.output_dir
    }

    /// Gracefully terminate the RTMP ingest listener process.
    pub async fn stop(&mut self) {
        let _ = self.child.kill().await;
        let _ = self.child.wait().await;
    }
}

/// Pure-Rust 128-bit structural difference perceptual hasher (dHash over 129 sample windows).
///
/// Why this algorithm for v0.1:
/// Computes a deterministic 16-byte perceptual fingerprint without native C codec bindings.
/// Identical files have Hamming distance `0`, and small localized mutations flip only a few
/// bits — whereas unrelated files diverge by ~64 bits.
/// TODO(M3): Add FFmpeg decoded 16x8 luma DCT + audio energy fingerprint mode for re-encoded rips.
#[derive(Clone, Debug, Default)]
pub struct DefaultPerceptualHasher;

impl DefaultPerceptualHasher {
    /// Compute the 16-byte structural dHash directly from an in-memory byte slice.
    pub fn hash_bytes(bytes: &[u8]) -> PerceptualHash {
        if bytes.is_empty() {
            return PerceptualHash::from_bytes([0u8; 16]);
        }

        // Partition the payload into 129 even windows and compare adjacent window mean energies.
        const WINDOWS: usize = 129;
        let mut means = [0u64; WINDOWS];
        for (i, slot) in means.iter_mut().enumerate() {
            let start = i * bytes.len() / WINDOWS;
            let end = ((i + 1) * bytes.len() / WINDOWS).max(start + 1).min(bytes.len());
            let slice = &bytes[start..end];
            let sum: u64 = slice.iter().map(|&b| b as u64).sum();
            *slot = (sum * 1024) / (slice.len() as u64);
        }

        let mut digest = [0u8; 16];
        for bit in 0..128 {
            if means[bit] >= means[bit + 1] {
                digest[bit / 8] |= 1u8 << (7 - (bit % 8));
            }
        }
        PerceptualHash::from_bytes(digest)
    }
}

impl PerceptualHasher for DefaultPerceptualHasher {
    async fn compute_phash(&self, input: &Path) -> Result<PerceptualHash, MediaError> {
        let data = tokio::fs::read(input).await?;
        Ok(Self::hash_bytes(&data))
    }
}
