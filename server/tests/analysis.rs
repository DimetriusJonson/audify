//! Background analysis integration test: import → worker pool → features row.

use std::io::Write;
use std::path::Path;

use server::config::AppPaths;
use server::db;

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
        std::sync::Arc::new(server::analysis::AnalysisManager::new(pool.clone(), paths.clone()));
    let identification = std::sync::Arc::new(server::identification::IdentificationManager::new(
        pool.clone(),
        paths.clone(),
    ));
    let importer = server::importer::ImportManager::new(
        pool.clone(),
        paths.clone(),
        analysis.clone(),
        identification,
    );
    let job = importer.start(&source.display().to_string()).await.unwrap();

    // Wait for the import to finish.
    for _ in 0..400 {
        let job = server::repo::imports::get_job(&pool, job.id).await.unwrap();
        if !job.is_active() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }

    // Startup recovery path: stale rows reset, backfill job created, workers run.
    analysis.resume().await.unwrap();

    // The track must reach a terminal analyzed state.
    let mut status =
        server::repo::analysis::status_counts(&pool, server::analysis::ANALYSIS_VERSION)
            .await
            .unwrap();
    for _ in 0..400 {
        if status.pending == 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        status = server::repo::analysis::status_counts(&pool, server::analysis::ANALYSIS_VERSION)
            .await
            .unwrap();
    }

    assert_eq!(status.total, 1);
    assert_eq!(status.done, 1, "трек не был проанализирован: {status:?}");
    assert_eq!(status.pending, 0);
    assert_eq!(status.failed, 0);

    // Features were actually written (silent WAV → tags parsed, duration saved).
    let features = server::repo::analysis::get_features(&pool, 1).await.unwrap().unwrap();
    assert_eq!(features.status, "done");
    assert!(features.duration_analyzed_ms.unwrap() > 0);
}

/// Bug report: after "Переанализировать" the analysis finishes, but the job
/// (and therefore the UI) still shows it running. Reproduces the whole flow:
/// import → initial analysis → forced re-analysis of the entire library.
#[tokio::test]
async fn forced_reanalysis_job_reaches_done() {
    let paths = temp_paths("force");
    let source = paths.data_dir.join("source");
    std::fs::create_dir_all(&source).unwrap();
    for i in 0..3 {
        // Different length per file: identical files share a hash and the
        // importer would deduplicate them into one track.
        write_wav(&source.join(format!("song{i}.wav")), 1 + i);
    }

    let pool = db::create_pool(&paths).await.unwrap();
    let analysis =
        std::sync::Arc::new(server::analysis::AnalysisManager::new(pool.clone(), paths.clone()));
    let identification = std::sync::Arc::new(server::identification::IdentificationManager::new(
        pool.clone(),
        paths.clone(),
    ));
    let importer = server::importer::ImportManager::new(
        pool.clone(),
        paths.clone(),
        analysis.clone(),
        identification,
    );
    let job = importer.start(&source.display().to_string()).await.unwrap();

    for _ in 0..400 {
        let job = server::repo::imports::get_job(&pool, job.id).await.unwrap();
        if !job.is_active() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }

    // The import-triggered analysis must drain first.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        let counts =
            server::repo::analysis::status_counts(&pool, server::analysis::ANALYSIS_VERSION)
                .await
                .unwrap();
        if counts.pending == 0 && counts.done == 3 {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "initial analysis stuck: {counts:?}");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(
        server::repo::analysis::active_job(&pool).await.unwrap().is_none(),
        "initial analysis job never finished"
    );

    // «Переанализировать»: force the whole library again.
    let job = analysis.start("manual", &[], true).await.unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let job = loop {
        let job = server::repo::analysis::get_job(&pool, job.id).await.unwrap();
        if !job.is_active() {
            break job;
        }
        assert!(std::time::Instant::now() < deadline, "re-analysis job stuck: {job:?}");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    };
    assert_eq!(job.status, "done", "re-analysis job ended as {:?}", job.status);

    let counts = server::repo::analysis::status_counts(&pool, server::analysis::ANALYSIS_VERSION)
        .await
        .unwrap();
    assert_eq!(counts.pending, 0, "backlog not drained: {counts:?}");
    assert!(server::repo::analysis::active_job(&pool).await.unwrap().is_none());
}

/// CODE_REVIEW №4: locked `pending`/`running` rows must be reported in their
/// own `locked` counter and must not inflate the worker `pending` backlog.
#[tokio::test]
async fn status_counts_splits_locked_from_pending() {
    let paths = temp_paths("counts");
    let pool = db::create_pool(&paths).await.unwrap();

    sqlx::query("INSERT INTO artists (name) VALUES ('Артист')").execute(&pool).await.unwrap();
    let artist_id: (i64,) = sqlx::query_as("SELECT id FROM artists WHERE name = 'Артист'")
        .fetch_one(&pool)
        .await
        .unwrap();

    // (status, locked) pairs covering every counter.
    let rows = [
        ("pending", 0i64),
        ("running", 0),
        ("pending", 1),
        ("running", 1),
        ("done", 0),
        ("failed", 0),
    ];
    for (i, (status, locked)) in rows.into_iter().enumerate() {
        let path = format!("/tmp/counts/{i}.mp3");
        let track_id: i64 = sqlx::query_scalar(
            "INSERT INTO tracks (artist_id, title, path, file_hash, duration_ms, added_at)
             VALUES (?, ?, ?, ?, 180000, '2026-01-01T00:00:00')
             RETURNING id",
        )
        .bind(artist_id.0)
        .bind(format!("Трек {i}"))
        .bind(&path)
        .bind(&path)
        .fetch_one(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO track_analysis (track_id, status, version, locked)
                     VALUES (?, ?, ?, ?)",
        )
        .bind(track_id)
        .bind(status)
        .bind(server::analysis::ANALYSIS_VERSION)
        .bind(locked)
        .execute(&pool)
        .await
        .unwrap();
    }

    let status = server::repo::analysis::status_counts(&pool, server::analysis::ANALYSIS_VERSION)
        .await
        .unwrap();
    assert_eq!(status.total, 6);
    assert_eq!(status.pending, 2, "locked rows must not count as pending");
    assert_eq!(status.locked, 2);
    assert_eq!(status.done, 1);
    assert_eq!(status.failed, 1);
    assert_eq!(status.skipped, 0);
}
