//! Decoding an audio file: one streaming pass over the whole file feeds both
//! the ITU-R BS.1770 / EBU R128 normalization measurement (`doc/spotify-
//! normalization-plan.md` §3) and the existing mono 22.05 kHz DSP fragment.
//!
//! The normalization measurement sees the *whole* track on the original
//! channels and sample rate — no lead-in skip, no downmix, no resampling.
//! The DSP fragment keeps the old bounded behaviour (120 s window after a
//! ~17.5% lead-in skip), so PCM never accumulates in RAM beyond one window.

use std::fs::File;
use std::path::Path;

use ebur128::{EbuR128, Mode};
use symphonia::core::audio::{Audio, GenericAudioBufferRef};
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::formats::TrackType;
use symphonia::core::formats::probe::Hint;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

use crate::error::AppError;

/// Longest stretch of audio analysed per track (DSP fragment only).
pub const ANALYZE_WINDOW_S: u64 = 120;
/// The plan asks for a 15–20% lead-in skip; 17.5% is the middle of that band.
const SKIP_PERMILLE: u64 = 175;

/// Target sample rate after resampling; all downstream DSP assumes it.
pub const DSP_RATE: u32 = 22050;

/// Whole-track loudness measurement per ITU-R BS.1770 / EBU R128. Both
/// fields stay `None` when the analyzer could not run (unsupported layout
/// or rate) or the signal was silent — the player then leaves the track
/// untouched instead of guessing.
#[derive(Debug, Clone, Copy, Default)]
pub struct NormalizationMeasurement {
    /// Integrated loudness (LUFS-I) of the whole track.
    pub integrated_lufs: Option<f64>,
    /// Maximum true peak of the whole track in dBTP (4x oversampled).
    pub true_peak_dbtp: Option<f64>,
}

/// Mono float fragment for the DSP features.
pub struct DecodedAudio {
    /// Mono samples at [`DSP_RATE`].
    pub samples: Vec<f32>,
    pub channels: u16,
    pub sample_rate: u32,
    /// Length of the analysed window in milliseconds.
    pub duration_ms: i64,
}

/// The two products of one streaming decode pass.
pub struct DecodedAnalysis {
    /// Bounded window for `features::extract` (old semantics, unchanged).
    pub fragment: DecodedAudio,
    /// Whole-track BS.1770 measurement.
    pub normalization: NormalizationMeasurement,
}

/// Containers symphonia 0.6 (with the workspace feature set) cannot decode —
/// the caller marks such tracks `skipped`, not `failed`.
pub fn codec_is_unsupported(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref(),
        Some("opus" | "oga" | "wma" | "wmv" | "wv" | "ape" | "mka")
    )
}

/// Opens `path` and decodes the *whole* file in one pass: every packet goes
/// into the BS.1770 analyzer on its original channels/rate, while the mono
/// DSP fragment is assembled as before (lead-in skip + 120 s window).
/// `Ok(None)` means the file produced no samples at all.
pub fn decode_analysis(path: &Path) -> Result<Option<DecodedAnalysis>, AppError> {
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

    // BS.1770 analyzer on the original layout. Only mono/stereo layouts are
    // measured for now (plan §3.1: exotic layouts stay NULL rather than risk
    // a wrong channel order); analyzer/rate failures degrade the same way —
    // the DSP fragment is still built, normalization fields stay `None`.
    let mut ebu = if (1..=2).contains(&channels) {
        match EbuR128::new(u32::from(channels), sample_rate, Mode::I | Mode::TRUE_PEAK) {
            Ok(ebu) => Some(ebu),
            Err(err) => {
                tracing::debug!("ebur128 init failed ({err}), normalization unavailable");
                None
            }
        }
    } else {
        None
    };

    let window_frames = (ANALYZE_WINDOW_S * u64::from(sample_rate)) as usize;
    // Container duration (when known) → total sample count at the source rate.
    let total_samples = track.duration.zip(track.time_base).map(|(d, tb)| {
        tb.calc_duration(d).map(|t| t.as_secs().max(0) as u64 * u64::from(sample_rate))
    });
    let skip_frames = skip_frame_count(sample_rate, total_samples.flatten());
    let mut raw: Vec<f32> = Vec::new();
    let mut skipped = 0usize;
    let mut interleaved: Vec<f32> = Vec::new();
    let mut saw_audio = false;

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
        if frames == 0 {
            continue 'demux;
        }
        saw_audio = true;

        // The measurement happens BEFORE any skip/downmix/resampling: BS.1770
        // is defined on the raw signal. A measurement error never fails the
        // analysis — the normalization fields just stay `None`.
        // Analyzer broke mid-stream (rate/channel mismatch, allocation) —
        // drop the measurement; the DSP fragment keeps working.
        if ebu.as_mut().is_some_and(|e| e.add_frames_f32(&interleaved).is_err()) {
            ebu = None;
        }

        let mut mono = downmix(&interleaved, usize::from(channels.max(1)), frames);

        // Drop the lead-in before the DSP window starts.
        if skipped < skip_frames {
            let take = (skip_frames - skipped).min(mono.len());
            mono.drain(..take);
            skipped += take;
            if mono.is_empty() {
                continue 'demux;
            }
        }
        // Keep feeding until the window is full, then stop accumulating —
        // but the demux loop runs to the end of the file either way.
        let room = window_frames.saturating_sub(raw.len());
        raw.extend_from_slice(&mono[..room.min(mono.len())]);
    }

    if !saw_audio || raw.is_empty() {
        return Ok(None);
    }

    let normalization = finish_measurement(ebu.as_ref());

    // Resample to DSP_RATE when needed (rubato, polynomial interpolation).
    let samples =
        if sample_rate == DSP_RATE { raw } else { resample_mono(&raw, sample_rate)? };

    let duration_ms = (samples.len() as i64 * 1000) / i64::from(DSP_RATE);
    Ok(Some(DecodedAnalysis {
        fragment: DecodedAudio { samples, channels, sample_rate: DSP_RATE, duration_ms },
        normalization,
    }))
}

/// Turns the finished analyzer state into stored values. Silence (or a track
/// below the BS.1770 gating threshold) yields `None`s: the player leaves such
/// tracks untouched instead of normalizing them into the floor.
fn finish_measurement(ebu: Option<&EbuR128>) -> NormalizationMeasurement {
    let Some(ebu) = ebu else {
        return NormalizationMeasurement::default();
    };
    let integrated_lufs = ebu
        .loudness_global()
        .ok()
        .filter(|v| v.is_finite() && *v > -69.5);
    // true_peak() returns a linear amplitude; convert to dBTP and treat
    // digital silence as `None` rather than −120 dB (plan §1).
    let max_tp = (0..ebu.channels())
        .filter_map(|ch| ebu.true_peak(ch).ok())
        .fold(0.0_f64, f64::max);
    let true_peak_dbtp =
        if max_tp > 1e-12 { Some(20.0 * max_tp.log10()) } else { None };
    NormalizationMeasurement { integrated_lufs, true_peak_dbtp }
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

/// A resample of the raw mono window down to [`DSP_RATE`].
fn resample_mono(samples: &[f32], from: u32) -> Result<Vec<f32>, AppError> {
    if from == DSP_RATE {
        return Ok(samples.to_vec());
    }
    crate::audio::pcm::resample_mono(samples, from, DSP_RATE).map_err(AppError::Analysis)
}

/// Downmix to mono for the DSP fragment (the ebur128 measurement already saw
/// the untouched interleaved signal).
fn downmix(buf: &[f32], channels: usize, frames: usize) -> Vec<f32> {
    crate::audio::pcm::downmix(buf, channels, frames)
}
