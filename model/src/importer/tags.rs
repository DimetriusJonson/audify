use lofty::file::{AudioFile, FileType, TaggedFileExt};
use lofty::tag::Accessor;

use crate::identification::merge::{ExistingTags, MissingField};

/// Everything the importer needs from one audio file, already sanitized into plain
/// Rust types (no lofty types escape this module).
#[derive(Debug, Clone, Default)]
pub struct AudioMeta {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub genre: Option<String>,
    pub year: Option<u16>,
    pub track_no: Option<u32>,
    pub disc_no: Option<u32>,
    pub duration_ms: i64,
    pub codec: Option<String>,
    pub bitrate: Option<u32>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u8>,
    pub picture: Option<PictureData>,
}

#[derive(Debug, Clone)]
pub struct PictureData {
    pub mime_ext: Option<String>,
    pub data: Vec<u8>,
}

/// Reads tags + properties from already-loaded file bytes.
///
/// A file without any readable tags is fine: the caller applies fallback names.
/// A file whose container cannot be parsed at all is an error.
pub fn read_audio_meta(bytes: &[u8]) -> Result<AudioMeta, lofty::error::FileParseError> {
    let tagged = lofty::probe::Probe::new(std::io::Cursor::new(bytes)).guess_file_type()?.read()?;

    let tag = tagged.primary_tag().or_else(|| tagged.first_tag());

    let mut meta = AudioMeta::default();

    if let Some(tag) = tag {
        let text = |value: Option<std::borrow::Cow<'_, str>>| {
            value.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
        };
        meta.title = text(tag.title());
        meta.artist = text(tag.artist());
        meta.album = text(tag.album());
        meta.genre = text(tag.genre());
        meta.year = tag.date().map(|d| d.year).filter(is_plausible_year);
        meta.track_no = tag.track().filter(|&t| t > 0);
        meta.disc_no = tag.disk().filter(|&d| d > 0);

        if let Some(picture) = tag.pictures().first().filter(|p| !p.data().is_empty()) {
            meta.picture = Some(PictureData {
                mime_ext: picture.mime_type().and_then(|m| m.ext()).map(str::to_string),
                data: picture.data().to_vec(),
            });
        }
    }

    let props = tagged.properties();
    meta.duration_ms = props.duration().as_millis() as i64;
    meta.bitrate = props.audio_bitrate().or(props.overall_bitrate());
    meta.sample_rate = props.sample_rate();
    meta.channels = props.channels();
    meta.codec = Some(codec_name(tagged.file_type()));

    Ok(meta)
}

impl AudioMeta {
    /// The fields the file lacks (or carries only as a known placeholder),
    /// plan §5.1. Call **before** the importer substitutes fallback names.
    pub fn missing_fields(&self, file_stem: &str) -> Vec<MissingField> {
        let existing = ExistingTags {
            title: self.title.clone(),
            artist: self.artist.clone(),
            album: self.album.clone(),
            year: self.year.map(i32::from),
            genre: self.genre.clone(),
            track_no: self.track_no.map(|t| t as i32),
            disc_no: self.disc_no.map(|d| d as i32),
            cover_path: None,
        };

        let mut out = Vec::new();
        if existing.title_missing(file_stem) {
            out.push(MissingField::Title);
        }
        if existing.artist_missing() {
            out.push(MissingField::Artist);
        }
        if existing.album_missing() {
            out.push(MissingField::Album);
        }
        if existing.year_missing() {
            out.push(MissingField::Year);
        }
        if existing.genre_missing() {
            out.push(MissingField::Genre);
        }
        if existing.track_no_missing() {
            out.push(MissingField::TrackNo);
        }
        if existing.disc_no_missing() {
            out.push(MissingField::DiscNo);
        }
        if self.picture.is_none() {
            out.push(MissingField::Cover);
        }
        out
    }
}

fn is_plausible_year(year: &u16) -> bool {
    (1900..=2100).contains(year)
}

/// Keeps only plausible years; everything else becomes `None`.
pub fn sanitize_year(year: Option<u16>) -> Option<i32> {
    year.filter(|y| (1900..=2100).contains(y)).map(i32::from)
}

fn codec_name(file_type: FileType) -> String {
    match file_type {
        FileType::Aac => "aac".into(),
        FileType::Aiff => "aiff".into(),
        FileType::Ape => "ape".into(),
        FileType::Dff => "dff".into(),
        FileType::Dsf => "dsf".into(),
        FileType::Flac => "flac".into(),
        FileType::Mpeg => "mpeg".into(),
        FileType::Mp4 => "mp4".into(),
        FileType::Mpc => "mpc".into(),
        FileType::Opus => "opus".into(),
        FileType::Vorbis => "vorbis".into(),
        FileType::Speex => "speex".into(),
        FileType::Wav => "wav".into(),
        FileType::WavPack => "wavpack".into(),
        FileType::Custom(name) => name.to_string(),
        _ => "unknown".into(),
    }
}

/// Year extraction from a free-form tag string ("1999", "1999-05", "Best of 2001").
pub fn year_from_text(text: Option<&str>) -> Option<u16> {
    let digits: String = text?.chars().filter(char::is_ascii_digit).collect();
    let year: u16 = digits.get(..4)?.parse().ok()?;
    is_plausible_year(&year).then_some(year)
}
