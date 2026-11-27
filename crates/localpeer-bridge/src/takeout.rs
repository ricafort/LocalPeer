//! Offline Google Takeout `.zip` archive importer (`Takeout/YouTube and YouTube Music/...`).

use std::fs::File;
use std::io;
use std::path::{Component, Path, PathBuf};

use zip::ZipArchive;

use crate::{BridgeError, TakeoutImportReport, TakeoutImporter};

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

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| BridgeError::InvalidFormat(format!("read zip entry {i}: {e}")))?;
        if entry.is_dir() {
            continue;
        }
        let Some(safe_rel) = sanitize_zip_path(entry.name()) else {
            // Security: strictly skip zip-slip traversal paths (`..` or root prefixes).
            continue;
        };

        let normalized = safe_rel.to_string_lossy().replace('\\', "/");
        let lower = normalized.to_ascii_lowercase();
        let Some(file_name) = safe_rel.file_name().map(|n| n.to_os_string()) else {
            continue;
        };

        if lower.contains("/videos/") {
            let dest = videos_out.join(&file_name);
            let mut out = File::create(&dest)?;
            io::copy(&mut entry, &mut out)?;
            if is_video_extension(&lower) {
                report.videos_imported += 1;
            }
        } else if lower.contains("/playlists/") && lower.ends_with(".json") {
            let dest = playlists_out.join(&file_name);
            let mut out = File::create(&dest)?;
            io::copy(&mut entry, &mut out)?;
            report.playlists_imported += 1;
        } else if lower.ends_with("subscriptions.csv") {
            let mut csv_bytes = Vec::new();
            io::Read::read_to_end(&mut entry, &mut csv_bytes)?;
            let dest = subs_out.join(&file_name);
            std::fs::write(&dest, &csv_bytes)?;
            let parsed = crate::subscriptions::parse_takeout_csv(&csv_bytes)?;
            report.subscriptions_imported += parsed.len();
        }
    }

    Ok(report)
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
