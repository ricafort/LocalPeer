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
        const THUMB_FILTER: &str =
            "scale=640:360:force_original_aspect_ratio=decrease,pad=640:360:(ow-iw)/2:(oh-ih)/2";
        if let Some(parent) = output_jpg.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let out = Command::new(&self.ffmpeg_bin)
            .args(["-nostdin", "-y", "-hide_banner", "-ss", "1.5", "-i"])
            .arg(input)
            .args(["-vframes", "1", "-vf", THUMB_FILTER, "-q:v", "3"])
            .arg(output_jpg)
            .kill_on_drop(true)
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
            // Retry at 0.0s in case the clip is shorter than 1.5s, preserving 640x360 scaling.
            let retry = Command::new(&self.ffmpeg_bin)
                .args(["-nostdin", "-y", "-hide_banner", "-ss", "0", "-i"])
                .arg(input)
                .args(["-vframes", "1", "-vf", THUMB_FILTER, "-q:v", "3"])
                .arg(output_jpg)
                .kill_on_drop(true)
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

    /// Decodes up to `max_frames` (`1..=16`, typically `8`) grayscale `9x9` video/image frames
    /// across `input` via FFmpeg pipe and computes 128-bit 2D visual `dHash` perceptual digests.
    ///
    /// Why decoded multi-frame visual `dHash` (`VULN-2` fix):
    /// Raw compressed container byte hashes break completely when an uploader re-encodes bitrate,
    /// switches codec (H.264 -> AV1), crops borders, or splices 5 seconds of clean gameplay in
    /// front of prohibited footage. Sampling decoded luminance frames across the video timeline
    /// produces stable 16-byte `PerceptualHash` digests where surviving frames still match within
    /// a low Hamming distance (`<= 14` of 128 bits).
    pub async fn compute_visual_frame_phashes(
        &self,
        input: &Path,
        max_frames: usize,
        duration_ms: Option<u64>,
    ) -> Result<Vec<PerceptualHash>, MediaError> {
        let cap = max_frames.clamp(1, 16);
        // Space sampled frames across the duration when known (`>= 4s`), otherwise sample at 1 fps.
        let vf = match duration_ms.filter(|&ms| ms >= 4_000) {
            Some(ms) => {
                let dur_secs = (ms as f64 / 1000.0).max(1.0);
                let interval = (dur_secs / (cap as f64)).max(0.5);
                format!("fps=1/{interval:.3},scale=9:9:flags=area,format=gray")
            }
            None => "fps=1,scale=9:9:flags=area,format=gray".to_string(),
        };

        let out = Command::new(&self.ffmpeg_bin)
            .args(["-nostdin", "-v", "error", "-hide_banner", "-i"])
            .arg(input)
            .args([
                "-vf",
                &vf,
                "-frames:v",
                &cap.to_string(),
                "-f",
                "rawvideo",
                "pipe:1",
            ])
            .kill_on_drop(true)
            .output()
            .await
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    MediaError::FfmpegNotFound
                } else {
                    MediaError::Io(e)
                }
            })?;

        // Fallback for still images or sub-second clips where `fps=` emitted 0 frames:
        let raw_bytes = if out.status.success() && out.stdout.len() >= 81 {
            out.stdout
        } else {
            let single = Command::new(&self.ffmpeg_bin)
                .args(["-nostdin", "-v", "error", "-hide_banner", "-i"])
                .arg(input)
                .args([
                    "-vf",
                    "scale=9:9:flags=area,format=gray",
                    "-frames:v",
                    "1",
                    "-f",
                    "rawvideo",
                    "pipe:1",
                ])
                .kill_on_drop(true)
                .output()
                .await
                .map_err(|e| {
                    if e.kind() == std::io::ErrorKind::NotFound {
                        MediaError::FfmpegNotFound
                    } else {
                        MediaError::Io(e)
                    }
                })?;
            if !single.status.success() || single.stdout.len() < 81 {
                return Err(MediaError::ProcessingFailed(
                    String::from_utf8_lossy(&single.stderr).into_owned(),
                ));
            }
            single.stdout
        };

        let mut hashes = Vec::new();
        for grid in raw_bytes.as_chunks::<81>().0.iter().take(cap) {
            let h = visual_dhash_from_gray_9x9(grid);
            if !hashes.contains(&h) {
                hashes.push(h);
            }
        }
        Ok(hashes)
    }
}

/// Computes a 128-bit (16-byte) 2D visual difference hash (`dHash`) from a `9x9` grayscale frame:
/// - Bits `0..64`: horizontal luminance gradients across `8` rows × `8` adjacent column pairs.
/// - Bits `64..128`: vertical luminance gradients across `8` row pairs × `8` columns.
///
/// Resilient to scaling, aspect-ratio padding, brightness/gamma shifts, and H.264/AV1 recompression.
pub fn visual_dhash_from_gray_9x9(grid: &[u8; 81]) -> PerceptualHash {
    let mut digest = [0u8; 16];
    let mut bit_idx = 0usize;

    // 64 horizontal gradient bits (rows 0..8, cols 0..8 comparing [r, c] vs [r, c+1])
    for r in 0..8 {
        for c in 0..8 {
            if grid[r * 9 + c] >= grid[r * 9 + (c + 1)] {
                digest[bit_idx / 8] |= 1u8 << (7 - (bit_idx % 8));
            }
            bit_idx += 1;
        }
    }
    // 64 vertical gradient bits (rows 0..8 comparing [r, c] vs [r+1, c], cols 0..8)
    for r in 0..8 {
        for c in 0..8 {
            if grid[r * 9 + c] >= grid[(r + 1) * 9 + c] {
                digest[bit_idx / 8] |= 1u8 << (7 - (bit_idx % 8));
            }
            bit_idx += 1;
        }
    }
    PerceptualHash::from_bytes(digest)
}

/// Sanitizes an output filename component (`stem` or `profile.label`) strictly to `[a-zA-Z0-9_-]`
/// so untrusted labels can never traverse directories outside `output_dir` (`W2-P0-1`).
pub fn sanitize_filename_component(raw: &str, fallback: &str) -> String {
    let clean: String = raw
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .take(48)
        .collect();
    let trimmed = clean.trim_matches('-');
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

/// Validates an external RTMP/RTMPS simulcast destination against FFmpeg `tee` muxer injection
/// (`W2-P0-1`). Rejects `|`, `[`, `]`, quotes, backslashes, control characters, and whitespace.
pub fn validate_simulcast_rtmp_url(raw: &str) -> Result<String, MediaError> {
    let trimmed = raw.trim();
    let rest = trimmed
        .strip_prefix("rtmp://")
        .or_else(|| trimmed.strip_prefix("rtmps://"))
        .ok_or_else(|| {
            MediaError::ProcessingFailed(
                "simulcast_rtmp_url must start with rtmp:// or rtmps://".to_string(),
            )
        })?;
    if rest.is_empty() || rest.starts_with('/') {
        return Err(MediaError::ProcessingFailed(
            "simulcast_rtmp_url is missing a destination host".to_string(),
        ));
    }
    if trimmed.chars().any(|c| {
        c.is_control()
            || c.is_whitespace()
            || matches!(c, '|' | '[' | ']' | '\'' | '"' | '\\' | ';')
    }) {
        return Err(MediaError::ProcessingFailed(
            "simulcast_rtmp_url contains forbidden FFmpeg tee/shell metacharacters".to_string(),
        ));
    }
    Ok(trimmed.to_string())
}

impl MediaPipeline for FfmpegMediaPipeline {
    async fn probe_encoders(&self) -> Result<Vec<HardwareEncoder>, MediaError> {
        let output = Command::new(&self.ffmpeg_bin)
            .args(["-nostdin", "-hide_banner", "-encoders"])
            .kill_on_drop(true)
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
        let raw_stem = input
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("creation");
        let safe_stem = sanitize_filename_component(raw_stem, "creation");
        let safe_label = sanitize_filename_component(&profile.label, "vod");
        let output_path = output_dir.join(format!("{safe_stem}-{safe_label}.mp4"));

        let probed = self.probe_encoders().await?;
        let mut encoder = probed
            .first()
            .copied()
            .unwrap_or(HardwareEncoder::X264Software);

        let run_encode = |chosen: HardwareEncoder| {
            let ffmpeg_bin = self.ffmpeg_bin.clone();
            let input_p = input.to_path_buf();
            let out_p = output_path.clone();
            let prof = profile.clone();
            async move {
                let mut cmd = Command::new(&ffmpeg_bin);
                cmd.args(["-nostdin", "-y", "-hide_banner", "-i"])
                    .arg(&input_p)
                    .kill_on_drop(true);

                if prof.stream_copy {
                    cmd.args(["-c", "copy"]);
                } else {
                    cmd.args(["-c:v", chosen.ffmpeg_name()]);
                    if prof.target_bitrate_bps > 0 {
                        cmd.args(["-b:v", &prof.target_bitrate_bps.to_string()]);
                    }
                    if let (Some(w), Some(h)) = (prof.max_width, prof.max_height) {
                        // `force_divisible_by=2` prevents YUV420p encoders from failing on odd heights.
                        cmd.args([
                            "-vf",
                            &format!(
                                "scale=min(iw\\,{w}):min(ih\\,{h}):force_original_aspect_ratio=decrease:force_divisible_by=2"
                            ),
                        ]);
                    }
                    cmd.args(["-c:a", "aac", "-b:a", "192k"]);
                }

                // Critical for P2P HTTP 206 seeking: places the MP4 `moov` atom at byte 0 so players
                // never have to download tail chunks before playback starts (`SPEC.md` §8.5).
                cmd.args(["-movflags", "+faststart"]).arg(&out_p);

                cmd.output().await.map_err(|e| {
                    if e.kind() == std::io::ErrorKind::NotFound {
                        MediaError::FfmpegNotFound
                    } else {
                        MediaError::Io(e)
                    }
                })
            }
        };

        let mut out = run_encode(encoder).await?;
        // If a probed GPU encoder fails at runtime (e.g., driver compiled in without hardware
        // present), automatically fall back to portable CPU `libx264` (`W2-P1-2`).
        if !out.status.success()
            && !profile.stream_copy
            && encoder != HardwareEncoder::X264Software
        {
            encoder = HardwareEncoder::X264Software;
            out = run_encode(encoder).await?;
        }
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
        "-nostdin".to_string(),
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

    if let Some(ref ext) = cfg.simulcast_rtmp_url
        && let Ok(safe_rtmp) = validate_simulcast_rtmp_url(ext)
    {
        // Escape `:` inside FFmpeg `tee` bracket options so Windows drive letters (`C:/...`)
        // aren't misparsed as option delimiters, and include `hls_list_size=0` so VOD playlists
        // keep all segments (`W2-P0-1`, `W2-P1-2`).
        let tee_seg_pattern = seg_pattern.replace(':', "\\:");
        let tee_spec = format!(
            "[f=hls:hls_time={seg_secs}:hls_list_size=0:hls_segment_type=fmp4:hls_fmp4_init_filename=init.mp4:hls_segment_filename={tee_seg_pattern}]{playlist_path}|[f=flv:onfail=ignore]{safe_rtmp}"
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
        if let Some(ref ext) = cfg.simulcast_rtmp_url
            && !ext.trim().is_empty()
        {
            let _ = validate_simulcast_rtmp_url(ext)?;
        }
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
/// For re-encode-resilient decoded fingerprints, see `FfmpegMediaPipeline::compute_decoded_fingerprint`,
/// `luma_dct_hash_from_gray_32x32`, and `audio_energy_dhash_from_pcm_i16`.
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
    /// Streams `input` in 64 KiB chunks so multi-GB 4K VODs never buffer the entire file in RAM
    /// (`W2-P2-1`), producing a bit-for-bit identical 16-byte dHash to `Self::hash_bytes`.
    async fn compute_phash(&self, input: &Path) -> Result<PerceptualHash, MediaError> {
        let path = input.to_path_buf();
        tokio::task::spawn_blocking(move || {
            use std::io::Read;
            let meta = std::fs::metadata(&path)?;
            let total_len = meta.len();
            if total_len == 0 {
                return Ok(PerceptualHash::from_bytes([0u8; 16]));
            }
            // Small files (<= 1 MiB) fit trivially in memory and may have overlapping 1-byte windows.
            if total_len <= 1024 * 1024 {
                let data = std::fs::read(&path)?;
                return Ok(Self::hash_bytes(&data));
            }

            const WINDOWS: usize = 129;
            let mut sums = [0u128; WINDOWS];
            let mut counts = [0u64; WINDOWS];
            let mut boundaries = [(0u64, 0u64); WINDOWS];
            for (i, slot) in boundaries.iter_mut().enumerate() {
                let start = ((i as u128 * total_len as u128) / WINDOWS as u128) as u64;
                let end = ((((i + 1) as u128 * total_len as u128) / WINDOWS as u128) as u64)
                    .max(start + 1)
                    .min(total_len);
                *slot = (start, end);
            }

            let mut file = std::fs::File::open(&path)?;
            let mut buf = vec![0u8; 64 * 1024];
            let mut offset = 0u64;
            let mut win_idx = 0usize;

            loop {
                let n = file.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                let chunk_start = offset;
                let chunk_end = offset + n as u64;
                while win_idx < WINDOWS && boundaries[win_idx].1 <= chunk_start {
                    win_idx += 1;
                }
                let mut idx = win_idx;
                while idx < WINDOWS && boundaries[idx].0 < chunk_end {
                    let lo = boundaries[idx].0.max(chunk_start);
                    let hi = boundaries[idx].1.min(chunk_end);
                    let slice = &buf[(lo - chunk_start) as usize..(hi - chunk_start) as usize];
                    let part_sum: u128 = slice.iter().map(|&b| b as u128).sum();
                    sums[idx] += part_sum;
                    counts[idx] += slice.len() as u64;
                    if boundaries[idx].1 <= chunk_end {
                        idx += 1;
                    } else {
                        break;
                    }
                }
                offset = chunk_end;
            }

            let mut means = [0u128; WINDOWS];
            for i in 0..WINDOWS {
                if counts[i] > 0 {
                    means[i] = (sums[i] * 1024) / (counts[i] as u128);
                }
            }
            let mut digest = [0u8; 16];
            for bit in 0..128 {
                if means[bit] >= means[bit + 1] {
                    digest[bit / 8] |= 1u8 << (7 - (bit % 8));
                }
            }
            Ok(PerceptualHash::from_bytes(digest))
        })
        .await
        .map_err(|e| MediaError::ProcessingFailed(format!("phash task join: {e}")))?
    }
}

/// Decoded re-encode-resilient provenance fingerprint combining 2D luma DCT frame hashes and
/// optional mono PCM audio energy dHash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedMediaFingerprint {
    /// 128-bit 2D Type-II DCT perceptual hashes sampled across decoded 32x32 grayscale frames.
    pub visual_dct_hashes: Vec<PerceptualHash>,
    /// 128-bit adjacent-window audio energy dHash computed from decoded mono PCM (`s16le`), if present.
    pub audio_energy_hash: Option<PerceptualHash>,
}

impl DecodedMediaFingerprint {
    /// Combine visual DCT hashes (via majority bit vote) with optional audio energy hash (XOR fold)
    /// into a single deterministic 128-bit `PerceptualHash`.
    pub fn combined_hash(&self) -> PerceptualHash {
        let mut out = [0u8; 16];
        if !self.visual_dct_hashes.is_empty() {
            // Bitwise majority vote preserves stability even if one sampled frame is faded/occluded.
            let thresh = self.visual_dct_hashes.len() / 2;
            for (byte_idx, slot) in out.iter_mut().enumerate() {
                let mut byte = 0u8;
                for bit in 0..8 {
                    let mask = 1u8 << (7 - bit);
                    let ones = self
                        .visual_dct_hashes
                        .iter()
                        .filter(|h| (h.as_bytes()[byte_idx] & mask) != 0)
                        .count();
                    if ones > thresh {
                        byte |= mask;
                    }
                }
                *slot = byte;
            }
        }
        if let Some(audio) = &self.audio_energy_hash {
            if self.visual_dct_hashes.is_empty() {
                out = *audio.as_bytes();
            } else {
                for (dst, &src) in out.iter_mut().zip(audio.as_bytes()) {
                    *dst ^= src;
                }
            }
        }
        PerceptualHash::from_bytes(out)
    }
}

/// Compute a 128-bit re-encode-resilient perceptual hash from a 32x32 grayscale luma grid using
/// a pure-Rust separable 2D Type-II Discrete Cosine Transform (DCT).
///
/// Why 2D DCT over the top-left 12x12 low-frequency AC block (skipping DC `(0,0)`):
/// High-frequency codec quantization noise and global brightness shifts primarily affect the DC
/// term and high-frequency coefficients, so thresholding the first 128 low-frequency AC terms
/// against their median produces a hash that stays tightly clustered across re-encodes while
/// separating unrelated scenes cleanly.
pub fn luma_dct_hash_from_gray_32x32(grid: &[u8; 1024]) -> PerceptualHash {
    const N: usize = 32;
    const K: usize = 12; // 12x12 = 144 low-freq terms; skip DC (0,0) and keep first 128 AC bits.
    let scale = std::f64::consts::PI / (N as f64);

    // Precompute separable cosine table `cos(pi * (x + 0.5) * u / N)` for u in 0..K.
    let mut cos_tbl = [[0.0f64; N]; K];
    for (u, row) in cos_tbl.iter_mut().enumerate() {
        for (x, cell) in row.iter_mut().enumerate() {
            *cell = (((x as f64) + 0.5) * (u as f64) * scale).cos();
        }
    }

    // First 1D DCT pass over rows -> `tmp[y][u]`.
    let mut tmp = [[0.0f64; K]; N];
    for (y, tmp_row) in tmp.iter_mut().enumerate() {
        let base = y * N;
        for (u, slot) in tmp_row.iter_mut().enumerate() {
            let mut sum = 0.0f64;
            for x in 0..N {
                sum += (grid[base + x] as f64) * cos_tbl[u][x];
            }
            *slot = sum;
        }
    }

    // Second 1D DCT pass over columns -> collect first 128 AC coefficients (skip DC at `(0,0)`).
    let mut ac = [0.0f64; 128];
    let mut idx = 0usize;
    'outer: for (v, cos_v) in cos_tbl.iter().enumerate() {
        for u in 0..K {
            if u == 0 && v == 0 {
                continue;
            }
            let mut sum = 0.0f64;
            for (y, tmp_row) in tmp.iter().enumerate() {
                sum += tmp_row[u] * cos_v[y];
            }
            ac[idx] = sum;
            idx += 1;
            if idx == 128 {
                break 'outer;
            }
        }
    }

    let mut sorted = ac;
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let median = 0.5 * (sorted[63] + sorted[64]);

    let mut digest = [0u8; 16];
    for (bit, &val) in ac.iter().enumerate() {
        if val >= median {
            digest[bit / 8] |= 1u8 << (7 - (bit % 8));
        }
    }
    PerceptualHash::from_bytes(digest)
}

/// Compute a 128-bit gain-invariant audio energy dHash from mono 16-bit PCM samples.
///
/// Partitions `samples` into 129 even windows, computes mean absolute energy per window, and
/// emits bit `i = 1` when `energy[i] >= energy[i + 1]`. Because comparisons are relative between
/// adjacent windows, uniform volume/gain scaling cancels out completely.
pub fn audio_energy_dhash_from_pcm_i16(samples: &[i16]) -> PerceptualHash {
    const WINDOWS: usize = 129;
    if samples.len() < 2 {
        return PerceptualHash::from_bytes([0u8; 16]);
    }
    let mut energies = [0f64; WINDOWS];
    for (i, slot) in energies.iter_mut().enumerate() {
        let start = i * samples.len() / WINDOWS;
        let end = ((i + 1) * samples.len() / WINDOWS)
            .max(start + 1)
            .min(samples.len());
        let slice = &samples[start..end];
        let sum: f64 = slice.iter().map(|&s| (s as i32).unsigned_abs() as f64).sum();
        *slot = sum / (slice.len() as f64);
    }
    let mut digest = [0u8; 16];
    for bit in 0..128 {
        if energies[bit] >= energies[bit + 1] {
            digest[bit / 8] |= 1u8 << (7 - (bit % 8));
        }
    }
    PerceptualHash::from_bytes(digest)
}

impl FfmpegMediaPipeline {
    /// Decode 32x32 grayscale video frames and 8 kHz mono PCM audio using local FFmpeg CLI
    /// (zero GPL C-bindings) to compute a re-encode-resilient `DecodedMediaFingerprint`.
    ///
    /// Gracefully returns `audio_energy_hash: None` for silent/video-only inputs.
    pub async fn compute_decoded_fingerprint(
        &self,
        input: &Path,
        sample_timestamps_secs: &[f64],
    ) -> Result<DecodedMediaFingerprint, MediaError> {
        let mut visual_dct_hashes = Vec::with_capacity(sample_timestamps_secs.len());
        for &ts in sample_timestamps_secs {
            let safe_ts = if ts.is_finite() && ts >= 0.0 { ts } else { 0.0 };
            let out = Command::new(&self.ffmpeg_bin)
                .args([
                    "-hide_banner",
                    "-loglevel",
                    "error",
                    "-ss",
                    &format!("{safe_ts:.3}"),
                    "-i",
                ])
                .arg(input)
                .args([
                    "-frames:v",
                    "1",
                    "-vf",
                    "scale=32:32",
                    "-pix_fmt",
                    "gray",
                    "-f",
                    "rawvideo",
                    "pipe:1",
                ])
                .output()
                .await
                .map_err(|e| {
                    if e.kind() == std::io::ErrorKind::NotFound {
                        MediaError::FfmpegNotFound
                    } else {
                        MediaError::Io(e)
                    }
                })?;
            if out.status.success() && out.stdout.len() == 1024 {
                let grid: [u8; 1024] = out
                    .stdout
                    .as_slice()
                    .try_into()
                    .expect("checked len == 1024");
                visual_dct_hashes.push(luma_dct_hash_from_gray_32x32(&grid));
            }
        }

        // Decode mono 8 kHz s16le PCM audio (best-effort; silent/video-only clips stay Ok).
        let audio_out = Command::new(&self.ffmpeg_bin)
            .args(["-hide_banner", "-loglevel", "error", "-i"])
            .arg(input)
            .args([
                "-vn",
                "-ac",
                "1",
                "-ar",
                "8000",
                "-f",
                "s16le",
                "pipe:1",
            ])
            .output()
            .await
            .map_err(|e| {
                if e.kind() == std::io::ErrorKind::NotFound {
                    MediaError::FfmpegNotFound
                } else {
                    MediaError::Io(e)
                }
            })?;
        let audio_energy_hash = if audio_out.status.success() && audio_out.stdout.len() >= 4 {
            let samples: Vec<i16> = audio_out
                .stdout
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| i16::from_le_bytes(*c))
                .collect();
            Some(audio_energy_dhash_from_pcm_i16(&samples))
        } else {
            None
        };

        Ok(DecodedMediaFingerprint {
            visual_dct_hashes,
            audio_energy_hash,
        })
    }
}
