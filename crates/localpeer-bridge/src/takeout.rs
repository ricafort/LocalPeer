//! Offline Google Takeout `.zip` archive importer (`Takeout/YouTube and YouTube Music/...`).

use std::fs::File;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use zip::ZipArchive;

use crate::{BridgeError, TakeoutImportReport, TakeoutImporter};

/// Decompression-bomb safety limits for Google Takeout `.zip` extraction (`W2-P0-2`).
const MAX_TAKEOUT_ENTRIES: usize = 10_000;
const MAX_TAKEOUT_VIDEO_BYTES: u64 = 8 * 1024 * 1024 * 1024; // 8 GiB per video
const MAX_TAKEOUT_JSON_BYTES: u64 = 32 * 1024 * 1024; // 32 MiB per playlist JSON
const MAX_TAKEOUT_CSV_BYTES: u64 = 16 * 1024 * 1024; // 16 MiB per subscriptions CSV
const MAX_TAKEOUT_TOTAL_BYTES: u64 = 32 * 1024 * 1024 * 1024; // 32 GiB total archive extraction

/// Streams local Google Takeout `.zip` archives into a local staging directory completely offline.
#[derive(Clone, Debug, Default)]
pub struct ZipTakeoutImporter;

impl ZipTakeoutImporter {
    /// Create a new offline Takeout `.zip` importer.
    pub fn new() -> Self {
        Self
    }
}

impl TakeoutImporter for ZipTakeoutImporter {
    async fn import_takeout_zip(
        &self,
        zip_path: &Path,
        output_dir: &Path,
    ) -> Result<TakeoutImportReport, BridgeError> {
        let zip_path = zip_path.to_path_buf();
        let output_dir = output_dir.to_path_buf();
        tokio::task::spawn_blocking(move || extract_takeout_blocking(&zip_path, &output_dir))
            .await
            .map_err(|e| BridgeError::InvalidFormat(format!("takeout task join error: {e}")))?
    }
}

fn extract_takeout_blocking(
    zip_path: &Path,
    output_dir: &Path,
) -> Result<TakeoutImportReport, BridgeError> {
    let file = File::open(zip_path)?;
    let mut archive = ZipArchive::new(file)
        .map_err(|e| BridgeError::InvalidFormat(format!("open zip archive: {e}")))?;

    let videos_out = output_dir.join("videos");
    let playlists_out = output_dir.join("playlists");
    let subs_out = output_dir.join("subscriptions");
    std::fs::create_dir_all(&videos_out)?;
    std::fs::create_dir_all(&playlists_out)?;
    std::fs::create_dir_all(&subs_out)?;

    let mut report = TakeoutImportReport::default();
    if archive.len() > MAX_TAKEOUT_ENTRIES {
        return Err(BridgeError::InvalidFormat(format!(
            "takeout zip exceeds max entry count ({} > {MAX_TAKEOUT_ENTRIES})",
            archive.len()
        )));
    }
    let mut total_extracted = 0u64;

    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|e| BridgeError::InvalidFormat(format!("read zip entry {i}: {e}")))?;
        if entry.is_dir() || entry.is_symlink() {
            continue;
        }
        let Some(safe_rel) = sanitize_zip_path(entry.name()) else {
            // Security: strictly skip zip-slip traversal paths (`..` or root prefixes).
            continue;
        };

        let normalized = safe_rel.to_string_lossy().replace('\\', "/");
        let lower = normalized.to_ascii_lowercase();
        let Some(file_name) = safe_rel.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if is_windows_reserved_name(file_name) {
            continue;
        }

        let remaining = MAX_TAKEOUT_TOTAL_BYTES.saturating_sub(total_extracted);

        if lower.contains("/videos/") {
            let limit = MAX_TAKEOUT_VIDEO_BYTES.min(remaining);
            let dest = unique_dest_path(&videos_out, file_name);
            let mut out = File::create(&dest)?;
            let mut bounded = entry.take(limit.saturating_add(1));
            let written = io::copy(&mut bounded, &mut out)?;
            if written > limit {
                drop(out);
                let _ = std::fs::remove_file(&dest);
                return Err(BridgeError::InvalidFormat(
                    "takeout video entry exceeded decompression safety cap".to_string(),
                ));
            }
            total_extracted = total_extracted.saturating_add(written);
            if is_video_extension(&lower) {
                report.videos_imported += 1;
            }
        } else if lower.contains("/playlists/") && lower.ends_with(".json") {
            let limit = MAX_TAKEOUT_JSON_BYTES.min(remaining);
            let dest = unique_dest_path(&playlists_out, file_name);
            let mut out = File::create(&dest)?;
            let mut bounded = entry.take(limit.saturating_add(1));
            let written = io::copy(&mut bounded, &mut out)?;
            if written > limit {
                drop(out);
                let _ = std::fs::remove_file(&dest);
                return Err(BridgeError::InvalidFormat(
                    "takeout playlist JSON exceeded decompression safety cap".to_string(),
                ));
            }
            total_extracted = total_extracted.saturating_add(written);
            report.playlists_imported += 1;
        } else if lower.ends_with("subscriptions.csv") {
            let limit = MAX_TAKEOUT_CSV_BYTES.min(remaining);
            let mut csv_bytes = Vec::new();
            let mut bounded = entry.take(limit.saturating_add(1));
            bounded.read_to_end(&mut csv_bytes)?;
            if csv_bytes.len() as u64 > limit {
                return Err(BridgeError::InvalidFormat(
                    "takeout subscriptions.csv exceeded decompression safety cap".to_string(),
                ));
            }
            total_extracted = total_extracted.saturating_add(csv_bytes.len() as u64);
            let dest = unique_dest_path(&subs_out, file_name);
            std::fs::write(&dest, &csv_bytes)?;
            let parsed = crate::subscriptions::parse_takeout_csv(&csv_bytes)?;
            report.subscriptions_imported += parsed.len();
        }
    }

    Ok(report)
}

/// Allocates a collision-free output filename inside `dir` so duplicate basenames in different
/// Takeout subfolders never silently overwrite each other (`W2-P1-7`).
fn unique_dest_path(dir: &Path, file_name: &str) -> PathBuf {
    let first = dir.join(file_name);
    if !first.exists() {
        return first;
    }
    let p = Path::new(file_name);
    let stem = p
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("item");
    let ext = p.extension().and_then(|e| e.to_str());
    for n in 2..=10_000usize {
        let candidate = match ext {
            Some(e) => dir.join(format!("{stem}-{n}.{e}")),
            None => dir.join(format!("{stem}-{n}")),
        };
        if !candidate.exists() {
            return candidate;
        }
    }
    first
}

fn is_windows_reserved_name(file_name: &str) -> bool {
    let stem = file_name
        .split('.')
        .next()
        .unwrap_or(file_name)
        .to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Rejects absolute paths or `..` components to prevent zip-slip directory traversal.
fn sanitize_zip_path(name: &str) -> Option<PathBuf> {
    let mut clean = PathBuf::new();
    for comp in Path::new(name).components() {
        match comp {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if clean.as_os_str().is_empty() {
        None
    } else {
        Some(clean)
    }
}

fn is_video_extension(lower_path: &str) -> bool {
    lower_path.ends_with(".mp4")
        || lower_path.ends_with(".mkv")
        || lower_path.ends_with(".webm")
        || lower_path.ends_with(".mov")
        || lower_path.ends_with(".m4v")
}
