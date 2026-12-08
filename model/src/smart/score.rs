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
use crate::repo::smart::Candidate;

/// How well one candidate matches the preset, plus human-readable reasons.
#[derive(Debug, Clone)]
pub struct Scored {
    pub candidate: Candidate,
    pub score: f64,
    pub reasons: Vec<String>,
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
    let mut reasons: Vec<String> = Vec::new();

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

    // Human-readable top reasons: only strongly fitting features.
    let mut labeled: Vec<(&str, f64)> = fits.into_iter().map(|(v, l)| (l, v)).collect();
    labeled.sort_by(|a, b| b.1.total_cmp(&a.1));
    for (label, fit) in labeled.iter().take(3) {
        if *fit >= 0.9 {
            let text = match *label {
                "bpm" => format!("темп ~{:.0} BPM", c.bpm.unwrap_or(0.0)),
                "energy" => "подходящая энергия".to_string(),
                "valence" => "подходящее настроение".to_string(),
                "danceability" => "танцевальный ритм".to_string(),
                "acousticness" => "акустическое звучание".to_string(),
                _ => "инструментальное".to_string(),
            };
            reasons.push(text);
        }
    }
    if let Some(energy) = c.energy
        && energy >= 0.7
    {
        reasons.push("высокая энергия".into());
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
        reasons.push("часто слушаешь в это время".into());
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
