use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use tracing::warn;

/// One audio file found during the scan phase.
#[derive(Debug, Clone)]
pub struct ScanEntry {
    pub path: PathBuf,
}

/// Scan outcome: the audio files to import plus the image files that may serve as
/// album covers, grouped by the folder they live in.
#[derive(Debug, Default)]
pub struct ScanResult {
    pub audio: Vec<ScanEntry>,
    /// Folder path → image files inside it, sorted by file name so that "the first
    /// one in order" is deterministic.
    pub images: HashMap<PathBuf, Vec<PathBuf>>,
}

/// Walks `root` collecting supported audio files and image sidecars, skipping hidden
/// and service directories. Cancellation is checked between entries, so the scan
/// itself stops quickly even for huge trees.
pub fn scan_tree(root: &Path, cancel: &AtomicBool) -> Result<ScanResult, std::io::Error> {
    let mut out = ScanResult::default();

    for entry in walkdir::WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| !is_hidden_or_service(e))
    {
        if cancel.load(Ordering::Relaxed) {
            break;
        }

        let entry = match entry {
            Ok(e) => e,
            Err(err) => {
                warn!(error = %err, path = %root.display(), "scan: entry skipped");
                continue;
            }
        };

        if !entry.file_type().is_file() {
            continue;
        }

        let path = entry.into_path();
        if is_audio_file(&path) {
            out.audio.push(ScanEntry { path });
        } else if is_image_file(&path) {
            let dir = path.parent().unwrap_or(Path::new("")).to_path_buf();
            out.images.entry(dir).or_default().push(path);
        }
    }

    for images in out.images.values_mut() {
        images.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    }

    Ok(out)
}

fn is_hidden_or_service(entry: &walkdir::DirEntry) -> bool {
    let name = entry.file_name().to_string_lossy();
    if name.starts_with('.') {
        return true;
    }
    // Service folders that should never hold user music.
    matches!(
        name.as_ref(),
        "$RECYCLE.BIN" | "System Volume Information" | "node_modules" | "target"
    )
}

pub fn is_audio_file(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    super::AUDIO_EXTS.iter().any(|candidate| ext.eq_ignore_ascii_case(candidate))
}

/// Image files sitting next to the audio may be album artwork (see `super::covers`).
pub fn is_image_file(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    super::IMAGE_EXTS.iter().any(|candidate| ext.eq_ignore_ascii_case(candidate))
}
