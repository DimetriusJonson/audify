//! Decoding an audio file into a mono float fragment for the DSP features.
//!
//! Only the codecs the importer itself accepts are decoded (symphonia, no
//! ffmpeg). A fragment — not the whole file — is analysed: for tracks longer
//! than [`ANALYZE_WINDOW_S`] the decoder drops the first ~17.5% of packets
//! (lead-in silence, intros) and stops after the window, which keeps CPU and
//! memory bounded.

use std::fs::File;
use std::path::Path;

use symphonia::core::audio::{Audio, GenericAudioBufferRef};
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::formats::TrackType;
use symphonia::core::formats::probe::Hint;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

use crate::error::AppError;

/// Longest stretch of audio analysed per track.
pub const ANALYZE_WINDOW_S: u64 = 120;
/// The plan asks for a 15–20% lead-in skip; 17.5% is the middle of that band.
const SKIP_PERMILLE: u64 = 175;

/// Target sample rate after resampling; all downstream DSP assumes it.
pub const DSP_RATE: u32 = 22050;

/// Decoded audio ready for feature extraction.
pub struct DecodedAudio {
    /// Mono samples at [`DSP_RATE`].
    pub samples: Vec<f32>,
    pub channels: u16,
    /// Sample rate of `samples` (always [`DSP_RATE`]).
    pub sample_rate: u32,
    /// Length of the analysed window in milliseconds.
    pub duration_ms: i64,
}

/// Containers symphonia 0.6 (with the workspace feature set) cannot decode —
/// the caller marks such tracks `skipped`, not `failed`.
pub fn codec_is_unsupported(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref(),
        Some("opus" | "oga" | "wma" | "wmv" | "wv" | "ape" | "mka")
    )
}

/// Opens `path`, decodes up to one analysis window and returns mono 22.05 kHz
/// samples. `Ok(None)` means the file produced no audible samples at all.
pub fn decode_fragment(path: &Path) -> Result<Option<DecodedAudio>, AppError> {
    let file =
        File::open(path).map_err(|e| AppError::Analysis(format!("{}: {e}", path.display())))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());

    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }

    let mut format = symphonia::default::get_probe()
        .probe(&hint, mss, FormatOptions::default(), MetadataOptions::default())
        .map_err(|e| AppError::Analysis(format!("probe failed: {e}")))?;

    let track = format
        .default_track(TrackType::Audio)
        .ok_or_else(|| AppError::Analysis("no audio track".into()))?;
    let track_id = track.id;

    // Owned copies: the borrows into `format` must not outlive `next_packet`.
    let (sample_rate, channels, audio_params) = {
        let params = track
            .codec_params
            .as_ref()
            .and_then(|p| p.audio())
            .ok_or_else(|| AppError::Analysis("codec has no audio parameters".into()))?;
        let sample_rate = params
            .sample_rate
            .ok_or_else(|| AppError::Analysis("codec has no sample rate".into()))?;
        let channels = params.channels.as_ref().map(|c| c.count() as u16).unwrap_or(1);
        (sample_rate, channels, params.clone())
    };

    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(&audio_params, &AudioDecoderOptions::default())
        .map_err(|e| AppError::Analysis(format!("decoder: {e}")))?;

    let window_frames = (ANALYZE_WINDOW_S * u64::from(sample_rate)) as usize;
    // Container duration (when known) → total sample count at the source rate.
    let total_samples = track.duration.zip(track.time_base).map(|(d, tb)| {
        tb.calc_duration(d).map(|t| t.as_secs().max(0) as u64 * u64::from(sample_rate))
    });
    let skip_frames = skip_frame_count(sample_rate, total_samples.flatten());
    let mut raw: Vec<f32> = Vec::new();
    let mut skipped = 0usize;
    let mut interleaved: Vec<f32> = Vec::new();

    'demux: loop {
        let packet = match format.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) => break,
            Err(SymError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(AppError::Analysis(format!("demux: {e}"))),
        };
        if packet.track_id != track_id {
            continue;
        }

        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            // Corrupted packet — drop it and continue.
            Err(SymError::DecodeError(_)) => continue,
            Err(SymError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(AppError::Analysis(format!("decode: {e}"))),
        };

        // One packet → interleaved f32 (symphonia converts the sample format).
        // The destination must be sized exactly to planes × frames, or
        // symphonia panics on a length mismatch.
        interleaved.clear();
        interleaved.resize(decoded.samples_interleaved(), 0.0);
        match decoded {
            GenericAudioBufferRef::U8(b) => b.copy_to_slice_interleaved::<f32, _>(&mut interleaved),
            GenericAudioBufferRef::U16(b) => {
                b.copy_to_slice_interleaved::<f32, _>(&mut interleaved)
            }
            GenericAudioBufferRef::U24(b) => {
                b.copy_to_slice_interleaved::<f32, _>(&mut interleaved)
            }
            GenericAudioBufferRef::U32(b) => {
                b.copy_to_slice_interleaved::<f32, _>(&mut interleaved)
            }
            GenericAudioBufferRef::S8(b) => b.copy_to_slice_interleaved::<f32, _>(&mut interleaved),
            GenericAudioBufferRef::S16(b) => {
                b.copy_to_slice_interleaved::<f32, _>(&mut interleaved)
            }
            GenericAudioBufferRef::S24(b) => {
                b.copy_to_slice_interleaved::<f32, _>(&mut interleaved)
            }
            GenericAudioBufferRef::S32(b) => {
                b.copy_to_slice_interleaved::<f32, _>(&mut interleaved)
            }
            GenericAudioBufferRef::F32(b) => {
                b.copy_to_slice_interleaved::<f32, _>(&mut interleaved)
            }
            GenericAudioBufferRef::F64(b) => {
                b.copy_to_slice_interleaved::<f32, _>(&mut interleaved)
            }
        }
        let frames = interleaved.len() / usize::from(channels.max(1));
        let mut mono = downmix(&interleaved, usize::from(channels.max(1)), frames);

        // Drop the lead-in before the window starts.
        if skipped < skip_frames {
            let take = (skip_frames - skipped).min(mono.len());
            mono.drain(..take);
            skipped += take;
            if mono.is_empty() {
                continue 'demux;
            }
        }
        let room = window_frames.saturating_sub(raw.len());
        raw.extend_from_slice(&mono[..room.min(mono.len())]);

        if raw.len() >= window_frames {
            break;
        }
    }

    if raw.is_empty() {
        return Ok(None);
    }

    // Resample to DSP_RATE when needed (rubato, polynomial interpolation).
    let samples =
        if sample_rate == DSP_RATE { raw } else { resample_mono(&raw, sample_rate, DSP_RATE)? };

    let duration_ms = (samples.len() as i64 * 1000) / i64::from(DSP_RATE);
    Ok(Some(DecodedAudio { samples, channels, sample_rate: DSP_RATE, duration_ms }))
}

/// How many source-rate frames to drop before analysing: ~17.5% of the track,
/// but never more than what still leaves a full window. Uses the container
/// duration when known; otherwise nothing is skipped.
fn skip_frame_count(sample_rate: u32, total_samples: Option<u64>) -> usize {
    let Some(total) = total_samples else {
        return 0;
    };
    let window = ANALYZE_WINDOW_S * u64::from(sample_rate);
    if total <= window {
        return 0;
    }
    let skip = total * SKIP_PERMILLE / 1000;
    skip.min(total.saturating_sub(window / 2)) as usize
}

/// Averages channels down to mono. `buf` is interleaved.
fn downmix(buf: &[f32], channels: usize, frames: usize) -> Vec<f32> {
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
fn resample_mono(samples: &[f32], from: u32, to: u32) -> Result<Vec<f32>, AppError> {
    use rubato::{FixedAsync, PolynomialDegree, Resampler};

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
    .map_err(|e| AppError::Analysis(format!("resampler: {e}")))?;

    let adapter =
        rubato::audioadapter_buffers::direct::InterleavedSlice::new(samples, 1, samples.len())
            .map_err(|e| AppError::Analysis(format!("resample adapter: {e}")))?;

    let out = resampler
        .process_all(&adapter, samples.len(), None)
        .map_err(|e| AppError::Analysis(format!("resample: {e}")))?;

    Ok(out.take_data())
}
