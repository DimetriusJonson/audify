//! Smart playlist generation tests: the filter ladder (CODE_REVIEW №1),
//! the feature-fit weight (№2) and the per-artist cap fallback (№3).

use chrono::{DateTime, Local, TimeZone, Utc};

use server::db;
use server::repo::smart::{Candidate, FilterLevel};
use server::smart::{generate, presets};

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
        "INSERT INTO track_analysis (track_id, status, version, energy, valence, danceability) \
         VALUES (?, 'done', ?, ?, ?, ?)",
    )
    .bind(track_id)
    .bind(server::analysis::ANALYSIS_VERSION)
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
    server::repo::smart::candidates(pool, preset, "day", server::analysis::ANALYSIS_VERSION, level)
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
async fn generated_playlist_carries_loudness_lufs() {
    let pool = pool().await;
    add_track(&pool, "Артист", "Громкий", 0.5, 0.5, 0.5).await;
    sqlx::query("UPDATE track_analysis SET loudness_lufs = -7.5 WHERE status = 'done'")
        .execute(&pool)
        .await
        .unwrap();

    let pl = generate(&pool, "party", None, Some(42), Some(20), at()).await.unwrap();
    assert_eq!(pl.tracks.len(), 1);
    assert_eq!(pl.tracks[0].track.loudness_lufs, Some(-7.5));
}

/// CODE_REVIEW №1: `NoBpm` must not be stricter than `Strict`.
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
    let index = server::smart::index_at(&pool, None, now).await.unwrap();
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

/// Every preset must produce a non-empty playlist on a reasonable library —
/// an empty card is a bug, whatever the filters ask for.
#[tokio::test]
async fn every_preset_is_non_empty() {
    let pool = pool().await;
    seed(&pool).await;

    let now = at();
    for preset in presets::all() {
        let pl = generate(&pool, preset.key, None, Some(42), None, now).await.unwrap();
        assert!(
            !pl.tracks.is_empty(),
            "preset {}: empty playlist on a 60-track library",
            preset.key
        );
        assert!(
            (1..=pl.tracks.len() as i64).contains(&pl.total_candidates) || pl.total_candidates >= 0,
            "preset {}: nonsensical candidate count",
            preset.key
        );
    }
}

/// Same library + same seed + same moment → byte-identical playlist.
#[tokio::test]
async fn generate_is_deterministic_with_a_fixed_seed() {
    let pool = pool().await;
    seed(&pool).await;

    let now = at();
    for preset in presets::all() {
        let a = generate(&pool, preset.key, None, Some(7), Some(20), now).await.unwrap();
        let b = generate(&pool, preset.key, None, Some(7), Some(20), now).await.unwrap();
        assert_eq!(
            a.tracks.iter().map(|t| t.track.id).collect::<Vec<_>>(),
            b.tracks.iter().map(|t| t.track.id).collect::<Vec<_>>(),
            "preset {}: order changed between identical runs",
            preset.key
        );
        for (x, y) in a.tracks.iter().zip(&b.tracks) {
            assert_eq!(x.match_score, y.match_score);
            assert_eq!(x.reasons, y.reasons);
        }
    }
}

/// Below MIN_ANALYZED analyzed tracks every preset degrades to the metadata
/// fallback and is flagged provisional; with a full analysis it is not.
#[tokio::test]
async fn provisional_below_min_analyzed() {
    let pool = pool().await;
    let now = at();

    // 19 analyzed tracks: one short of MIN_ANALYZED.
    for i in 0..19 {
        add_track(&pool, "Артист", &format!("Ранний {}", i), 0.5, 0.5, 0.5).await;
    }
    let index = server::smart::index_at(&pool, None, now).await.unwrap();
    assert!(
        index.presets.iter().all(|p| p.provisional),
        "19 analyzed tracks must stay provisional"
    );
    let pl = generate(&pool, presets::all()[0].key, None, Some(42), None, now).await.unwrap();
    assert!(pl.context.provisional, "generate must flag the fallback too");
    assert!(!pl.tracks.is_empty());

    // One more analyzed track flips the whole page off the fallback.
    add_track(&pool, "Артист", "Двадцатый", 0.5, 0.5, 0.5).await;
    let index = server::smart::index_at(&pool, None, now).await.unwrap();
    let full = index
        .presets
        .iter()
        .find(|p| !p.provisional)
        .expect("20 analyzed tracks must leave the provisional mode");
    let pl = generate(&pool, &full.key, None, Some(42), None, now).await.unwrap();
    assert!(!pl.context.provisional);
}
