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
    let now = Local::now();
    let bucket = TimeBucket::from_hour(now.hour() as u8);
    let analysis = status_counts(pool, crate::analysis::ANALYSIS_VERSION).await?;
    let analyzed_ready = analysis.done >= MIN_ANALYZED;

    let mut presets: Vec<SmartPreset> = Vec::new();
    let mut best: Option<(&'static str, i64)> = None;

    for preset in presets::all() {
        // A preset is suggested when it fits the current time bucket and,
        // when an activity is given, that activity.
        let fits = preset.time_buckets.contains(&bucket)
            && (activity
                .is_none_or(|a| preset.activities.is_empty() || preset.activities.contains(&a)));

        let (available, track_count) = if analyzed_ready {
            let cands = smart::candidates(
                pool,
                preset,
                bucket.as_str(),
                crate::analysis::ANALYSIS_VERSION,
                FilterLevel::Strict,
            )
            .await
            .unwrap_or_default();
            (cands.len() >= 5, cands.len() as i64)
        } else {
            // Metadata fallback: everything with a sane duration is a candidate.
            let cands = smart::fallback_candidates(pool, bucket.as_str()).await.unwrap_or_default();
            (cands.len() >= 5, cands.len() as i64)
        };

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
            provisional: !analyzed_ready,
        });
    }

    let suggestion = best
        .map(|(key, _)| {
            let preset = presets::by_key(key).expect("key came from all()");
            SmartSuggestion {
                key: key.to_string(),
                title: format!("Сейчас уместно: {}", preset.title),
                reason: match activity {
                    Some(a) => format!("сценарий «{a}» и время суток"),
                    None => "время суток и твоя история".to_string(),
                },
            }
        })
        .unwrap_or_else(|| SmartSuggestion {
            key: "discover".to_string(),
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

    // Degradation ladder (plan §7.8): full filters → drop BPM → drop mood →
    // metadata fallback. The first stage that fills the playlist wins.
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
    let scored = score::score_all(candidates, preset, &ctx);
    let diversified = diversity::diversify(scored, preset.max_per_artist);
    let tracks: Vec<SmartTrack> = diversified
        .into_iter()
        .take(ctx.limit)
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
    }
}
