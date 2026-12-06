//! Importer integration tests: generated WAV fixtures, dedupe, fallback names.

use std::io::Write;
use std::path::Path;

use model::config::AppPaths;
use model::db;
use model::importer::ImportManager;

/// Writes a tiny valid WAV file (PCM, 8-bit mono, `seconds` of silence).
fn write_wav(path: &Path, seconds: u32) {
    let sample_rate: u32 = 8000;
    let data_len = sample_rate * seconds;
    let mut file = std::fs::File::create(path).unwrap();

    let mut header = Vec::new();
    header.extend_from_slice(b"RIFF");
    header.extend_from_slice(&(36 + data_len).to_le_bytes());
    header.extend_from_slice(b"WAVE");
    header.extend_from_slice(b"fmt ");
    header.extend_from_slice(&16u32.to_le_bytes());
    header.extend_from_slice(&1u16.to_le_bytes()); // PCM
    header.extend_from_slice(&1u16.to_le_bytes()); // mono
    header.extend_from_slice(&sample_rate.to_le_bytes());
    header.extend_from_slice(&sample_rate.to_le_bytes());
    header.extend_from_slice(&1u16.to_le_bytes());
    header.extend_from_slice(&8u16.to_le_bytes());
    header.extend_from_slice(b"data");
    header.extend_from_slice(&data_len.to_le_bytes());
    file.write_all(&header).unwrap();
    file.write_all(&vec![128u8; data_len as usize]).unwrap();
}

fn temp_paths(tag: &str) -> AppPaths {
    let dir = std::env::temp_dir().join(format!(
        "audify-import-{}-{}-{}",
        tag,
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    AppPaths::build(dir)
}

async fn run_import(paths: &AppPaths, source: &Path) -> model::models::ImportJob {
    let pool = db::create_pool(paths).await.unwrap();
    let manager = ImportManager::new(pool.clone(), paths.clone());
    let job = manager.start(&source.display().to_string()).await.unwrap();

    // Poll until the job finishes (the importer runs on a spawned task).
    for _ in 0..200 {
        let job = model::repo::imports::get_job(&pool, job.id).await.unwrap();
        if !job.is_active() {
            return job;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("import did not finish in time");
}

#[tokio::test]
async fn imports_wav_files_with_fallback_names() {
    let paths = temp_paths("basic");
    let source = paths.data_dir.join("source");
    std::fs::create_dir_all(source.join("nested")).unwrap();
    write_wav(&source.join("song.wav"), 1);
    write_wav(&source.join("nested").join("other.wav"), 2);
    write_wav(&source.join("ignored.txt"), 1);

    let job = run_import(&paths, &source).await;
    assert_eq!(job.status, "done");
    assert_eq!(job.total, 2);
    assert_eq!(job.imported, 2);
    assert_eq!(job.failed, 0);

    let pool = db::create_pool(&paths).await.unwrap();
    let tracks = model::repo::library::list_tracks(&pool, 10, 0).await.unwrap();
    assert_eq!(tracks.tracks.len(), 2);

    // Fallback names: unknown artist, "Синглы" album, title = file stem.
    let song = tracks.tracks.iter().find(|t| t.title == "song").unwrap();
    assert_eq!(song.artist_name, "Неизвестный артист");
    assert_eq!(song.album_title.as_deref(), Some("Синглы"));

    // The media was copied into the library.
    let copied = std::fs::read_dir(&paths.media_dir).unwrap().count();
    assert_eq!(copied, 2);
}

#[tokio::test]
async fn duplicate_files_are_skipped() {
    let paths = temp_paths("dedupe");
    let source = paths.data_dir.join("source");
    std::fs::create_dir_all(&source).unwrap();
    write_wav(&source.join("a.wav"), 1);

    let job = run_import(&paths, &source).await;
    assert_eq!(job.status, "done");
    assert_eq!(job.imported, 1);

    // Same content under a different name: same BLAKE3 hash → both files skipped.
    write_wav(&source.join("b.wav"), 1);
    let job = run_import(&paths, &source).await;
    assert_eq!(job.status, "done");
    assert_eq!(job.skipped, 2);
    assert_eq!(job.imported, 0);

    let pool = db::create_pool(&paths).await.unwrap();
    let tracks = model::repo::library::list_tracks(&pool, 10, 0).await.unwrap();
    assert_eq!(tracks.tracks.len(), 1);
}

#[tokio::test]
async fn scan_filters_hidden_dirs_and_extensions() {
    let paths = temp_paths("scan");
    let source = paths.data_dir.join("source");
    std::fs::create_dir_all(source.join(".hidden")).unwrap();
    std::fs::create_dir_all(source.join("$RECYCLE.BIN")).unwrap();
    write_wav(&source.join("ok.wav"), 1);
    write_wav(&source.join(".hidden").join("secret.wav"), 1);
    write_wav(&source.join("$RECYCLE.BIN").join("junk.wav"), 1);
    std::fs::write(source.join("readme.txt"), b"x").unwrap();

    let cancel = std::sync::atomic::AtomicBool::new(false);
    let entries = model::importer::scan::scan_audio_files(&source, &cancel).unwrap();
    assert_eq!(entries.len(), 1);
    assert!(entries[0].path.ends_with("ok.wav"));
}

#[tokio::test]
async fn start_rejects_missing_folder() {
    let paths = temp_paths("missing");
    let pool = db::create_pool(&paths).await.unwrap();
    let manager = ImportManager::new(pool, paths.clone());
    let missing = paths.data_dir.join("nope");
    let err = manager.start(&missing.display().to_string()).await.unwrap_err();
    assert!(matches!(err, model::error::AppError::InvalidInput(_)));
}
