//! Short-time Fourier transform shared by tempo, key and feature extraction.
//!
//! Plan §5.2: Hann window 2048, hop 512 at the DSP sample rate.

use rustfft::FftPlanner;
use rustfft::num_complex::Complex;

pub const FFT_SIZE: usize = 2048;
pub const HOP: usize = 512;

/// Magnitude spectrogram: `frames × bins` row-major, bins = FFT_SIZE/2 + 1.
pub struct Spectrum {
    pub sample_rate: u32,
    pub hop: usize,
    pub bins: usize,
    /// Frames per second of the spectrogram (`sample_rate / hop`).
    pub frame_rate: f64,
    /// Row-major magnitudes.
    pub mags: Vec<f32>,
}

impl Spectrum {
    pub fn frames(&self) -> usize {
        self.mags.len().checked_div(self.bins).unwrap_or(0)
    }

    pub fn frame(&self, i: usize) -> &[f32] {
        &self.mags[i * self.bins..(i + 1) * self.bins]
    }

    /// Frequency of bin `k` in Hz.
    pub fn bin_hz(&self, k: usize) -> f64 {
        f64::from(self.sample_rate) * k as f64 / FFT_SIZE as f64
    }
}

/// Hann-windowed STFT with magnitude output. Input shorter than one window
/// yields an empty (but valid) spectrum.
pub fn stft(samples: &[f32], sample_rate: u32) -> Spectrum {
    let bins = FFT_SIZE / 2 + 1;
    let mut spectrum = Spectrum {
        sample_rate,
        hop: HOP,
        bins,
        frame_rate: f64::from(sample_rate) / HOP as f64,
        mags: Vec::new(),
    };

    if samples.len() < FFT_SIZE {
        return spectrum;
    }

    // Pre-compute the Hann window.
    let window: Vec<f32> = (0..FFT_SIZE)
        .map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / (FFT_SIZE - 1) as f32).cos())
        .collect();

    let mut planner = FftPlanner::new();
    let fft = planner.plan_fft_forward(FFT_SIZE);
    let mut buffer: Vec<Complex<f32>> = vec![Complex::new(0.0, 0.0); FFT_SIZE];
    let mut mags = Vec::with_capacity(bins * (1 + (samples.len() - FFT_SIZE) / HOP));

    let mut start = 0;
    while start + FFT_SIZE <= samples.len() {
        for (idx, (slot, &s)) in
            buffer.iter_mut().zip(&samples[start..start + FFT_SIZE]).enumerate()
        {
            *slot = Complex::new(s * window[idx], 0.0);
        }
        fft.process(&mut buffer);
        mags.extend(buffer.iter().take(bins).map(|c| c.norm()));
        start += HOP;
    }

    spectrum.mags = mags;
    spectrum
}

/// Spectral flux envelope: sum of positive magnitude deltas per frame.
/// Returns one value per spectrogram frame (frame 0 is zeros).
pub fn spectral_flux(spectrum: &Spectrum) -> Vec<f32> {
    let frames = spectrum.frames();
    let mut envelope = vec![0.0f32; frames];
    for (i, slot) in envelope.iter_mut().enumerate().skip(1) {
        let prev = spectrum.frame(i - 1);
        let curr = spectrum.frame(i);
        *slot = curr.iter().zip(prev).map(|(c, p)| (*c - *p).max(0.0)).sum();
    }
    envelope
}

/// Onsets: flux frames whose value exceeds the local mean by a margin and are
/// local maxima. Returns the frame indices.
pub fn onset_frames(flux: &[f32]) -> Vec<usize> {
    let mut onsets = Vec::new();
    const WINDOW: usize = 40; // ~1 s at hop 512 / 22.05 kHz
    for (i, &v) in flux.iter().enumerate() {
        if v <= 0.0 {
            continue;
        }
        let lo = i.saturating_sub(WINDOW);
        let hi = (i + WINDOW).min(flux.len());
        let mean: f32 = flux[lo..hi].iter().sum::<f32>() / (hi - lo) as f32;
        let left = i.checked_sub(1).and_then(|j| flux.get(j)).copied().unwrap_or(0.0);
        let right = flux.get(i + 1).copied().unwrap_or(0.0);
        if v > mean * 1.5 && v >= left && v >= right {
            onsets.push(i);
        }
    }
    onsets
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pure sine at `freq` Hz, `n` samples at `sr`.
    fn sine(freq: f64, n: usize, sr: u32, amp: f32) -> Vec<f32> {
        (0..n)
            .map(|i| (2.0 * std::f64::consts::PI * freq * i as f64 / sr as f64).sin() * amp as f64)
            .map(|v| v as f32)
            .collect()
    }

    #[test]
    fn bin_hz_maps_bins_to_hz() {
        let s = sine(440.0, FFT_SIZE * 2, 8000, 0.5);
        let spectrum = stft(&s, 8000);
        assert_eq!(spectrum.bin_hz(0), 0.0);
        // Nyquist lands on the last bin.
        assert!((spectrum.bin_hz(spectrum.bins - 1) - 4000.0).abs() < 1e-9);
        // Monotonically increasing.
        for k in 1..64 {
            assert!(spectrum.bin_hz(k) > spectrum.bin_hz(k - 1));
        }
    }

    #[test]
    fn stft_frame_count_and_empty_input() {
        // Shorter than one window: valid but empty spectrum.
        let short = sine(440.0, FFT_SIZE - 1, 8000, 0.5);
        assert_eq!(stft(&short, 8000).frames(), 0);

        // Exactly one window: one frame.
        let one = sine(440.0, FFT_SIZE, 8000, 0.5);
        assert_eq!(stft(&one, 8000).frames(), 1);

        // n samples: 1 + (n - FFT_SIZE) / HOP frames.
        let n = FFT_SIZE + 3 * HOP + 100; // partial trailing window is dropped
        let long = sine(440.0, n, 8000, 0.5);
        assert_eq!(stft(&long, 8000).frames(), 1 + (n - FFT_SIZE) / HOP);
    }

    #[test]
    fn stft_peak_bin_matches_sine_frequency() {
        let sr = 8000u32;
        let freq = 440.0;
        let spectrum = stft(&sine(freq, sr as usize * 2, sr, 0.8), sr);
        assert!(spectrum.frames() > 0);

        // The middle frame must peak next to the sine frequency.
        let mid = spectrum.frames() / 2;
        let frame = spectrum.frame(mid);
        let (mut best_k, mut best_v) = (0usize, 0.0f32);
        for (k, &m) in frame.iter().enumerate() {
            if m > best_v {
                best_v = m;
                best_k = k;
            }
        }
        let peak_hz = spectrum.bin_hz(best_k);
        // Hann main lobe spans ~±2 bins; allow a generous 3.
        let tolerance = 3.0 * spectrum.bin_hz(1);
        assert!(
            (peak_hz - freq).abs() <= tolerance,
            "peak at {peak_hz} Hz, expected ~{freq} Hz (±{tolerance})"
        );
        // A pure tone concentrates energy: the peak dwarfs the spectral mean.
        let mean: f32 = frame.iter().sum::<f32>() / frame.len() as f32;
        assert!(best_v > 20.0 * mean.max(1e-9));
    }

    #[test]
    fn flux_is_zero_on_frame_zero_and_peaks_after_a_burst() {
        let sr = 8000u32;
        // 6 frames of silence, then a burst that starts mid-stream. Frame `f`
        // covers samples [512f, 512f+2048), so frames 1–2 stay pure silence.
        let burst_start = 6 * HOP;
        let mut samples = vec![0.0f32; burst_start + 4 * HOP];
        for (i, s) in sine(1000.0, 4 * HOP, sr, 0.9).into_iter().enumerate() {
            samples[burst_start + i] = s;
        }
        let flux = spectral_flux(&stft(&samples, sr));

        assert_eq!(flux[0], 0.0, "frame 0 has no predecessor");
        // Silence produces no flux; the burst frames do.
        assert!(flux[1..3].iter().all(|&v| v < 1e-6));
        let peak = flux.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).unwrap().0;
        assert!(
            (3..burst_start / HOP + 6).contains(&peak),
            "flux peak at frame {peak}, expected near the burst"
        );
    }

    #[test]
    fn onsets_land_on_repeated_bursts() {
        let sr = 8000u32;
        // A burst of one frame's worth of samples every 8 frames.
        let period = 8 * HOP;
        let bursts = 24;
        let mut samples = vec![0.0f32; bursts * period + FFT_SIZE + HOP];
        for b in 0..bursts {
            let start = b * period;
            for (i, s) in sine(880.0, HOP, sr, 0.9).into_iter().enumerate() {
                samples[start + i] = s;
            }
        }
        let flux = spectral_flux(&stft(&samples, sr));
        let onsets = onset_frames(&flux);

        assert!(onsets.len() >= bursts / 2, "only {} onsets for {} bursts", onsets.len(), bursts);
        // Every onset sits near a burst start (frame b·8, ±4 frames of slop
        // for window overlap).
        for &o in &onsets {
            let nearest = (o as f64 / 8.0).round() as usize * 8;
            assert!(o as isize - nearest as isize <= 4 && o >= nearest.saturating_sub(4));
        }
        // Pure silence yields no onsets at all.
        let silent = vec![0.0f32; 8 * sr as usize];
        assert!(onset_frames(&spectral_flux(&stft(&silent, sr))).is_empty());
    }
}
