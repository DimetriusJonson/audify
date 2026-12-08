//! Full-file decoding + Chromaprint fingerprinting (plan §6).
//!
//! Unlike the analysis decoder (120 s window with a lead-in skip), the
//! fingerprint needs the *whole* track resampled to mono 11025 Hz i16.

use std::fs::File;
use std::path::Path;

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use symphonia::core::audio::{Audio, GenericAudioBufferRef};
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as SymError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::formats::TrackType;
use symphonia::core::formats::probe::Hint;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use thiserror::Error;

use crate::audio::pcm::{downmix, resample_mono};

/// Chromaprint's standard sample rate.
pub const FP_SAMPLE_RATE: u32 = 11_025;
/// Safety cap: a 30-minute track at 11025 Hz mono i16 is ~40 MB.
pub const FP_MAX_DURATION_S: u64 = 30 * 60;
/// Shorter PCM is not worth a lookup (plan §6.2).
pub const FP_MIN_DURATION_S: u64 = 5;

#[derive(Debug, Error)]
pub enum FingerprintError {
    #[error("неподдержанный кодек")]
    Codec,
    #[error("слишком короткий файл")]
    TooShort,
    #[error("файл не читается: {0}")]
    Io(#[from] std::io::Error),
    #[error("декодирование: {0}")]
    Decode(String),
    #[error("отпечаток: {0}")]
    Fp(String),
}

/// i16 PCM, mono, 11025 Hz — the Chromaprint input format.
pub struct PcmMono {
    pub samples: Vec<i16>,
    pub duration_s: u32,
}

/// The computed fingerprint, ready for the AcoustID request.
#[derive(Debug)]
pub struct Fingerprint {
    pub compressed: Vec<u8>,
    pub base64: String,
    pub hash: String,
    pub duration_s: u32,
    pub algo: u8,
}

/// Full decode of the file for fingerprinting: streams every packet,
/// downmixes to mono, resamples to 11025 Hz and converts f32 → i16.
pub fn decode_for_fingerprint(path: &Path) -> Result<PcmMono, FingerprintError> {
    let file = File::open(path)?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());

    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }

    let mut format = symphonia::default::get_probe()
        .probe(&hint, mss, FormatOptions::default(), MetadataOptions::default())
        .map_err(|_| FingerprintError::Codec)?;

    let track = format
        .default_track(TrackType::Audio)
        .ok_or(FingerprintError::Codec)?;
    let track_id = track.id;

    // Owned copies: the borrows into `format` must not outlive `next_packet`.
    let (sample_rate, channels, audio_params) = {
        let params = track
            .codec_params
            .as_ref()
            .and_then(|p| p.audio())
            .ok_or(FingerprintError::Codec)?;
        let sample_rate = params.sample_rate.ok_or(FingerprintError::Codec)?;
        let channels = params.channels.as_ref().map(|c| c.count() as u16).unwrap_or(1);
        (sample_rate, channels, params.clone())
    };

    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(&audio_params, &AudioDecoderOptions::default())
        .map_err(|_| FingerprintError::Codec)?;

    let mut mono: Vec<f32> = Vec::new();
    let mut interleaved: Vec<f32> = Vec::new();

    loop {
        let packet = match format.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) => break,
            Err(SymError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(_) => continue,
        };
        if packet.track_id != track_id {
            continue;
        }

        // Corrupted packets are dropped, not fatal (plan §6.2).
        let decoded = match decoder.decode(&packet) {
            Ok(d) => d,
            Err(SymError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(SymError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(_) => continue,
        };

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
        mono.extend_from_slice(&downmix(&interleaved, usize::from(channels.max(1)), frames));
    }

    if mono.is_empty() {
        return Err(FingerprintError::TooShort);
    }

    let samples = if sample_rate == FP_SAMPLE_RATE {
        mono
    } else {
        resample_mono(&mono, sample_rate, FP_SAMPLE_RATE).map_err(FingerprintError::Decode)?
    };

    // The duration is the actual PCM length, not the tag: AcoustID takes whole
    // seconds and is sensitive to mismatches (plan §6.2).
    let duration_s = (samples.len() as u64) / u64::from(FP_SAMPLE_RATE);
    if duration_s < FP_MIN_DURATION_S {
        return Err(FingerprintError::TooShort);
    }
    let duration_s = duration_s.min(FP_MAX_DURATION_S) as u32;
    let limit = duration_s as usize * FP_SAMPLE_RATE as usize;
    let samples = if samples.len() > limit { samples[..limit].to_vec() } else { samples };

    let pcm: Vec<i16> = samples
        .iter()
        .map(|s| (s.clamp(-1.0, 1.0) * 32767.0).round() as i16)
        .collect();

    Ok(PcmMono { samples: pcm, duration_s })
}

/// Compresses the raw fingerprint via Chromaprint's default config
/// (`preset_test2`, compatible with `fpcalc`).
pub fn fingerprint_pcm(pcm: &PcmMono) -> Result<Fingerprint, FingerprintError> {
    use base64::Engine as _;
    use rusty_chromaprint::{Configuration, FingerprintCompressor, Fingerprinter};

    let config = Configuration::preset_test2();
    let mut printer = Fingerprinter::new(&config);
    printer
        .start(FP_SAMPLE_RATE, 1)
        .map_err(|e| FingerprintError::Fp(e.to_string()))?;
    printer.consume(&pcm.samples);
    printer.finish();

    let compressor = FingerprintCompressor::from(&config);
    let compressed = compressor.compress(printer.fingerprint());
    let hash = blake3::hash(&compressed).to_hex().to_string();
    let base64 = URL_SAFE_NO_PAD.encode(&compressed);

    Ok(Fingerprint { compressed, base64, hash, duration_s: pcm.duration_s, algo: config.id() })
}

/// Decode + fingerprint in one call (CPU-heavy; run in `spawn_blocking`).
pub fn fingerprint_file(path: &Path) -> Result<Fingerprint, FingerprintError> {
    let pcm = decode_for_fingerprint(path)?;
    fingerprint_pcm(&pcm)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sine tone as 44.1/48 kHz PCM16 WAV — a decode+fingerprint fixture.
    fn tone_wav_bytes(sample_rate: u32, channels: usize, seconds: u64) -> Vec<u8> {
        let frames = sample_rate as usize * seconds as usize;
        let mut pcm = vec![0i16; frames * channels];
        for i in 0..frames {
            let v = (240.0
                * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / sample_rate as f32).sin())
                as i16;
            for c in 0..channels {
                pcm[i * channels + c] = v;
            }
        }
        let data_len = (pcm.len() * 2) as u32;
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(data_len + 36).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes()); // PCM
        out.extend_from_slice(&(channels as u16).to_le_bytes());
        out.extend_from_slice(&sample_rate.to_le_bytes());
        out.extend_from_slice(&(sample_rate * channels as u32 * 2).to_le_bytes());
        out.extend_from_slice(&(channels as u16 * 2).to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_len.to_le_bytes());
        for s in &pcm {
            out.extend_from_slice(&s.to_le_bytes());
        }
        out
    }

    fn write_tmp(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join("audify-fp-tests");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn fingerprint_is_stable_on_one_file() {
        let path = write_tmp("tone44.stereo.wav", &tone_wav_bytes(44_100, 2, 8));
        let a = fingerprint_file(&path).expect("fingerprint a");
        let b = fingerprint_file(&path).expect("fingerprint b");
        assert_eq!(a.hash, b.hash);
        assert_eq!(a.duration_s, 8);
        assert_eq!(a.algo, 1);
        assert!(!a.base64.is_empty());
    }

    #[test]
    fn mono_and_48k_decode_to_same_format() {
        let path = write_tmp("tone48.mono.wav", &tone_wav_bytes(48_000, 1, 6));
        let fp = fingerprint_file(&path).expect("fingerprint");
        assert_eq!(fp.duration_s, 6);
        assert!(!fp.compressed.is_empty());
    }

    #[test]
    fn too_short_file_is_rejected() {
        let path = write_tmp("tone.short.wav", &tone_wav_bytes(44_100, 1, 2));
        let err = fingerprint_file(&path).expect_err("too short");
        assert!(matches!(err, FingerprintError::TooShort), "{err}");
    }
}
