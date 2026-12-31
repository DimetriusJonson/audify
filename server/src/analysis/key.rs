//! Musical key estimation: chromagram from the spectrogram, matched against
//! the Krumhansl–Schmuckler key profiles (plan §5.3).

pub struct KeyEstimate {
    /// 0 = C … 11 = B.
    pub key: Option<i64>,
    /// 0 = major, 1 = minor.
    pub mode: Option<i64>,
    /// 0..1 — margin between the best and the second-best profile match.
    pub confidence: f64,
}

/// Krumhansl–Schmuckler probe-chromata profiles (C = 0).
const MAJOR: [f64; 12] = [6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88];
const MINOR: [f64; 12] = [6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17];

/// Builds a 12-bin chroma vector averaged over all spectrogram frames.
/// Bins below 60 Hz and above ~2.5 kHz are folded by octave so that the
/// chroma stays stable for low instruments.
pub fn chroma(samples: &[f32], sample_rate: u32) -> [f64; 12] {
    let spectrum = crate::analysis::dsp::stft(samples, sample_rate);
    chroma_from_spectrum(&spectrum)
}

pub fn chroma_from_spectrum(spectrum: &crate::analysis::dsp::Spectrum) -> [f64; 12] {
    let mut chroma = [0.0f64; 12];
    let frames = spectrum.frames();
    if frames == 0 {
        return chroma;
    }

    let nyquist = f64::from(spectrum.sample_rate) / 2.0;
    for k in 1..spectrum.bins {
        let hz = spectrum.bin_hz(k);
        if !(55.0..2500.0).contains(&hz) || hz >= nyquist {
            continue;
        }
        // MIDI note number, folded into the 0..12 pitch-class space.
        let midi = 69.0 + 12.0 * (hz / 440.0).log2();
        let class = ((midi.round() as i64).rem_euclid(12)) as usize;
        // Weight lower bins less: they carry fundamental uncertainty.
        let weight = if hz < 250.0 { 0.5 } else { 1.0 };
        for i in 0..frames {
            chroma[class] += f64::from(spectrum.frame(i)[k]) * weight;
        }
    }

    // Normalize to unit L2 so profile correlation is scale-free.
    let norm: f64 = (chroma.iter().map(|v| v * v).sum::<f64>()).sqrt();
    if norm > 1e-9 {
        for v in chroma.iter_mut() {
            *v /= norm;
        }
    }
    chroma
}

/// Correlates the chroma with all 24 rotated profiles; returns the best key.
pub fn estimate(samples: &[f32], sample_rate: u32) -> KeyEstimate {
    let chroma = chroma(samples, sample_rate);
    estimate_from_chroma(&chroma)
}

pub fn estimate_from_chroma(chroma: &[f64; 12]) -> KeyEstimate {
    // A zero vector has no pitch information. Choosing the first profile would
    // store an unsupported key/mode for silence or an empty spectrogram.
    if chroma.iter().all(|v| v.abs() <= 1e-12) {
        return KeyEstimate { key: None, mode: None, confidence: 0.0 };
    }

    let mut best: Option<(i64, i64, f64)> = None; // (key, mode, score)
    let mut second = f64::NEG_INFINITY;

    for (profile, mode_id) in [(&MAJOR, 0i64), (&MINOR, 1)] {
        for root in 0..12 {
            let mut dot = 0.0;
            let mut prof_norm = 0.0;
            let mut chroma_norm = 0.0;
            for i in 0..12 {
                let p = profile[i];
                let c = chroma[(i + root) % 12];
                dot += p * c;
                prof_norm += p * p;
                chroma_norm += c * c;
            }
            let score = dot / (prof_norm.sqrt() * chroma_norm.sqrt()).max(1e-9);
            let entry = (root as i64, mode_id, score);
            match best {
                None => best = Some(entry),
                Some(b) => {
                    if score > b.2 {
                        second = second.max(b.2);
                        best = Some(entry);
                    } else {
                        second = second.max(score);
                    }
                }
            }
        }
    }

    let Some((key, mode, score)) = best else {
        return KeyEstimate { key: None, mode: None, confidence: 0.0 };
    };
    let margin = (score - second.max(0.0)).clamp(0.0, 1.0);
    // A margin of ~0.1 over the field is already a clear winner for chroma.
    let confidence = (margin / 0.15).clamp(0.0, 1.0) * score.clamp(0.0, 1.0);
    KeyEstimate { key: Some(key), mode: Some(mode), confidence: confidence.clamp(0.0, 1.0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Builds a chord chroma: root, third and fifth with classic voice
    /// weights (root strongest). `third` selects the chord quality.
    fn chord_chroma(root: u8, third: u8, fifth: u8) -> [f64; 12] {
        let mut chroma = [0.0f64; 12];
        chroma[root as usize] = 1.0;
        chroma[(root + third) as usize % 12] = 0.8;
        chroma[(root + fifth) as usize % 12] = 0.7;
        let norm: f64 = (chroma.iter().map(|v| v * v).sum::<f64>()).sqrt();
        for v in chroma.iter_mut() {
            *v /= norm;
        }
        chroma
    }

    /// A C-major chord (C E G, root-weighted) is reported as C major.
    #[test]
    fn detects_c_major() {
        let est = estimate_from_chroma(&chord_chroma(0, 4, 7));
        assert_eq!(est.key, Some(0));
        assert_eq!(est.mode, Some(0));
        assert!(est.confidence > 0.0, "confidence {}", est.confidence);
    }

    /// An A-minor chord (A C E) is reported as A minor — the relative of C
    /// has the same pitch classes, so only the root weight tells them apart.
    #[test]
    fn detects_a_minor() {
        let est = estimate_from_chroma(&chord_chroma(9, 3, 7));
        assert_eq!(est.key, Some(9));
        assert_eq!(est.mode, Some(1));
    }

    /// Every rotation of a major triad lands on the matching key, major.
    #[test]
    fn all_major_rotations() {
        for root in 0..12u8 {
            let est = estimate_from_chroma(&chord_chroma(root, 4, 7));
            assert_eq!(est.key, Some(root as i64), "root {root}");
            assert_eq!(est.mode, Some(0), "root {root}");
        }
    }

    /// A flat (all-equal) chroma carries no pitch information: the best
    /// correlation is weak and confidence stays low.
    #[test]
    fn flat_chroma_has_low_confidence() {
        let est = estimate_from_chroma(&[1.0f64; 12]);
        assert!(est.confidence < 0.5, "confidence {}", est.confidence);
    }

    /// An empty chroma has no key or mode; silence must not invent C major.
    #[test]
    fn zero_chroma_has_no_key() {
        let est = estimate_from_chroma(&[0.0f64; 12]);
        assert_eq!(est.key, None);
        assert_eq!(est.mode, None);
        assert_eq!(est.confidence, 0.0);
    }

    /// The windowed estimator agrees on a synthetic sustained C-major chord:
    /// C4 + E4 + G4 + C5 with a slow envelope.
    #[test]
    fn estimate_from_signal() {
        let rate = 22050u32;
        let seconds = 8;
        let mut samples = vec![0.0f32; rate as usize * seconds];
        let freqs = [261.63f64, 329.63, 392.0, 523.25];
        for (i, s) in samples.iter_mut().enumerate() {
            let t = i as f64 / rate as f64;
            let env = (t / 0.2).min(1.0) * (1.0 - t / seconds as f64).max(0.0);
            let mut v = 0.0;
            for (n, f) in freqs.iter().enumerate() {
                v += (2.0 * std::f64::consts::PI * f * t).sin() / (n as f64 + 1.0);
            }
            *s = (v * env * 0.3) as f32;
        }
        let est = estimate(&samples, rate);
        let tonic = est.key.expect("a sustained chord has a key");
        let dist = (tonic.rem_euclid(12)).min(12 - tonic.rem_euclid(12));
        assert!(dist <= 2, "tonic {tonic} too far from C");
    }
}
