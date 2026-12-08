//! Smart playlist generation tests: the filter ladder (CODE_REVIEW №1),
//! the feature-fit weight (№2) and the per-artist cap fallback (№3).

use chrono::{DateTime, Local, TimeZone, Utc};

use model::db;
use model::repo::smart::{Candidate, FilterLevel};
use model::smart::{generate, presets};

async fn pool() -> db::DbPool {
    db::create_temp_pool("smart").await
}

/// A fixed afternoon moment, so tests do not depend on wall time.
fn at() -> DateTime<Local> {
    Utc.with_ymd_and_hms(2026, 1, 1, 14, 0, 0).unwrap().into()
}

/// Inserts one analyzed track for `artist` with features spread over [0,1].
async fn add_track(
    pool: &db::DbPool,
    artist: &str,
    title: &str,
    energy: f64,
    valence: f64,
    dance: f64,
) {
    sqlx::query("INSERT OR IGNORE INTO artists (name) VALUES (?)")
        .bind(artist)
        .execute(pool)
        .await
        .unwrap();
    let artist_id: (i64,) = sqlx::query_as("SELECT id FROM artists WHERE name = ?")
        .bind(artist)
        .fetch_one(pool)
        .await
        .unwrap();
    let path = format!("/tmp/{artist}/{title}.mp3");
    let track_id: i64 = sqlx::query_scalar(
        "INSERT INTO tracks (artist_id, title, path, file_hash, duration_ms, added_at)
         VALUES (?, ?, ?, ?, 180000, '2026-01-01T00:00:00')
         RETURNING id",
    )
    .bind(artist_id.0)
    .bind(title)
    .bind(&path)
    .bind(&path)
    .fetch_one(pool)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO track_analysis
            (track_id, status, version, energy, valence, danceability)
         VALUES (?, 'done', 1, ?, ?, ?)",
    )
    .bind(track_id)
    .bind(energy)
    .bind(valence)
    .bind(dance)
    .execute(pool)
    .await
    .unwrap();
}

async fn seed(pool: &db::DbPool) {
    // 60 tracks, 5 artists × 12, features spread across the whole range so
    // any feature filter excludes a proper subset.
    for a in 0..5 {
        for i in 0..12 {
            let x = (a * 12 + i) as f64 / 60.0;
            add_track(
                pool,
                &format!("Артист {}", a),
                &format!("Трек {}-{}", a, i),
                x,
                1.0 - x,
                0.5 + x / 2.0,
            )
            .await;
        }
    }
}

async fn candidates(
    pool: &db::DbPool,
    preset: &presets::Preset,
    level: FilterLevel,
) -> Vec<Candidate> {
    model::repo::smart::candidates(pool, preset, "day", model::analysis::ANALYSIS_VERSION, level)
        .await
        .unwrap()
}

/// CODE_REVIEW №1: the ladder must actually widen — every step must return at
/// least as many candidates as the previous one, for every preset.
#[tokio::test]
async fn filter_ladder_is_monotonic() {
    let pool = pool().await;
    seed(&pool).await;

    for preset in presets::all() {
        let strict = candidates(&pool, preset, FilterLevel::Strict).await;
        let no_bpm = candidates(&pool, preset, FilterLevel::NoBpm).await;
        let no_mood = candidates(&pool, preset, FilterLevel::NoMood).await;

        assert!(
            no_bpm.len() >= strict.len(),
            "preset {}: NoBpm ({}) must be ⊇ Strict ({})",
            preset.key,
            no_bpm.len(),
            strict.len()
        );
        assert!(
            no_mood.len() >= no_bpm.len(),
            "preset {}: NoMood ({}) must be ⊇ NoBpm ({})",
            preset.key,
            no_mood.len(),
            no_bpm.len()
        );
    }
}

/// CODE_REVIEW №1: `NoBpm` must not be stricter than `Strict` — the
/// candidate sets must nest by track id.
#[tokio::test]
async fn no_bpm_superset_of_strict() {
    let pool = pool().await;
    seed(&pool).await;

    for preset in presets::all() {
        let strict = candidates(&pool, preset, FilterLevel::Strict).await;
        let no_bpm = candidates(&pool, preset, FilterLevel::NoBpm).await;

        for s in &strict {
            assert!(
                no_bpm.iter().any(|c| c.id == s.id),
                "preset {}: NoBpm lost a Strict candidate {}",
                preset.key,
                s.id
            );
        }
    }
}

/// CODE_REVIEW №2: `feature_fit` must actually influence the score — with an
/// otherwise identical library, the preset's preferred features must rise.
#[tokio::test]
async fn feature_fit_changes_ordering() {
    let pool = pool().await;
    // Two tracks with identical metadata except features: one matches the
    // "workout" preset's targets, the other sits in the middle.
    add_track(&pool, "Артист", "Спортивный", 0.9, 0.9, 0.9).await;
    add_track(&pool, "Артист", "Средний", 0.5, 0.5, 0.5).await;

    let pl = generate(&pool, "workout", None, Some(42), Some(10), at()).await.unwrap();
    assert_eq!(
        pl.tracks.first().map(|t| t.track.title.as_str()),
        Some("Спортивный"),
        "feature_fit weight is ignored: workout must rank its target features first"
    );
}

/// CODE_REVIEW №3: the per-artist cap must not starve the list — a
/// single-artist library must still fill `limit`.
#[tokio::test]
async fn single_artist_fills_limit() {
    let pool = pool().await;
    for i in 0..20 {
        add_track(&pool, "Один артист", &format!("Трек {}", i), 0.5, 0.5, 0.5).await;
    }

    let preset = presets::by_key("party").unwrap();
    assert_eq!(preset.max_per_artist, 1);
    // `SmartContext` clamps the limit to ≥20, so 20 tracks must all fit.
    let pl = generate(&pool, "party", None, Some(42), Some(20), at()).await.unwrap();
    assert_eq!(
        pl.tracks.len(),
        20,
        "cap break must not starve a single-artist library: got {}",
        pl.tracks.len()
    );
}

/// The cap is honored when other artists are available.
#[tokio::test]
async fn cap_honored_with_multiple_artists() {
    let pool = pool().await;
    seed(&pool).await;

    // 60 candidates, 5 artists, limit clamped to 20: the cap must spread the
    // output over at least 4 artists instead of piling on one.
    let pl = generate(&pool, "party", None, Some(42), Some(20), at()).await.unwrap();
    let mut artists: std::collections::HashMap<i64, usize> = std::collections::HashMap::new();
    for t in &pl.tracks {
        *artists.entry(t.track.artist_id).or_default() += 1;
    }
    assert!(artists.len() >= 4, "expected diverse artists, got {artists:?}");
}

/// CODE_REVIEW №5/№6: the card's `track_count` must equal the size of the
/// playlist `generate()` actually returns — the index page used to run the
/// whole selection pipeline (and could disagree with the generated list).
#[tokio::test]
async fn preset_card_count_matches_generated_playlist() {
    let pool = pool().await;
    seed(&pool).await;

    let now = at();
    let index = model::smart::index_at(&pool, None, now).await.unwrap();
    for card in &index.presets {
        let pl = generate(&pool, &card.key, None, Some(42), None, now).await.unwrap();
        assert_eq!(
            card.track_count as usize,
            pl.tracks.len(),
            "preset {}: card count {} != generated {}",
            card.key,
            card.track_count,
            pl.tracks.len()
        );
    }
}
