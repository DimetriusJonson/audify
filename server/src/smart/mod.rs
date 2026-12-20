//! Smart playlists: generation from analysis features + listening context
//! (plan §7). Presets live in code; playlists are generated on demand and
//! only materialized when the user saves one.

pub mod context;
pub mod diversity;
pub mod presets;
pub mod score;

use chrono::{DateTime, Local, Timelike};

use crate::db::DbPool;
use crate::error::AppError;
use crate::models::{
    SmartContextView, SmartFeatures, SmartIndex, SmartPlaylist, SmartPreset, SmartSuggestion,
    SmartTrack, TrackView,
};
use crate::repo::analysis::status_counts;
use crate::repo::smart::{self, Candidate, FilterLevel};

use context::{SmartContext, TimeBucket};

/// Below this many analyzed tracks the feature-based pipeline degrades to
/// the metadata fallback (plan §7.8).
const MIN_ANALYZED: i64 = 20;

/// `GET /api/smart-playlists`: the index page payload — one "right now"
/// suggestion plus all presets with availability.
pub async fn index(pool: &DbPool, activity: Option<&str>) -> Result<SmartIndex, AppError> {
    index_at(pool, activity, Local::now()).await
}

/// [`index`] with an explicit clock, so tests can pin the time bucket.
pub async fn index_at(
    pool: &DbPool,
    activity: Option<&str>,
    now: DateTime<Local>,
) -> Result<SmartIndex, AppError> {
    let bucket = TimeBucket::from_hour(now.hour() as u8);
    let analysis = status_counts(pool, crate::analysis::ANALYSIS_VERSION).await?;

    let mut presets: Vec<SmartPreset> = Vec::new();
    let mut best: Option<(&'static str, i64)> = None;

    for preset in presets::all() {
        // A preset is suggested when it fits the current time bucket and,
        // when an activity is given, that activity.
        let fits = preset.time_buckets.contains(&bucket)
            && (activity
                .is_none_or(|a| preset.activities.is_empty() || preset.activities.contains(&a)));

        // The card shows the size the playlist actually opens with. `preset_size`
        // computes exactly that with capped COUNT queries instead of running the
        // whole selection pipeline ten times (CODE_REVIEW №5/№6): errors
        // propagate, and the count equals `generate().tracks.len()` because the
        // diversify pass fills exactly `min(candidates, limit)` slots.
        let ctx = SmartContext::new(
            preset.key,
            None,
            now,
            preset.limit,
            SmartContext::default_seed(preset.key, now.date_naive()),
        );
        let (track_count, provisional) = preset_size(pool, preset, &ctx, analysis.done).await?;
        let available = track_count >= 5;

        if fits && available {
            match best {
                None => best = Some((preset.key, track_count)),
                Some((_, count)) if track_count > count => best = Some((preset.key, track_count)),
                _ => {}
            }
        }

        presets.push(SmartPreset {
            key: preset.key.to_string(),
            title: preset.title.to_string(),
            description: preset.description.to_string(),
            icon: preset.icon.to_string(),
            activities: preset.activities.iter().map(|s| s.to_string()).collect(),
            time_buckets: preset.time_buckets.iter().map(|b| b.as_str().to_string()).collect(),
            available,
            track_count,
            provisional,
        });
    }

    // Machine-readable trigger for the client: the preset matched because of
    // the chosen activity scenario, or of time of day + listening history.
    let suggestion = best
        .map(|(key, _)| {
            let preset = presets::by_key(key).expect("key came from all()");
            let (kind, reason) = match &activity {
                Some(a) => ("activity".to_string(), format!("сценарий «{a}» и время суток")),
                None => ("time".to_string(), "время суток и твоя история".to_string()),
            };
            SmartSuggestion {
                key: key.to_string(),
                kind,
                activity: activity.map(str::to_string),
                title: preset.title.to_string(),
                reason,
            }
        })
        .unwrap_or_else(|| SmartSuggestion {
            key: "discover".to_string(),
            kind: "fresh".to_string(),
            activity: None,
            title: "Новинки".to_string(),
            reason: "пока без истории — начни со свежего".to_string(),
        });

    Ok(SmartIndex { suggestion, presets, analysis })
}

/// `GET /api/smart-playlists/:key`: generates the playlist now (no storage).
pub async fn generate(
    pool: &DbPool,
    key: &str,
    activity: Option<String>,
    seed: Option<u64>,
    limit: Option<usize>,
    at: DateTime<Local>,
) -> Result<SmartPlaylist, AppError> {
    let preset =
        presets::by_key(key).ok_or_else(|| AppError::not_found(format!("пресет {key}")))?;

    let seed = seed.unwrap_or_else(|| SmartContext::default_seed(key, at.date_naive()));
    let ctx = SmartContext::new(key.to_string(), activity, at, limit.unwrap_or(preset.limit), seed);

    let analyzed = smart::analyzed_count(pool, crate::analysis::ANALYSIS_VERSION).await?;
    let (diversified, total_candidates, provisional) = select(pool, preset, &ctx, analyzed).await?;

    let tracks: Vec<SmartTrack> = diversified
        .into_iter()
        .map(|s| SmartTrack {
            track: track_view(&s.candidate),
            match_score: (s.score * 1000.0).round() / 1000.0,
            reasons: s.reasons,
            features: SmartFeatures {
                bpm: s.candidate.bpm,
                energy: s.candidate.energy,
                valence: s.candidate.valence,
                danceability: s.candidate.danceability,
                acousticness: s.candidate.acousticness,
                instrumentalness: s.candidate.instrumentalness,
                genre_family: s.candidate.genre_family.clone(),
                mood_tags: serde_json::from_str(&s.candidate.mood_tags).unwrap_or_default(),
            },
        })
        .collect();

    let context = SmartContextView {
        time_bucket: ctx.time_bucket.as_str().to_string(),
        activity: ctx.activity.clone(),
        local_hour: ctx.at.hour() as u8,
        weekday: ctx.weekday,
        generated_at: ctx.now_rfc3339(),
        provisional,
    };

    Ok(SmartPlaylist {
        key: preset.key.to_string(),
        title: preset.title.to_string(),
        description: preset.description.to_string(),
        context,
        tracks,
        total_candidates,
    })
}

/// Size of the selection `generate` would produce for this preset right now:
/// the same degradation ladder (stop at the first level with ≥ `limit`
/// candidates), the same metadata fallback (only when nothing matches at all),
/// and the same final cut — `diversify` fills exactly `min(candidates, limit)`
/// slots, so a capped COUNT per level gives the exact card size without
/// materializing a single row (CODE_REVIEW №6).
async fn preset_size(
    pool: &DbPool,
    preset: &presets::Preset,
    ctx: &SmartContext,
    analyzed: i64,
) -> Result<(i64, bool), AppError> {
    let cap = ctx.limit as i64;
    if analyzed < MIN_ANALYZED {
        let count = smart::fallback_count(pool, ctx.time_bucket.as_str(), cap).await?;
        return Ok((count, true));
    }

    let mut count = 0;
    for level in [FilterLevel::Strict, FilterLevel::NoBpm, FilterLevel::NoMood] {
        count = smart::candidates_count(
            pool,
            preset,
            ctx.time_bucket.as_str(),
            crate::analysis::ANALYSIS_VERSION,
            level,
            cap,
        )
        .await?;
        if count >= cap {
            break;
        }
    }
    if count == 0 {
        let count = smart::fallback_count(pool, ctx.time_bucket.as_str(), cap).await?;
        return Ok((count, true));
    }
    Ok((count, false))
}

/// The selection pipeline shared by the index page and `generate` (plan §7.8):
/// degradation ladder (full filters → drop BPM → drop mood → metadata
/// fallback) → scoring → diversification with the per-artist cap, cut at the
/// context limit. Both endpoints must run exactly this code, otherwise the
/// preset card count disagrees with the playlist it opens.
///
/// Returns the diversified selection (already ≤ `ctx.limit`), the number of
/// raw candidates found, and whether the metadata fallback kicked in.
async fn select(
    pool: &DbPool,
    preset: &presets::Preset,
    ctx: &SmartContext,
    analyzed: i64,
) -> Result<(Vec<score::Scored>, i64, bool), AppError> {
    let (candidates, provisional) = if analyzed < MIN_ANALYZED {
        let c = smart::fallback_candidates(pool, ctx.time_bucket.as_str()).await?;
        (c, true)
    } else {
        let mut chosen: Vec<Candidate> = Vec::new();
        let mut provisional = false;
        for level in [FilterLevel::Strict, FilterLevel::NoBpm, FilterLevel::NoMood] {
            chosen = smart::candidates(
                pool,
                preset,
                ctx.time_bucket.as_str(),
                crate::analysis::ANALYSIS_VERSION,
                level,
            )
            .await?;
            if chosen.len() >= ctx.limit {
                break;
            }
        }
        if chosen.is_empty() {
            chosen = smart::fallback_candidates(pool, ctx.time_bucket.as_str()).await?;
            provisional = true;
        }
        (chosen, provisional)
    };

    let total_candidates = candidates.len() as i64;
    let scored = score::score_all(candidates, preset, ctx);
    let diversified = diversity::diversify(scored, preset.max_per_artist, ctx.limit);
    Ok((diversified, total_candidates, provisional))
}

fn track_view(c: &Candidate) -> TrackView {
    TrackView {
        id: c.id,
        title: c.title.clone(),
        artist_id: c.artist_id,
        artist_name: c.artist_name.clone(),
        album_id: c.album_id,
        album_title: c.album_title.clone(),
        duration_ms: c.duration_ms,
        track_no: c.track_no,
        disc_no: c.disc_no,
        play_count: c.play_count,
        added_at: c.added_at.clone(),
        metadata_status: None,
        loudness_lufs: c.loudness_lufs,
        sample_peak_dbfs: c.sample_peak_dbfs,
        album_loudness_lufs: c.album_loudness_lufs,
        integrated_lufs: c.integrated_lufs,
        true_peak_dbtp: c.true_peak_dbtp,
        album_integrated_lufs: c.album_integrated_lufs,
        album_true_peak_dbtp: c.album_true_peak_dbtp,
        cover_key: c.cover_key.clone(),
    }
}
