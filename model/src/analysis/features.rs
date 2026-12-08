//! Full feature extraction for one decoded fragment (plan §5.2–5.4).
//!
//! All scalar features are calibrated to 0..1 with absolute formulas —
//! documented per feature below. `instrumentalness` and `valence` are
//! heuristics, not ML.

use ebur128::{EbuR128, Mode};

use crate::analysis::decode::DecodedAudio;
use crate::analysis::{classify, dsp, genre, key, tempo};

/// Everything the analysis pipeline extracts for one track.
pub struct Features {
    pub bpm: Option<f64>,
    pub bpm_confidence: f64,
    pub musical_key: Option<i64>,
    pub musical_mode: Option<i64>,
    pub key_confidence: f64,
    pub energy: f64,
    pub valence: f64,
    pub danceability: f64,
    pub acousticness: f64,
    pub instrumentalness: f64,
    pub loudness_lufs: Option<f64>,
    pub dynamic_range_db: Option<f64>,
    pub spectral_centroid_hz: f64,
    pub spectral_flatness: f64,
    pub onset_rate: f64,
    pub genre_family: String,
    pub mood_tags: Vec<String>,
    pub activity_tags: Vec<String>,
}

/// Runs the whole DSP pipeline on a decoded fragment. `genre_hint` is the
/// best available raw genre tag (track → album → artist); it only feeds
/// `genre_family` and the instrumentalness prior.
pub fn extract(audio: &DecodedAudio, genre_hint: Option<&str>) -> Features {
    let samples = preprocess(&audio.samples);
    let spectrum = dsp::stft(&samples, audio.sample_rate);

    // --- loudness (ebur128) ------------------------------------------------
    let (loudness_lufs, dynamic_range_db) = loudness(&samples, audio.sample_rate);

    // --- tempo -------------------------------------------------------------
    let tempo = tempo::estimate(&samples, audio.sample_rate);

    // --- key ---------------------------------------------------------------
    let key = key::estimate(&samples, audio.sample_rate);
    let major = key.mode == Some(0);

    // --- spectral shape ----------------------------------------------------
    let (centroid_hz, flatness) = spectral_shape(&spectrum);

    // --- onsets ------------------------------------------------------------
    let flux = dsp::spectral_flux(&spectrum);
    let onsets = dsp::onset_frames(&flux);
    let seconds = samples.len() as f64 / f64::from(audio.sample_rate);
    let onset_rate = if seconds > 0.0 { onsets.len() as f64 / seconds } else { 0.0 };

    // --- RMS statistics ----------------------------------------------------
    let (rms_p95, rms_p10, rms_mean) = rms_percentiles(&samples);
    let dynamic_range_db =
        dynamic_range_db.or(Some((rms_p95.max(1e-7) / rms_p10.max(1e-7)).max(1.0).log10() * 20.0));

    // --- derived 0..1 features (plan §5.4) ---------------------------------
    let energy = {
        // energy = clamp((lufs + 32) / 24, 0, 1), mixed with RMS percentile
        // and onset rate.
        let lufs_part =
            loudness_lufs.map(|l| ((l + 32.0) / 24.0).clamp(0.0, 1.0)).unwrap_or_else(|| {
                let db = 20.0 * rms_mean.max(1e-7).log10();
                ((db + 40.0) / 40.0).clamp(0.0, 1.0)
            });
        let rms_part = (rms_p95 * 3.0).clamp(0.0, 1.0);
        let onset_part = (onset_rate / 4.0).clamp(0.0, 1.0);
        (0.5 * lufs_part + 0.3 * rms_part + 0.2 * onset_part).clamp(0.0, 1.0)
    };

    let bpm_score = tempo
        .bpm
        .map(|b| {
            // Preferred band 90–120 for "pleasant tempo".
            if (70.0..=140.0).contains(&b) {
                1.0 - ((b - 105.0).abs() / 70.0)
            } else if b < 70.0 {
                (b / 70.0) * 0.6
            } else {
                (1.0 - (b - 140.0) / 160.0).max(0.0) * 0.6
            }
        })
        .unwrap_or(0.5);

    let major_f = if key.key.is_some() { if major { 1.0 } else { 0.0 } } else { 0.5 };
    let minor_f = if key.key.is_some() { if major { 0.0 } else { 1.0 } } else { 0.5 };
    let valence =
        (0.55 * major_f + 0.25 * bpm_score + 0.20 * energy - 0.15 * minor_f).clamp(0.0, 1.0);

    let tempo_fit = tempo
        .bpm
        .map(|b| {
            // 100–128 BPM is the danceable pocket.
            if (100.0..=128.0).contains(&b) {
                1.0
            } else {
                (1.0 - ((b - 114.0).abs() - 14.0).max(0.0) / 60.0).clamp(0.0, 1.0)
            }
        })
        .unwrap_or(0.3);
    let danceability =
        (0.35 * tempo.beat_strength + 0.25 * tempo_fit + 0.20 * tempo.regularity + 0.20 * energy)
            .clamp(0.0, 1.0);

    let flatness_norm = flatness.min(1.0);
    let high_freq_ratio = high_freq_energy_ratio(&spectrum);
    let percussiveness = percussive_ratio(&flux);
    let acousticness = (0.50 * (1.0 - flatness_norm)
        + 0.30 * (1.0 - high_freq_ratio)
        + 0.20 * (1.0 - percussiveness))
        .clamp(0.0, 1.0);

    let family = genre::family(genre_hint);
    let genre_prior = genre_prior_instrumental(family);
    let vocal_band_ratio = vocal_band_ratio(&spectrum);
    let flux_variance = flux_variance(&flux).clamp(0.0, 1.0);
    let onset_density = (onset_rate / 6.0).clamp(0.0, 1.0);
    let instrumentalness = (0.35 * (1.0 - vocal_band_ratio)
        + 0.25 * (1.0 - flux_variance)
        + 0.20 * genre_prior
        + 0.20 * (1.0 - onset_density))
        .clamp(0.0, 1.0);

    let input = classify::ClassifyInput {
        bpm: tempo.bpm,
        energy,
        valence,
        danceability,
        acousticness,
        instrumentalness,
        major,
        genre_family: Some(family),
    };
    let mood_tags = classify::mood_tags(&input);
    let activity_tags = classify::activity_tags(&input);

    Features {
        bpm: tempo.bpm,
        bpm_confidence: tempo.confidence,
        musical_key: key.key,
        musical_mode: key.mode,
        key_confidence: key.confidence,
        energy,
        valence,
        danceability,
        acousticness,
        instrumentalness,
        loudness_lufs,
        dynamic_range_db,
        spectral_centroid_hz: centroid_hz,
        spectral_flatness: flatness,
        onset_rate,
        genre_family: family.to_string(),
        mood_tags,
        activity_tags,
    }
}

/// Removes DC, applies a soft 50 ms fade at both edges and trims trailing
/// silence by RMS (plan §5.2 step 8).
fn preprocess(samples: &[f32]) -> Vec<f32> {
    let mut out: Vec<f32> = samples.to_vec();

    // DC removal.
    let dc = out.iter().sum::<f32>() / out.len().max(1) as f32;
    for s in out.iter_mut() {
        *s -= dc;
    }

    // Soft fades.
    const FADE: usize = 2205; // 50 ms @ 22050
    let fade = FADE.min(out.len() / 4);
    let len = out.len();
    for i in 0..fade {
        let w = i as f32 / fade as f32;
        out[i] *= w;
        out[len - 1 - i] *= w;
    }

    // Trim trailing silence: drop the longest trailing run below threshold.
    let threshold = 0.002f32;
    let mut keep = out.len();
    while keep > out.len() / 2 {
        let last = out[keep - 1].abs();
        if last < threshold {
            keep -= 1;
        } else {
            break;
        }
    }
    out.truncate(keep);
    out
}

/// Integrated loudness and loudness range via ebur128. `None` when the
/// fragment is too short for a meaningful measurement (< 3 s for LRA).
fn loudness(samples: &[f32], sample_rate: u32) -> (Option<f64>, Option<f64>) {
    let Ok(mut ebu) = EbuR128::new(1, sample_rate, Mode::M | Mode::LRA) else {
        return (None, None);
    };
    if ebu.add_frames_f32(samples).is_err() {
        return (None, None);
    }
    let lufs = ebu.loudness_global().ok().filter(|v| v.is_finite() && *v > -69.5);
    let lra = ebu.loudness_range().ok().filter(|v| v.is_finite());
    (lufs, lra)
}

/// Mean spectral centroid (Hz) and mean spectral flatness (0..1). Only frames
/// with actual energy count towards the means — silent frames are skipped, so
/// dividing by *all* frames would drag both values down on quiet passages
/// (CODE_REVIEW №17).
fn spectral_shape(spectrum: &dsp::Spectrum) -> (f64, f64) {
    let frames = spectrum.frames();
    if frames == 0 {
        return (0.0, 0.0);
    }
    let mut centroid = 0.0f64;
    let mut flatness = 0.0f64;
    let mut used = 0usize;
    for i in 0..frames {
        let frame = spectrum.frame(i);
        let mut num = 0.0f64;
        let mut den = 0.0f64;
        let mut log_sum = 0.0f64;
        for (k, &m) in frame.iter().enumerate() {
            let m = f64::from(m);
            let hz = spectrum.bin_hz(k);
            num += m * hz;
            den += m;
            log_sum += (m + 1e-9).ln();
        }
        if den > 1e-9 {
            centroid += num / den;
            let geo = (log_sum / frame.len() as f64).exp();
            let arith = den / frame.len() as f64;
            flatness += (geo / arith.max(1e-9)).clamp(0.0, 1.0);
            used += 1;
        }
    }
    if used == 0 {
        return (0.0, 0.0);
    }
    (centroid / used as f64, flatness / used as f64)
}

/// Share of total energy above 4 kHz (a crude "brightness/percussiveness"
/// proxy).
fn high_freq_energy_ratio(spectrum: &dsp::Spectrum) -> f64 {
    let frames = spectrum.frames();
    if frames == 0 {
        return 0.0;
    }
    let mut high = 0.0f64;
    let mut total = 0.0f64;
    for i in 0..frames {
        for (k, &m) in spectrum.frame(i).iter().enumerate() {
            let e = f64::from(m * m);
            total += e;
            if spectrum.bin_hz(k) > 4000.0 {
                high += e;
            }
        }
    }
    if total > 1e-9 { high / total } else { 0.0 }
}

/// Ratio of spectral energy inside the vocal band 300–3400 Hz.
fn vocal_band_ratio(spectrum: &dsp::Spectrum) -> f64 {
    let frames = spectrum.frames();
    if frames == 0 {
        return 0.0;
    }
    let mut band = 0.0f64;
    let mut total = 0.0f64;
    for i in 0..frames {
        for (k, &m) in spectrum.frame(i).iter().enumerate() {
            let e = f64::from(m * m);
            total += e;
            let hz = spectrum.bin_hz(k);
            if (300.0..3400.0).contains(&hz) {
                band += e;
            }
        }
    }
    if total > 1e-9 { band / total } else { 0.0 }
}

/// Normalized variance of the flux envelope: stable envelope → instrumental.
fn flux_variance(flux: &[f32]) -> f64 {
    if flux.len() < 2 {
        return 0.0;
    }
    let mean: f64 = flux.iter().map(|&v| v as f64).sum::<f64>() / flux.len() as f64;
    let var: f64 = flux.iter().map(|&v| (v as f64 - mean).powi(2)).sum::<f64>() / flux.len() as f64;
    // Normalize by mean² so the value is scale-free; cap at 1.
    let cv = var / (mean * mean).max(1e-12);
    (cv / 4.0).min(1.0)
}

/// Fraction of flux energy above its 90th percentile — percussive hits.
fn percussive_ratio(flux: &[f32]) -> f64 {
    if flux.is_empty() {
        return 0.0;
    }
    let mut sorted: Vec<f32> = flux.to_vec();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let p90 = sorted[(sorted.len() as f64 * 0.9) as usize];
    let total: f64 = flux.iter().map(|&v| f64::from(v)).sum();
    // Only the flux values *at or above* p90 count towards the hits. The old
    // `Σ max(v, p90)` was ≥ `Σ v = total` for any input, pinning the ratio to
    // 1.0 (CODE_REVIEW №7).
    let high: f64 = flux.iter().map(|&v| f64::from(v)).filter(|&v| v >= f64::from(p90)).sum();
    if total > 1e-9 { (high / total).clamp(0.0, 1.0) } else { 0.0 }
}

/// p95 / p10 / mean of a 1-second RMS curve, as amplitudes (the square root of
/// the mean squares — CODE_REVIEW №8: callers combine these with `20·log10`,
/// which is only correct for amplitudes).
fn rms_percentiles(samples: &[f32]) -> (f64, f64, f64) {
    let win = 22050usize; // 1 s @ DSP rate
    if samples.is_empty() {
        return (0.0, 0.0, 0.0);
    }
    let mut rms: Vec<f64> = Vec::new();
    let mut sum = 0.0f64;
    for (i, &s) in samples.iter().enumerate() {
        sum += f64::from(s) * f64::from(s);
        if (i + 1) % win == 0 || i + 1 == samples.len() {
            let n = if (i + 1) % win == 0 { win } else { samples.len() % win };
            rms.push((sum / n as f64).max(0.0));
            sum = 0.0;
        }
    }
    rms.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let pick = |q: f64| rms[((rms.len() as f64 - 1.0) * q).round() as usize].sqrt();
    let mean = rms.iter().sum::<f64>() / rms.len() as f64;
    (pick(0.95), pick(0.10), mean.sqrt())
}

/// Genre prior for instrumentalness (plan §5.3): ambient/classical/soundtrack
/// lean instrumental, vocal families lean away.
fn genre_prior_instrumental(family: &str) -> f64 {
    match family {
        "ambient" | "classical" | "soundtrack" => 0.9,
        "jazz" => 0.5,
        "electronic" => 0.6,
        "pop" | "vocal" | "children" => 0.1,
        "rock" | "metal" | "hiphop" | "rnb" | "soul" | "funk" | "folk" | "country" | "reggae"
        | "latin" | "blues" => 0.2,
        _ => 0.4,
    }
}
