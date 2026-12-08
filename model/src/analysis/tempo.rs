//! Tempo estimation: spectral-flux onset envelope → autocorrelation over the
//! 60–200 BPM lag range, parabolic peak interpolation, half/double correction
//! (plan §5.3).

use crate::analysis::dsp;

pub const MIN_BPM: f64 = 60.0;
pub const MAX_BPM: f64 = 200.0;

pub struct TempoEstimate {
    pub bpm: Option<f64>,
    /// 0..1 — peak height relative to the envelope background.
    pub confidence: f64,
    /// How regular the detected pulse is (0..1), used by danceability.
    pub regularity: f64,
    /// Strength of the beat relative to the flux background (0..1).
    pub beat_strength: f64,
}

/// Estimates BPM from a mono signal at `sample_rate`.
pub fn estimate(samples: &[f32], sample_rate: u32) -> TempoEstimate {
    let spectrum = dsp::stft(samples, sample_rate);
    let flux = dsp::spectral_flux(&spectrum);
    let frames = flux.len();
    if frames < 64 {
        return TempoEstimate { bpm: None, confidence: 0.0, regularity: 0.0, beat_strength: 0.0 };
    }

    // Mean-subtract and normalize the envelope.
    let mean: f64 = flux.iter().map(|&v| v as f64).sum::<f64>() / frames as f64;
    let env: Vec<f64> = flux.iter().map(|&v| (v as f64 - mean).max(0.0)).collect();
    let energy: f64 = env.iter().map(|v| v * v).sum::<f64>().max(1e-9).sqrt();
    let env: Vec<f64> = env.iter().map(|v| v / energy).collect();

    // Lag range for 60–200 BPM in spectrogram frames.
    let frame_rate = spectrum.frame_rate;
    let min_lag = (frame_rate * 60.0 / MAX_BPM).floor() as usize;
    let max_lag = (frame_rate * 60.0 / MIN_BPM).ceil() as usize;
    let max_lag = max_lag.min(frames / 2);
    if min_lag >= max_lag {
        return TempoEstimate { bpm: None, confidence: 0.0, regularity: 0.0, beat_strength: 0.0 };
    }

    // Autocorrelation over the lag range; keep the whole curve for the peak.
    let mut best_lag = min_lag;
    let mut best_val = f64::NEG_INFINITY;
    let mut second_val = f64::NEG_INFINITY;
    let mut curve: Vec<(usize, f64)> = Vec::with_capacity(max_lag - min_lag + 1);
    for lag in min_lag..=max_lag {
        let mut sum = 0.0;
        for (i, &v) in env.iter().enumerate().take(frames.saturating_sub(lag)) {
            sum += v * env[i + lag];
        }
        curve.push((lag, sum));
        if sum > best_val {
            second_val = best_val;
            best_val = sum;
            best_lag = lag;
        } else if sum > second_val {
            second_val = sum;
        }
    }

    if best_val <= 0.0 {
        return TempoEstimate { bpm: None, confidence: 0.0, regularity: 0.0, beat_strength: 0.0 };
    }

    // Parabolic interpolation around the peak (in lag space).
    let idx = curve.iter().position(|&(l, _)| l == best_lag).unwrap_or(0);
    let (y_prev, y_mid, y_next) = if idx == 0 || idx + 1 >= curve.len() {
        (best_val, best_val, best_val)
    } else {
        (curve[idx - 1].1, curve[idx].1, curve[idx + 1].1)
    };
    let denom = y_prev - 2.0 * y_mid + y_next;
    let shift = if denom.abs() > 1e-12 { 0.5 * (y_prev - y_next) / denom } else { 0.0 };
    let lag_f = best_lag as f64 + shift.clamp(-1.0, 1.0);

    let mut bpm = frame_rate * 60.0 / lag_f;

    // Half/double correction: fold into the 75–160 BPM "comfort band" — the
    // plan asks for regularity-based folding; a fixed band is the simple MVP.
    while bpm < 75.0 {
        bpm *= 2.0;
    }
    while bpm > 160.0 {
        bpm /= 2.0;
    }
    if !(MIN_BPM..=MAX_BPM).contains(&bpm) {
        return TempoEstimate { bpm: None, confidence: 0.0, regularity: 0.0, beat_strength: 0.0 };
    }

    // Confidence: peak vs runner-up, scaled by absolute peak height.
    let confidence = ((best_val - second_val.max(0.0)) / best_val.max(1e-9)).clamp(0.0, 1.0)
        * (best_val / (frames as f64).sqrt() / 8.0).clamp(0.0, 1.0);

    // Regularity: how consistently the envelope peaks near the detected lag —
    // measured as the correlation of the envelope with its lagged self over a
    // 4-lag neighborhood.
    let mut reg_sum = 0.0;
    let mut reg_n = 0;
    for d in -3isize..=3 {
        let lag = (best_lag as isize + d).max(min_lag as isize) as usize;
        if lag > min_lag && lag < frames / 2 {
            let mut s = 0.0;
            for (i, &v) in env.iter().enumerate().take(frames.saturating_sub(lag)) {
                s += v * env[i + lag];
            }
            reg_sum += (s / best_val).max(0.0);
            reg_n += 1;
        }
    }
    let regularity = if reg_n > 0 { (reg_sum / reg_n as f64).clamp(0.0, 1.0) } else { 0.0 };

    // Beat strength: normalized autocorrelation at the winning lag.
    let beat_strength = (best_val / frames as f64 * 4.0).clamp(0.0, 1.0);

    TempoEstimate {
        bpm: Some(bpm),
        confidence: confidence.clamp(0.0, 1.0),
        regularity,
        beat_strength,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A train of short decaying clicks at `bpm` — a clear, regular pulse
    /// that leaves no doubt about the period.
    fn click_train(bpm: f64, seconds: u32, rate: u32) -> Vec<f32> {
        let mut samples = vec![0.0f32; rate as usize * seconds as usize];
        let beat = (rate as f64 * 60.0 / bpm).round() as usize;
        let click_len = (rate as f64 * 0.01) as usize; // 10 ms
        let mut pos = 0;
        while pos + click_len < samples.len() {
            for (i, s) in samples[pos..pos + click_len].iter_mut().enumerate() {
                let t = i as f64 / rate as f64;
                let click =
                    ((2.0 * std::f64::consts::PI * 800.0 * t).sin() * (-t * 300.0).exp()) as f32;
                *s = click;
            }
            pos += beat;
        }
        samples
    }

    /// A steady 120 BPM pulse must come back as 120 (the half/double folding
    /// keeps it inside the 75–160 band untouched).
    #[test]
    fn detects_steady_pulse() {
        let est = estimate(&click_train(120.0, 12, 22050), 22050);
        let bpm = est.bpm.expect("a regular pulse is detected");
        assert!((bpm - 120.0).abs() < 8.0, "expected ~120 BPM, got {bpm}");
        assert!(est.confidence > 0.0);
        assert!(est.beat_strength > 0.0);
    }

    /// A 200 BPM pulse is reported at half tempo (100) — inside the 75–160
    /// comfort band. Its true lag (12.9 frames) sits right at the edge of the
    /// search range, so both the direct-lag and the folded path land on ~100.
    #[test]
    fn fast_pulse_lands_in_comfort_band() {
        let est = estimate(&click_train(200.0, 12, 22050), 22050);
        let bpm = est.bpm.expect("a regular pulse is detected");
        assert!((bpm - 100.0).abs() < 8.0, "expected ~100 BPM, got {bpm}");
    }

    /// Silence carries no tempo at all.
    #[test]
    fn silence_has_no_tempo() {
        let est = estimate(&vec![0.0f32; 22050 * 5], 22050);
        assert!(est.bpm.is_none());
        assert_eq!(est.confidence, 0.0);
    }

    /// Shorter than the minimum frame count — no estimate, no panic.
    #[test]
    fn too_short_is_none() {
        let est = estimate(&[0.1f32; 100], 22050);
        assert!(est.bpm.is_none());
    }
}
