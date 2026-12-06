use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use tracing::warn;

/// One audio file found during the scan phase.
#[derive(Debug, Clone)]
pub struct ScanEntry {
    pub path: PathBuf,
}

/// Walks `root` collecting supported audio files, skipping hidden and service
/// directories. Cancellation is checked between entries, so the scan itself stops
/// quickly even for huge trees.
pub fn scan_audio_files(
    root: &Path,
    cancel: &AtomicBool,
) -> Result<Vec<ScanEntry>, std::io::Error> {
    let mut out = Vec::new();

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
        if !is_audio_file(entry.path()) {
            continue;
        }

        out.push(ScanEntry { path: entry.into_path() });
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
