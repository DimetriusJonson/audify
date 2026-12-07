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
