//! Background analysis integration test: import → worker pool → features row.

use std::io::Write;
use std::path::Path;

use model::config::AppPaths;
use model::db;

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
        "audify-analysis-{}-{}-{}",
        tag,
        std::process::id(),
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
    ));
    AppPaths::build(dir)
}

#[tokio::test]
async fn imported_track_gets_analyzed() {
    let paths = temp_paths("basic");
    let source = paths.data_dir.join("source");
    std::fs::create_dir_all(&source).unwrap();
    write_wav(&source.join("song.wav"), 2);

    let pool = db::create_pool(&paths).await.unwrap();
    let analysis =
        std::sync::Arc::new(model::analysis::AnalysisManager::new(pool.clone(), paths.clone()));
    let importer = model::importer::ImportManager::new(pool.clone(), paths.clone(), analysis.clone());
    let job = importer.start(&source.display().to_string()).await.unwrap();

    // Wait for the import to finish.
    for _ in 0..400 {
        let job = model::repo::imports::get_job(&pool, job.id).await.unwrap();
        if !job.is_active() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }

    // Startup recovery path: stale rows reset, backfill job created, workers run.
    analysis.resume().await.unwrap();

    // The track must reach a terminal analyzed state.
    let mut status = model::repo::analysis::status_counts(
        &pool,
        model::analysis::ANALYSIS_VERSION,
    )
    .await
    .unwrap();
    for _ in 0..400 {
        if status.pending == 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        status = model::repo::analysis::status_counts(
            &pool,
            model::analysis::ANALYSIS_VERSION,
        )
        .await
        .unwrap();
    }

    assert_eq!(status.total, 1);
    assert_eq!(
        status.done, 1,
        "трек не был проанализирован: {status:?}"
    );
    assert_eq!(status.pending, 0);
    assert_eq!(status.failed, 0);

    // Features were actually written (silent WAV → tags parsed, duration saved).
    let features = model::repo::analysis::get_features(&pool, 1).await.unwrap().unwrap();
    assert_eq!(features.status, "done");
    assert!(features.duration_analyzed_ms.unwrap() > 0);
}
