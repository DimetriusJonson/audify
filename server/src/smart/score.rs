//! Candidate scoring (plan §7.4).
//!
//! `score = w.feature_fit*feature_fit + w.personal*personal + w.bucket*bucket_affinity
//!          + w.novelty*novelty + w.recent*jitter - w.recent*recent_penalty`
//!
//! Missing features are neutral (0.5 for fit terms, 0 for history terms) so
//! partially analyzed libraries still rank sanely.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use super::context::SmartContext;
use super::presets::{Preset, Range};
use crate::models::SmartReason;
use crate::repo::smart::Candidate;

/// How well one candidate matches the preset, plus the structured reasons
/// behind the match (the client localizes `SmartReason::kind`).
#[derive(Debug, Clone)]
pub struct Scored {
    pub candidate: Candidate,
    pub score: f64,
    pub reasons: Vec<SmartReason>,
}

/// Scores and sorts all candidates for one generation run.
pub fn score_all(
    pool_candidates: Vec<Candidate>,
    preset: &Preset,
    ctx: &SmartContext,
) -> Vec<Scored> {
    let mut scored: Vec<Scored> =
        pool_candidates.into_iter().map(|c| score_one(&c, preset, ctx)).collect();
    scored.sort_by(|a, b| b.score.total_cmp(&a.score).then(a.candidate.id.cmp(&b.candidate.id)));
    scored
}

fn score_one(c: &Candidate, preset: &Preset, ctx: &SmartContext) -> Scored {
    let w = preset.weights;
    let mut reasons: Vec<SmartReason> = Vec::new();

    // --- feature fit -------------------------------------------------------
    let f = &preset.filters;
    let mut fits: Vec<(f64, &str)> = Vec::new();
    let push_fit = |opt: Option<f64>,
                    range: &Range,
                    span: f64,
                    label: &'static str,
                    fits: &mut Vec<(f64, &'static str)>| {
        if let Some(v) = opt {
            let fit = range.fit(v, span);
            if range.min.is_some() || range.max.is_some() {
                fits.push((fit, label));
            }
        }
    };
    push_fit(c.bpm, &f.bpm, 20.0, "bpm", &mut fits);
    push_fit(c.energy, &f.energy, 0.2, "energy", &mut fits);
    push_fit(c.valence, &f.valence, 0.2, "valence", &mut fits);
    push_fit(c.danceability, &f.danceability, 0.2, "danceability", &mut fits);
    push_fit(c.acousticness, &f.acousticness, 0.25, "acousticness", &mut fits);
    push_fit(c.instrumentalness, &f.instrumentalness, 0.25, "instrumentalness", &mut fits);

    let feature_fit = if fits.is_empty() {
        0.5
    } else {
        fits.iter().map(|(v, _)| *v).sum::<f64>() / fits.len() as f64
    };

    // Top reasons: only strongly fitting features. The client localizes
    // `kind`; `value` carries the numeric payload (BPM).
    let mut labeled: Vec<(&str, f64)> = fits.into_iter().map(|(v, l)| (l, v)).collect();
    labeled.sort_by(|a, b| b.1.total_cmp(&a.1));
    for (label, fit) in labeled.iter().take(3) {
        if *fit >= 0.9 {
            reasons.push(match *label {
                "bpm" => SmartReason { kind: "bpm".into(), value: c.bpm },
                other => SmartReason { kind: other.into(), value: None },
            });
        }
    }
    if let Some(energy) = c.energy
        && energy >= 0.7
    {
        reasons.push(SmartReason { kind: "high_energy".into(), value: Some(energy) });
    }

    // --- personal affinity -------------------------------------------------
    // Familiar tracks (played often) get a mild boost.
    let personal = (c.total_plays as f64 / 20.0).min(1.0);

    // --- time-bucket affinity (smoothed) ------------------------------------
    // (bucket_plays + α*prior) / (total_plays + α), α=3, prior=0.5.
    const ALPHA: f64 = 3.0;
    const PRIOR: f64 = 0.5;
    let bucket = (c.bucket_plays as f64 + ALPHA * PRIOR) / (c.total_plays as f64 + ALPHA);
    // Only a real signal counts: with no history the smoothed value is just
    // the prior, so subtract it.
    let bucket_signal = ((bucket - PRIOR) / (0.5 - 0.0)).clamp(-1.0, 1.0);
    if bucket_signal > 0.3 && c.total_plays >= 2 {
        reasons.push(SmartReason { kind: "time_bucket".into(), value: None });
    }

    // --- novelty -------------------------------------------------------------
    // Prefer tracks with few plays (they get airtime), but rediscover inverts
    // this via its own filters, so novelty only ever *reduces* the score.
    let novelty = 1.0 - (c.total_plays as f64 / 30.0).min(1.0);

    // --- recent-play penalty -------------------------------------------------
    let recent_penalty = match &c.last_played_at {
        Some(ts) => {
            let days = days_since(ts, ctx);
            (-days / preset.recent_days as f64).exp()
        }
        None => 0.0,
    };

    // --- deterministic jitter -------------------------------------------------
    let jitter = jitter(ctx.seed, c.id) * 0.06 - 0.03;

    let score = w.feature_fit * feature_fit
        + w.personal * personal
        + w.bucket * bucket_signal.max(0.0)
        + w.novelty * novelty
        + jitter
        - w.recent * recent_penalty;

    Scored { candidate: c.clone(), score, reasons }
}

/// `hash(seed, id)` mapped to −1..=1, stable across runs.
fn jitter(seed: u64, id: i64) -> f64 {
    let mut hasher = DefaultHasher::new();
    seed.hash(&mut hasher);
    id.hash(&mut hasher);
    let h = hasher.finish();
    (h as f64 / u64::MAX as f64) * 2.0 - 1.0
}

fn days_since(rfc3339: &str, ctx: &SmartContext) -> f64 {
    chrono::DateTime::parse_from_rfc3339(rfc3339)
        .map(|dt| {
            let d = ctx.at.signed_duration_since(dt.with_timezone(&chrono::Local));
            d.num_hours().max(0) as f64 / 24.0
        })
        .unwrap_or(365.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::smart::context::{SmartContext, TimeBucket};
    use crate::smart::presets::{Preset, PresetFilters, Weights};

    use chrono::{DateTime, Local, TimeZone, Utc};

    /// A fixed generation moment.
    fn at() -> DateTime<Local> {
        Utc.with_ymd_and_hms(2026, 1, 1, 14, 0, 0).unwrap().into()
    }

    fn ctx() -> SmartContext {
        SmartContext::new("test", None, at(), 50, 7)
    }

    /// An RFC3339 timestamp `days` before `ctx().at`.
    fn days_ago(days: i64) -> String {
        (at() - chrono::Duration::days(days)).to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
    }

    fn candidate(id: i64) -> Candidate {
        Candidate {
            id,
            title: format!("Т{id}"),
            artist_id: 1,
            artist_name: "Артист".into(),
            album_id: None,
            album_title: None,
            duration_ms: 200_000,
            track_no: None,
            disc_no: None,
            play_count: 0,
            added_at: days_ago(400),
            bpm: None,
            energy: None,
            valence: None,
            danceability: None,
            acousticness: None,
            instrumentalness: None,
            loudness_lufs: None,
            sample_peak_dbfs: None,
            album_loudness_lufs: None,
            integrated_lufs: None,
            true_peak_dbtp: None,
            album_integrated_lufs: None,
            album_true_peak_dbtp: None,
            cover_key: None,
            musical_mode: None,
            genre_family: None,
            mood_tags: "[]".into(),
            total_plays: 0,
            bucket_plays: 0,
            last_played_at: None,
        }
    }

    /// A preset with a feature range on BPM only; weights are injected so a
    /// single score term can be isolated.
    fn wpreset(weights: Weights) -> Preset {
        Preset {
            key: "test",
            title: "Тест",
            description: "",
            icon: "test",
            activities: &[],
            time_buckets: &[TimeBucket::Day],
            filters: PresetFilters {
                bpm: Range::new(Some(60.0), Some(200.0)),
                ..PresetFilters::default()
            },
            weights,
            recent_days: 30,
            max_per_artist: 3,
            limit: 50,
        }
    }

    /// Equal weight on every term.
    fn equal_preset() -> Preset {
        wpreset(Weights { feature_fit: 0.2, personal: 0.2, bucket: 0.2, novelty: 0.2, recent: 0.2 })
    }

    /// A feature-perfect candidate: bpm inside the preset range, no history.
    fn perfect(id: i64) -> Candidate {
        let mut c = candidate(id);
        c.bpm = Some(100.0);
        c
    }

    #[test]
    fn feature_fit_prefers_in_range_candidates() {
        let p = equal_preset();
        let c = ctx();

        let inside = score_one(&perfect(1), &p, &c);
        let mut outlier = perfect(2);
        outlier.bpm = Some(500.0);
        let outside = score_one(&outlier, &p, &c);
        // 500 BPM is 300 above the 200 border with span 20 → fit 0 vs 1.
        assert!(inside.score > outside.score);
        // Only strongly fitting features produce reasons; 500 BPM kills the
        // bpm term for the outlier.
        assert!(inside.reasons.iter().any(|r| r.kind == "bpm"));
        assert!(!outside.reasons.iter().any(|r| r.kind == "bpm"));
    }

    #[test]
    fn missing_features_are_neutral() {
        let p = equal_preset();
        let c = ctx();
        // No bpm at all: the fit term is the neutral 0.5, not 0. Same id and
        // seed → identical jitter, so the delta is exact.
        let bare = score_one(&candidate(1), &p, &c);
        let with_bpm = score_one(&perfect(1), &p, &c);
        let delta = with_bpm.score - bare.score;
        assert!((delta - 0.2 * 0.5).abs() < 1e-9, "delta {delta}");
    }

    #[test]
    fn personal_and_novelty_pull_in_opposite_directions() {
        let c = ctx();

        // Personal grows as plays/20, novelty shrinks as plays/30: with equal
        // weights the familiar track still edges ahead.
        let p = equal_preset();
        let mut familiar = perfect(1);
        familiar.total_plays = 20;
        let fresh = score_one(&perfect(1), &p, &c);
        let familiar = score_one(&familiar, &p, &c);
        assert!(familiar.score > fresh.score);

        // With novelty dominant the same track loses its spot.
        let p = wpreset(Weights {
            feature_fit: 0.2,
            personal: 0.05,
            bucket: 0.05,
            novelty: 0.6,
            recent: 0.1,
        });
        let mut played_out = perfect(1);
        played_out.total_plays = 30; // personal 1.0, novelty 0.0
        let fresh = score_one(&perfect(1), &p, &c);
        let played_out = score_one(&played_out, &p, &c);
        assert!(fresh.score > played_out.score);
    }

    #[test]
    fn bucket_affinity_rewards_listening_at_this_hour() {
        // Novelty weight is zeroed so the bucket term decides.
        let p = wpreset(Weights {
            feature_fit: 0.25,
            personal: 0.25,
            bucket: 0.25,
            novelty: 0.0,
            recent: 0.25,
        });
        let c = ctx(); // afternoon → Day bucket

        let neutral = score_one(&perfect(1), &p, &c);
        let mut day_listener = perfect(1);
        // Every play happened in this bucket: smoothed signal → +1.
        day_listener.total_plays = 10;
        day_listener.bucket_plays = 10;
        let day_listener = score_one(&day_listener, &p, &c);
        let mut night_listener = perfect(1);
        // Played, but never in the current bucket.
        night_listener.total_plays = 10;
        night_listener.bucket_plays = 0;
        let night_listener = score_one(&night_listener, &p, &c);

        assert!(day_listener.score > neutral.score);
        assert!(day_listener.score > night_listener.score);
        assert!(day_listener.reasons.iter().any(|r| r.kind == "time_bucket"));
        assert!(!night_listener.reasons.iter().any(|r| r.kind == "time_bucket"));
    }

    #[test]
    fn recent_play_penalty_decays_with_time() {
        let p = equal_preset();
        let c = ctx();

        let never = score_one(&perfect(1), &p, &c);
        let mut yesterday = perfect(1);
        yesterday.last_played_at = Some(days_ago(1));
        let yesterday = score_one(&yesterday, &p, &c);
        let mut last_month = perfect(1);
        last_month.last_played_at = Some(days_ago(29));
        let last_month = score_one(&last_month, &p, &c);

        assert!(never.score > last_month.score, "fresh must beat a month-old play");
        assert!(last_month.score > yesterday.score, "…which must beat yesterday's play");
    }

    #[test]
    fn jitter_is_deterministic_and_spread() {
        // Same (seed, id) → same value; the seed changes everything.
        assert_eq!(jitter(7, 42), jitter(7, 42));
        assert_ne!(jitter(7, 42), jitter(8, 42));
        let vals: Vec<f64> = (0..500).map(|id| jitter(7, id)).collect();
        assert!(vals.iter().all(|v| (-1.0..=1.0).contains(v)));
        let hi = vals.iter().cloned().fold(f64::MIN, f64::max);
        let lo = vals.iter().cloned().fold(f64::MAX, f64::min);
        assert!(hi - lo > 1.5, "jitter spread {} too small", hi - lo);
    }

    /// The whole pipeline is stable for a fixed seed: same input → same
    /// scores, reasons and order, sorted descending.
    #[test]
    fn score_all_is_stable_for_a_fixed_seed() {
        let p = equal_preset();
        let c = ctx();
        let pool: Vec<Candidate> = (1..=30).map(perfect).collect();

        let first = score_all(pool.clone(), &p, &c);
        let second = score_all(pool, &p, &c);
        assert_eq!(first.len(), 30);
        for (a, b) in first.iter().zip(&second) {
            assert_eq!(a.candidate.id, b.candidate.id);
            assert_eq!(a.score, b.score);
            assert_eq!(a.reasons, b.reasons);
        }
        for w in first.windows(2) {
            assert!(w[0].score >= w[1].score);
        }
    }
}
