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
