//! Shared mono-PCM helpers: channel downmix and resampling.
//!
//! Extracted from the analysis decoder so the fingerprint pipeline
//! (`identification::fingerprint`) resamples through the exact same rubato
//! setup instead of growing a second copy of the maths.

use rubato::{FixedAsync, PolynomialDegree, Resampler};

/// Averages channels down to mono. `buf` is interleaved.
pub fn downmix(buf: &[f32], channels: usize, frames: usize) -> Vec<f32> {
    if channels <= 1 {
        return buf.to_vec();
    }
    let mut mono = Vec::with_capacity(frames);
    for f in 0..frames {
        let mut sum = 0.0f32;
        for c in 0..channels {
            sum += buf[f * channels + c];
        }
        mono.push(sum / channels as f32);
    }
    mono
}

/// Mono resample through rubato's polynomial `Async` resampler.
pub fn resample_mono(samples: &[f32], from: u32, to: u32) -> Result<Vec<f32>, String> {
    let ratio = f64::from(to) / f64::from(from);
    // Relative ratio 4.0 comfortably covers 8 kHz … 192 kHz sources.
    let mut resampler = rubato::Async::<f32>::new_poly(
        ratio,
        4.0,
        PolynomialDegree::Quintic,
        4096,
        1,
        FixedAsync::Input,
    )
    .map_err(|e| format!("resampler: {e}"))?;

    let adapter =
        rubato::audioadapter_buffers::direct::InterleavedSlice::new(samples, 1, samples.len())
            .map_err(|e| format!("resample adapter: {e}"))?;

    let out = resampler
        .process_all(&adapter, samples.len(), None)
        .map_err(|e| format!("resample: {e}"))?;

    Ok(out.take_data())
}
