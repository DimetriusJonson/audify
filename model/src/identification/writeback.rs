//! Tag write-back for identified tracks (plan §8.4).
//!
//! Writes only the fields that were actually applied, through a temporary
//! file + atomic rename, so a crash never leaves a half-written media file.
//! `file_hash` is deliberately NOT recomputed: it identifies the original
//! import source, and duplicate detection must keep matching it.

use std::path::{Path, PathBuf};

use lofty::file::{AudioFile, TaggedFileExt};
use lofty::tag::{Accessor, Tag};

/// The values to write into the file's tags (already merged/applied).
#[derive(Debug, Clone, Default)]
pub struct TagWrite {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub genre: Option<String>,
    pub year: Option<i32>,
    pub track_no: Option<i32>,
    pub disc_no: Option<i32>,
    /// Cover bytes to embed (jpeg/png/webp), when the track had no picture.
    pub cover: Option<Vec<u8>>,
}

/// Writes `write` into `path`'s tags: temp file → lofty re-check → atomic
/// rename. Returns the new file size on success. The original is only ever
/// replaced by a file lofty can read back.
pub fn write_tags(path: &Path, write: &TagWrite) -> Result<u64, String> {
    let mut tagged = lofty::read_from_path(path).map_err(|e| format!("read: {e}"))?;

    let duration_before = tagged.properties().duration();

    let tag = if let Some(t) = tagged.primary_tag_mut() {
        t
    } else {
        // No tag yet (e.g. a plain WAV): create the format's primary tag.
        let tag_type = tagged.file_type().primary_tag_type();
        tagged.insert_tag(Tag::new(tag_type));
        if let Some(t) = tagged.primary_tag_mut() {
            t
        } else {
            match tagged.first_tag_mut() {
                Some(t) => t,
                None => return Err("нет тега для записи".to_string()),
            }
        }
    };

    if let Some(title) = &write.title {
        tag.set_title(title.clone());
    }
    if let Some(artist) = &write.artist {
        tag.set_artist(artist.clone());
    }
    if let Some(album) = &write.album {
        tag.set_album(album.clone());
    }
    if let Some(genre) = &write.genre {
        tag.set_genre(genre.clone());
    }
    if let Some(year) = write.year {
        tag.set_date(lofty::tag::items::Timestamp { year: year as u16, ..Default::default() });
    }
    if let Some(track_no) = write.track_no {
        tag.set_track(track_no.max(0) as u32);
    }
    if let Some(disc_no) = write.disc_no {
        tag.set_disk(disc_no.max(0) as u32);
    }
    if let Some(album_artist) = &write.album_artist {
        // Not every format has a dedicated accessor field; ItemKey::AlbumArtist
        // is the portable route (ID3v2 TPE2, Vorbis ALBUMARTIST, MP4 iTun…).
        use lofty::tag::ItemKey;
        tag.insert_text(ItemKey::AlbumArtist, album_artist.clone());
    }
    if let Some(cover) = &write.cover {
        if tag.pictures().is_empty() {
            if let Some(mime) = mime_from_bytes(cover) {
                let picture = lofty::picture::Picture::unchecked(cover.clone())
                    .mime_type(mime)
                    .build();
                tag.push_picture(picture);
            }
        }
    }

    // Temp file next to the original, verified, then renamed over it.
    // `save_to_path` edits the file in place (opens read+write), so seed the
    // temp copy from the original first.
    let tmp = temp_path(path);
    std::fs::copy(path, &tmp).map_err(|e| format!("copy: {e}"))?;
    tagged
        .save_to_path(&tmp, lofty::config::WriteOptions::default())
        .map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("save: {e}")
        })?;

    // Verify the temp file opens and the duration survived the rewrite.
    let verify = lofty::read_from_path(&tmp)
        .map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("verify: {e}")
        })?;
    let duration_after = verify.properties().duration();
    if duration_before.as_millis().abs_diff(duration_after.as_millis()) > 1_000 {
        let _ = std::fs::remove_file(&tmp);
        return Err("длительность изменилась после записи тегов".into());
    }

    std::fs::rename(&tmp, path)
        .map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("rename: {e}")
        })
        .map(|()| std::fs::metadata(path).map(|m| m.len()).unwrap_or(0))
        .map_err(|e| format!("metadata: {e}"))
}

/// `<name>.audify-tmp.<ext>` next to the original.
fn temp_path(path: &Path) -> PathBuf {
    let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let ext = path.extension().map(|e| e.to_string_lossy().to_string()).unwrap_or_default();
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    if ext.is_empty() {
        parent.join(format!(".{stem}.audify-tmp"))
    } else {
        parent.join(format!("{stem}.audify-tmp.{ext}"))
    }
}

/// Image mime from the magic bytes CAA may return (jpeg/png/webp only).
fn mime_from_bytes(bytes: &[u8]) -> Option<lofty::picture::MimeType> {
    use lofty::picture::MimeType;
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(MimeType::Jpeg);
    }
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        return Some(MimeType::Png);
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        // lofty 0.26 has no WebP variant; the string mime is written verbatim.
        return Some(MimeType::Unknown("image/webp".into()));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A minimal valid 16-bit PCM WAV fixture (lofty reads/writes it losslessly).
    pub fn wav_bytes(seconds: u64, sample_rate: u32) -> Vec<u8> {
        let frames = sample_rate as usize * seconds as usize;
        let mut pcm = vec![0i16; frames];
        for i in 0..frames {
            pcm[i] = (8000.0
                * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / sample_rate as f32).sin())
                as i16;
        }
        let data_len = (pcm.len() * 2) as u32;
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(data_len + 36).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&sample_rate.to_le_bytes());
        out.extend_from_slice(&(sample_rate * 2).to_le_bytes());
        out.extend_from_slice(&2u16.to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_len.to_le_bytes());
        for s in &pcm {
            out.extend_from_slice(&s.to_le_bytes());
        }
        out
    }

    fn fixture_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "audify-tags-{}-{}",
            std::process::id(),
            tag
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn writes_applied_fields_and_preserves_audio() {
        let dir = fixture_dir("write");
        let path = dir.join("track.wav");
        std::fs::write(&path, wav_bytes(3, 44_100)).unwrap();

        let write = TagWrite {
            title: Some("Weightless".into()),
            artist: Some("Marconi Union".into()),
            year: Some(2012),
            ..Default::default()
        };
        let size = write_tags(&path, &write).expect("write tags");
        assert!(size > 0);

        // Only the applied fields changed; the audio still decodes.
        let meta = crate::importer::tags::read_audio_meta(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(meta.title.as_deref(), Some("Weightless"));
        assert_eq!(meta.artist.as_deref(), Some("Marconi Union"));
        assert_eq!(meta.year, Some(2012));
        assert!(meta.album.is_none());
        assert_eq!(meta.duration_ms, 3_000);

        // No temp files left behind.
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains("audify-tmp"))
            .collect();
        assert!(leftovers.is_empty());
    }

    #[test]
    fn missing_file_is_an_error() {
        let err = write_tags(Path::new("/nonexistent/x.wav"), &TagWrite::default());
        assert!(err.is_err());
    }

    #[test]
    fn mime_detection() {
        assert_eq!(mime_from_bytes(&[0xFF, 0xD8, 0xFF, 0x00]), Some(lofty::picture::MimeType::Jpeg));
        assert_eq!(mime_from_bytes(&[0x89, b'P', b'N', b'G']), Some(lofty::picture::MimeType::Png));
        assert_eq!(
            mime_from_bytes(b"RIFF....WEBPxxxx"),
            Some(lofty::picture::MimeType::Unknown("image/webp".into()))
        );
        assert_eq!(mime_from_bytes(b"nope"), None);
    }
}

