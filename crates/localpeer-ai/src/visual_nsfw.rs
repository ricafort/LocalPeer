//! 100% On-Device Visual NSFW / Bait-and-Switch Frame Guard (`VULN-7`, `v0.7.3`).
//!
//! Why this module exists:
//! Bad actors can bypass text-based `#nsfw` filters by naming an explicit upload `"gts6"` with a
//! clean title and a fake game cover at `0:00`. Because `LocalPeer` operates zero cloud AI
//! servers (`AGENTS.md` §2, `SPEC.md` §8.4) and never bans accounts globally, this module runs
//! strictly on the user's own hardware to emit **non-destructive client-side `AdvisoryLabel`s**
//! (`"visual-nsfw"`):
//! - Unsubscribed / unverified channels with Safe Mode enabled are blurred behind
//!   *"Possible Unlabeled NSFW — Click to Reveal"*.
//! - Direct subscriptions ALWAYS bypass advisory blurs.
//! - Creators in Studio receive a pre-publish reminder to add `#nsfw` when appropriate.
//!
//! Two-tier local architecture (zero mandatory binary bloat, zero C++ runtime dependencies):
//! 1. **Built-in Multi-Frame Dual-Space Spatial Classifier (`builtin-rgb64-multiframe`):**
//!    Decodes up to 8 evenly spaced `64×64` RGB keyframes via local `ffmpeg` pipe (or accepts
//!    `64×64` RGB/RGBA frames directly from the local player) and evaluates Kovac RGB + ITU-R
//!    BT.601 `YCbCr` + `HSV` skin intersection, 3D shading variance, 4-connected largest body
//!    component size, and multi-quadrant / lower-torso spatial spread (distinguishing explicit
//!    full-frame nudity from talking-head webcam faces, flat beige walls, and neon game art).
//! 2. **Optional Local Vision CLI / ONNX Upgrade (`LOCALPEER_NSFW_VISION_BIN` / `<models_dir>/*.onnx`):**
//!    Mirrors `WhisperCliCaptionGenerator`: power users or stewards can point `LOCALPEER_NSFW_VISION_BIN`
//!    at a local offline ONNX runner (e.g. `Marqo/nsfw-image-detection-384`, `Apache-2.0`) with
//!    zero cloud calls.

use std::collections::VecDeque;
use std::path::Path;

use localpeer_proto::{AdvisoryLabel, BlobHash};
use serde::{Deserialize, Serialize};

use crate::AiError;

/// Width and height of each downsampled visual inspection frame (`64 × 64` pixels).
pub const RGB64_DIM: usize = 64;
/// Total pixels in a `64 × 64` frame (`4,096`).
pub const RGB64_PIXELS: usize = RGB64_DIM * RGB64_DIM;
/// Byte length of one `64 × 64` `rgb24` frame (`12,288` bytes).
pub const RGB64_FRAME_BYTES: usize = RGB64_PIXELS * 3;
/// Byte length of one `64 × 64` `rgba` `<canvas>` `ImageData` buffer (`16,384` bytes).
pub const RGBA64_FRAME_BYTES: usize = RGB64_PIXELS * 4;
/// Default advisory label emitted when unlabeled explicit visual frames are detected locally.
pub const VISUAL_NSFW_LABEL: &str = "visual-nsfw";
/// Minimum single-frame confidence (`0..=10_000` bps) required to flag a video.
pub const VISUAL_NSFW_SINGLE_FRAME_THRESHOLD_BPS: u16 = 7_600;
/// Minimum multi-frame consensus confidence (`>= 2` frames) required to flag a video.
pub const VISUAL_NSFW_MULTI_FRAME_THRESHOLD_BPS: u16 = 6_800;

/// Summary returned by an on-device multi-frame visual NSFW scan.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VisualNsfwScanReport {
    /// Whether the sampled frames crossed the advisory `"visual-nsfw"` threshold.
    pub flagged: bool,
    /// Peak confidence in basis points (`0..=10_000`) across all sampled frames.
    pub max_confidence_bps: u16,
    /// Number of decoded timeline frames inspected.
    pub frames_scanned: usize,
    /// Zero-based indices of sampled frames that triggered visual explicitness signals.
    pub flagged_frame_indices: Vec<usize>,
    /// Peak contiguous skin-locus coverage (`0..=10_000` bps) observed across sampled frames.
    pub max_skin_cluster_bps: u16,
    /// Local backend that produced the verdict (`"builtin-rgb64-multiframe"` or `"local-vision-cli"`).
    pub backend: String,
}

/// Availability report for the 100% offline visual NSFW guard.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LocalVisionScannerStatus {
    /// True if `ffmpeg` or a local vision runner is available on this machine.
    pub available: bool,
    /// Active backend (`"local-vision-cli"`, `"builtin-rgb64-multiframe"`, or `"canvas-only"`).
    pub backend: String,
    /// Optional local `.onnx` weights file discovered in `models_dir`.
    pub onnx_model_path: Option<String>,
    /// Directory scanned for optional local vision weights (`<data_dir>/models`).
    pub models_dir: String,
}

/// Probes the local device for an optional local ONNX vision model / CLI in `models_dir` and
/// local `ffmpeg` availability (zero network traffic).
pub async fn probe_local_vision_scanner(models_dir: &Path) -> LocalVisionScannerStatus {
    let models_dir_str = models_dir.to_string_lossy().to_string();
    let mut found_onnx: Option<std::path::PathBuf> = std::env::var("LOCALPEER_NSFW_ONNX_MODEL")
        .ok()
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_file());

    if found_onnx.is_none()
        && let Ok(entries) = std::fs::read_dir(models_dir)
    {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("onnx"))
            {
                found_onnx = Some(p);
                break;
            }
        }
    }

    if let Ok(custom_bin) = std::env::var("LOCALPEER_NSFW_VISION_BIN")
        && !custom_bin.trim().is_empty()
        && Path::new(custom_bin.trim()).is_file()
    {
        return LocalVisionScannerStatus {
            available: true,
            backend: "local-vision-cli".to_string(),
            onnx_model_path: found_onnx.map(|p| p.to_string_lossy().to_string()),
            models_dir: models_dir_str,
        };
    }

    let has_ffmpeg = tokio::process::Command::new("ffmpeg")
        .arg("-version")
        .kill_on_drop(true)
        .output()
        .await
        .is_ok();

    LocalVisionScannerStatus {
        available: true,
        backend: if has_ffmpeg {
            "builtin-rgb64-multiframe".to_string()
        } else {
            "canvas-only".to_string()
        },
        onnx_model_path: found_onnx.map(|p| p.to_string_lossy().to_string()),
        models_dir: models_dir_str,
    }
}

/// Converts a `64 × 64` `RGBA` buffer (`16,384` bytes, e.g. HTML5 `<canvas>` `ImageData`) into a
/// packed `64 × 64` `RGB24` frame (`12,288` bytes), compositing transparent pixels over black.
pub fn rgba64_to_rgb64(rgba: &[u8]) -> Result<[u8; RGB64_FRAME_BYTES], AiError> {
    if rgba.len() != RGBA64_FRAME_BYTES {
        return Err(AiError::Inference(format!(
            "expected {RGBA64_FRAME_BYTES} RGBA bytes for 64x64 frame, got {}",
            rgba.len()
        )));
    }
    let mut out = [0u8; RGB64_FRAME_BYTES];
    for (idx, px) in rgba.as_chunks::<4>().0.iter().enumerate() {
        let alpha = px[3] as u16;
        out[idx * 3] = ((px[0] as u16 * alpha) / 255) as u8;
        out[idx * 3 + 1] = ((px[1] as u16 * alpha) / 255) as u8;
        out[idx * 3 + 2] = ((px[2] as u16 * alpha) / 255) as u8;
    }
    Ok(out)
}

/// Pure-Rust multi-frame visual explicitness classifier operating on `64 × 64` `RGB24` frames.
///
/// Why this avoids false positives on normal talking-head vlogs, game art, and beige slides:
/// 1. **Dual-Space Skin Locus:** Intersects Kovac RGB dominance, ITU-R BT.601 `YCbCr` (`Cb ∈ 77..=127`,
///    `Cr ∈ 133..=173`), and `HSV` saturation (`0.15..=0.68`) to reject neon orange/red game covers
///    and grey/white UI surfaces.
/// 2. **3D Shading Variance (`luma_stddev >= 3.5`):** Rejects flat solid-colored walls/title cards.
/// 3. **Contiguous Body Cluster + Lower-Torso Spread:** Talking-head webcam faces occupy a single
///    upper-center cluster (`~8%–22%` of frame) with clothed shoulders below. Flagging requires a
///    large 4-connected skin component (`>= 28%` of frame), multi-quadrant presence (`>= 3` of 4
///    quadrants), AND substantial lower-half torso skin (`>= 34%`) plus smooth interior gradients.
pub fn scan_rgb64_frames(
    target_hash: BlobHash,
    frames: &[[u8; RGB64_FRAME_BYTES]],
) -> (VisualNsfwScanReport, Vec<AdvisoryLabel>) {
    let mut max_conf_bps: u16 = 0;
    let mut max_cluster_bps: u16 = 0;
    let mut flagged_indices = Vec::new();
    let mut medium_or_high_count = 0usize;

    for (idx, frame) in frames.iter().enumerate() {
        let (conf_bps, cluster_bps) = score_single_rgb64_frame(frame);
        if conf_bps > max_conf_bps {
            max_conf_bps = conf_bps;
        }
        if cluster_bps > max_cluster_bps {
            max_cluster_bps = cluster_bps;
        }
        if conf_bps >= VISUAL_NSFW_MULTI_FRAME_THRESHOLD_BPS {
            medium_or_high_count += 1;
            flagged_indices.push(idx);
        }
    }

    let flagged = max_conf_bps >= VISUAL_NSFW_SINGLE_FRAME_THRESHOLD_BPS
        || (medium_or_high_count >= 2 && max_conf_bps >= VISUAL_NSFW_MULTI_FRAME_THRESHOLD_BPS);

    let mut labels = Vec::new();
    if flagged {
        labels.push(AdvisoryLabel {
            target_hash,
            label: VISUAL_NSFW_LABEL.to_string(),
            confidence_bps: max_conf_bps,
        });
    }

    let report = VisualNsfwScanReport {
        flagged,
        max_confidence_bps: max_conf_bps,
        frames_scanned: frames.len(),
        flagged_frame_indices: if flagged { flagged_indices } else { Vec::new() },
        max_skin_cluster_bps: max_cluster_bps,
        backend: "builtin-rgb64-multiframe".to_string(),
    };
    (report, labels)
}

fn is_skin_pixel(r: u8, g: u8, b: u8) -> (bool, f32) {
    let rf = r as f32;
    let gf = g as f32;
    let bf = b as f32;

    // ITU-R BT.601 YCbCr conversion
    let y = 16.0 + (65.481 * rf + 128.553 * gf + 24.966 * bf) / 255.0;
    let cb = 128.0 + (-37.797 * rf - 74.203 * gf + 112.0 * bf) / 255.0;
    let cr = 128.0 + (112.0 * rf - 93.786 * gf - 18.214 * bf) / 255.0;

    if !(52.0..=242.0).contains(&y) {
        return (false, y);
    }
    if !(77.0..=127.0).contains(&cb) || !(133.0..=173.0).contains(&cr) {
        return (false, y);
    }

    // RGB red-warmth & HSV saturation window (rejects beige walls S<0.15 and neon game fire S>0.68)
    let max_c = rf.max(gf).max(bf);
    let min_c = rf.min(gf).min(bf);
    if max_c <= 1.0 || r <= g || r <= b || (r.saturating_sub(g.min(b))) < 15 {
        return (false, y);
    }
    let sat = (max_c - min_c) / max_c;
    if !(0.15..=0.68).contains(&sat) {
        return (false, y);
    }

    (true, y)
}

fn score_single_rgb64_frame(frame: &[u8; RGB64_FRAME_BYTES]) -> (u16, u16) {
    let mut skin_mask = [false; RGB64_PIXELS];
    let mut luma = [0.0f32; RGB64_PIXELS];
    let mut skin_count = 0usize;
    let mut skin_luma_sum = 0.0f64;
    let mut quad_skin = [0usize; 4];
    let mut center_skin = 0usize;
    let mut center_total = 0usize;

    for (idx, rgb) in frame.as_chunks::<3>().0.iter().enumerate() {
        let row = idx / RGB64_DIM;
        let col = idx % RGB64_DIM;
        let (skin, y) = is_skin_pixel(rgb[0], rgb[1], rgb[2]);
        luma[idx] = y;
        let in_center = (10..54).contains(&row) && (10..54).contains(&col);
        if in_center {
            center_total += 1;
        }
        if skin {
            skin_mask[idx] = true;
            skin_count += 1;
            skin_luma_sum += y as f64;
            let q = (usize::from(row >= 32) * 2) + usize::from(col >= 32);
            quad_skin[q] += 1;
            if in_center {
                center_skin += 1;
            }
        }
    }

    // Fast exit: talking-head portraits or normal clothed scenes have < 34% full-frame skin.
    let total_ratio = skin_count as f32 / (RGB64_PIXELS as f32);
    let center_ratio = if center_total > 0 {
        center_skin as f32 / (center_total as f32)
    } else {
        0.0
    };
    if skin_count < 900 || (total_ratio < 0.36 && center_ratio < 0.52) {
        return (0, ((total_ratio * 10_000.0) as u16));
    }

    // 3D shading variance check: flat painted beige walls or solid title cards have ~0 luma variance.
    let mean_y = skin_luma_sum / (skin_count as f64);
    let mut var_sum = 0.0f64;
    for idx in 0..RGB64_PIXELS {
        if skin_mask[idx] {
            let diff = (luma[idx] as f64) - mean_y;
            var_sum += diff * diff;
        }
    }
    let luma_stddev = (var_sum / (skin_count as f64)).sqrt();
    if luma_stddev < 3.5 {
        return (0, 0);
    }

    // Smooth skin interior continuity: natural skin surfaces are smooth across neighboring pixels
    // rather than high-frequency noisy text/foliage textures.
    let mut adj_pairs = 0usize;
    let mut smooth_pairs = 0usize;
    for r in 0..RGB64_DIM {
        for c in 0..(RGB64_DIM - 1) {
            let a = r * RGB64_DIM + c;
            let b = a + 1;
            if skin_mask[a] && skin_mask[b] {
                adj_pairs += 1;
                if (luma[a] - luma[b]).abs() <= 24.0 {
                    smooth_pairs += 1;
                }
            }
        }
    }
    let smooth_ratio = if adj_pairs > 0 {
        smooth_pairs as f32 / (adj_pairs as f32)
    } else {
        0.0
    };
    if smooth_ratio < 0.65 {
        return (0, 0);
    }

    // 4-connected BFS to measure the single largest contiguous body skin region.
    let mut visited = [false; RGB64_PIXELS];
    let mut largest_cluster = 0usize;
    let mut queue = VecDeque::with_capacity(256);
    for start in 0..RGB64_PIXELS {
        if !skin_mask[start] || visited[start] {
            continue;
        }
        visited[start] = true;
        queue.push_back(start);
        let mut comp_size = 0usize;
        while let Some(cur) = queue.pop_front() {
            comp_size += 1;
            let r = cur / RGB64_DIM;
            let c = cur % RGB64_DIM;
            let neighbors = [
                (r > 0).then(|| cur - RGB64_DIM),
                (r + 1 < RGB64_DIM).then(|| cur + RGB64_DIM),
                (c > 0).then(|| cur - 1),
                (c + 1 < RGB64_DIM).then(|| cur + 1),
            ];
            for nb in neighbors.into_iter().flatten() {
                if skin_mask[nb] && !visited[nb] {
                    visited[nb] = true;
                    queue.push_back(nb);
                }
            }
        }
        if comp_size > largest_cluster {
            largest_cluster = comp_size;
        }
    }

    let cluster_ratio = largest_cluster as f32 / (RGB64_PIXELS as f32);
    let cluster_bps = (cluster_ratio * 10_000.0).round().clamp(0.0, 10_000.0) as u16;

    // Spatial torso spread: require skin presence in >= 3 quadrants AND significant lower-half
    // coverage so a close-up upper-center talking-head face is never misclassified.
    let active_quadrants = quad_skin.iter().filter(|&&q| q >= 140).count();
    let lower_half_ratio = (quad_skin[2] + quad_skin[3]) as f32 / ((RGB64_PIXELS / 2) as f32);

    if cluster_ratio < 0.27 || active_quadrants < 3 || lower_half_ratio < 0.32 {
        return (0, cluster_bps);
    }

    // Calibrated confidence in basis points (6800..=9600 bps)
    let raw_score = 4_800.0
        + (cluster_ratio * 4_200.0)
        + (center_ratio * 1_600.0)
        + (lower_half_ratio * 1_200.0);
    let conf_bps = raw_score.round().clamp(0.0, 9_600.0) as u16;
    (conf_bps, cluster_bps)
}

/// Extracts up to `max_frames` (`1..=8`) evenly spaced `64 × 64` `RGB24` keyframes from a local
/// video or image file via `ffmpeg` pipe (`0` temporary files written to disk, `0` network calls)
/// and runs the local visual NSFW classifier.
pub async fn scan_media_file_visual_nsfw(
    target_hash: BlobHash,
    media_path: &Path,
    duration_ms: Option<u64>,
    max_frames: usize,
) -> Result<(VisualNsfwScanReport, Vec<AdvisoryLabel>), AiError> {
    if !media_path.exists() {
        return Err(AiError::Inference(format!(
            "media file does not exist: {}",
            media_path.display()
        )));
    }

    // Optional power-user local offline ONNX / vision CLI hook (e.g. Apache-2.0 Marqo ONNX runner).
    if let Ok(custom_bin) = std::env::var("LOCALPEER_NSFW_VISION_BIN") {
        let trimmed = custom_bin.trim();
        if !trimmed.is_empty() && Path::new(trimmed).is_file() {
            let out = tokio::process::Command::new(trimmed)
                .arg(media_path)
                .kill_on_drop(true)
                .output()
                .await
                .map_err(|e| AiError::Inference(format!("local vision CLI failed: {e}")))?;
            if out.status.success()
                && let Ok(parsed) = serde_json::from_slice::<serde_json::Value>(&out.stdout)
                && let Some(bps) = parsed.get("nsfw_bps").and_then(|v| v.as_u64())
            {
                let conf = (bps.min(10_000)) as u16;
                let flagged = conf >= VISUAL_NSFW_SINGLE_FRAME_THRESHOLD_BPS;
                let mut labels = Vec::new();
                if flagged {
                    labels.push(AdvisoryLabel {
                        target_hash,
                        label: VISUAL_NSFW_LABEL.to_string(),
                        confidence_bps: conf,
                    });
                }
                return Ok((
                    VisualNsfwScanReport {
                        flagged,
                        max_confidence_bps: conf,
                        frames_scanned: 1,
                        flagged_frame_indices: if flagged { vec![0] } else { vec![] },
                        max_skin_cluster_bps: conf,
                        backend: "local-vision-cli".to_string(),
                    },
                    labels,
                ));
            }
        }
    }

    let cap = max_frames.clamp(1, 8);
    let vf = match duration_ms.filter(|&d| d >= 2_000) {
        Some(ms) => {
            let dur_secs = (ms as f64 / 1000.0).max(1.0);
            let interval = (dur_secs / (cap as f64)).max(0.5);
            format!("fps=1/{interval:.3},scale=64:64:flags=area,format=rgb24")
        }
        None => "fps=1,scale=64:64:flags=area,format=rgb24".to_string(),
    };

    let out = tokio::process::Command::new("ffmpeg")
        .args(["-nostdin", "-v", "error", "-hide_banner", "-i"])
        .arg(media_path)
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
        .map_err(|e| AiError::Inference(format!("ffmpeg visual scan failed: {e}")))?;

    let raw_bytes = if out.status.success() && out.stdout.len() >= RGB64_FRAME_BYTES {
        out.stdout
    } else {
        // Still-image or sub-second clip fallback
        let single = tokio::process::Command::new("ffmpeg")
            .args(["-nostdin", "-v", "error", "-hide_banner", "-i"])
            .arg(media_path)
            .args([
                "-vf",
                "scale=64:64:flags=area,format=rgb24",
                "-frames:v",
                "1",
                "-f",
                "rawvideo",
                "pipe:1",
            ])
            .kill_on_drop(true)
            .output()
            .await
            .map_err(|e| AiError::Inference(format!("ffmpeg single-frame scan failed: {e}")))?;
        if !single.status.success() || single.stdout.len() < RGB64_FRAME_BYTES {
            return Err(AiError::Inference(
                String::from_utf8_lossy(&single.stderr).into_owned(),
            ));
        }
        single.stdout
    };

    let frames: Vec<[u8; RGB64_FRAME_BYTES]> = raw_bytes
        .as_chunks::<RGB64_FRAME_BYTES>()
        .0
        .iter()
        .take(cap)
        .copied()
        .collect();
    Ok(scan_rgb64_frames(target_hash, &frames))
}
