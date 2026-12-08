//! Missing-field detection, merge policy and the apply decision (plan §5.1, §8).

use serde::{Deserialize, Serialize};

use crate::models::MetadataCandidate;

/// A metadata field the file lacked at import time (plan §5.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MissingField {
    Title,
    Artist,
    Album,
    Year,
    Genre,
    TrackNo,
    DiscNo,
    Cover,
}

impl MissingField {
    pub fn as_str(self) -> &'static str {
        match self {
            MissingField::Title => "title",
            MissingField::Artist => "artist",
            MissingField::Album => "album",
            MissingField::Year => "year",
            MissingField::Genre => "genre",
            MissingField::TrackNo => "track_no",
            MissingField::DiscNo => "disc_no",
            MissingField::Cover => "cover",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "title" => Some(MissingField::Title),
            "artist" => Some(MissingField::Artist),
            "album" => Some(MissingField::Album),
            "year" => Some(MissingField::Year),
            "genre" => Some(MissingField::Genre),
            "track_no" => Some(MissingField::TrackNo),
            "disc_no" => Some(MissingField::DiscNo),
            "cover" => Some(MissingField::Cover),
            _ => None,
        }
    }
}

/// Serializes the missing-field list for `track_identification.missing_fields`.
pub fn missing_to_json(fields: &[MissingField]) -> String {
    serde_json::to_string(fields).unwrap_or_else(|_| "[]".into())
}

/// Parses the stored JSON list; unknown tokens are ignored.
pub fn missing_from_json(json: &str) -> Vec<MissingField> {
    serde_json::from_str::<Vec<String>>(json)
        .unwrap_or_default()
        .iter()
        .filter_map(|s| MissingField::parse(s))
        .collect()
}

// ---------------------------------------------------------------------------
// Placeholders (plan §5.1): known junk values that count as "missing".
// ---------------------------------------------------------------------------

fn is_placeholder_artist(value: &str) -> bool {
    matches!(
        value.trim().to_lowercase().as_str(),
        "unknown" | "unknown artist" | "various" | "va" | "неизвестный артист" | "неизвестен"
    )
}

fn is_placeholder_album(value: &str) -> bool {
    matches!(value.trim().to_lowercase().as_str(), "unknown" | "unknown album" | "singles" | "синглы" | "без альбома")
}

fn is_placeholder_title(value: &str, file_stem: &str) -> bool {
    let v = value.trim();
    let lower = v.to_lowercase();
    if matches!(lower.as_str(), "unknown" | "untitled" | "без названия" | "track" | "audio track") {
        return true;
    }
    // «01», «track 01», имя файла без расширения.
    if !v.is_empty() && v.chars().all(|c| c.is_ascii_digit()) {
        return true;
    }
    if let Some(rest) = lower.strip_prefix("track ") {
        if !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) {
            return true;
        }
    }
    !file_stem.is_empty() && v == file_stem
}

/// The tags the track currently has, for placeholder re-checks at apply time.
#[derive(Debug, Clone, Default)]
pub struct ExistingTags {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub year: Option<i32>,
    pub genre: Option<String>,
    pub track_no: Option<i32>,
    pub disc_no: Option<i32>,
    pub cover_path: Option<String>,
}

impl ExistingTags {
    /// True when the current value is absent or a known placeholder.
    pub fn title_missing(&self, file_stem: &str) -> bool {
        self.title.as_deref().is_none_or(|v| is_placeholder_title(v, file_stem))
    }
    pub fn artist_missing(&self) -> bool {
        self.artist.as_deref().is_none_or(is_placeholder_artist)
    }
    pub fn album_missing(&self) -> bool {
        self.album.as_deref().is_none_or(is_placeholder_album)
    }
    pub fn year_missing(&self) -> bool {
        self.year.is_none()
    }
    pub fn genre_missing(&self) -> bool {
        self.genre.as_deref().is_none_or(|v| v.trim().is_empty())
    }
    pub fn track_no_missing(&self) -> bool {
        self.track_no.is_none()
    }
    pub fn disc_no_missing(&self) -> bool {
        self.disc_no.is_none()
    }
    pub fn cover_missing(&self) -> bool {
        self.cover_path.as_deref().is_none_or(|v| v.trim().is_empty())
    }
}

// ---------------------------------------------------------------------------
// Apply decision (plan §4.5).
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// score ≥ auto_apply: apply automatically.
    AutoApply,
    /// review_score ≤ score < auto_apply: keep for manual review.
    Review,
    /// Below review_score (or no candidate at all): no match.
    NoMatch,
}

/// The thresholds the decision is made against (from settings, plan §16).
#[derive(Debug, Clone, Copy)]
pub struct Thresholds {
    pub auto_apply_score: f64,
    pub review_score: f64,
}

impl Default for Thresholds {
    fn default() -> Self {
        Self { auto_apply_score: 0.85, review_score: 0.65 }
    }
}

pub fn decide(score: Option<f64>, thresholds: Thresholds) -> Decision {
    match score {
        Some(s) if s >= thresholds.auto_apply_score => Decision::AutoApply,
        Some(s) if s >= thresholds.review_score => Decision::Review,
        _ => Decision::NoMatch,
    }
}

/// Which candidate fields are still applicable given what is missing now
/// (plan §8.1): normal existing values are never overwritten.
pub fn applicable_fields(
    candidate: &MetadataCandidate,
    missing: &[MissingField],
    existing: &ExistingTags,
    file_stem: &str,
) -> Vec<MissingField> {
    let mut out = Vec::new();
    let has = |f: MissingField| missing.contains(&f);

    if has(MissingField::Title)
        && candidate.title.is_some()
        && existing.title_missing(file_stem)
    {
        out.push(MissingField::Title);
    }
    if has(MissingField::Artist)
        && candidate.artist.is_some()
        && existing.artist_missing()
    {
        out.push(MissingField::Artist);
    }
    if has(MissingField::Album) && candidate.album.is_some() && existing.album_missing() {
        out.push(MissingField::Album);
    }
    if has(MissingField::Year) && candidate.year.is_some() && existing.year_missing() {
        out.push(MissingField::Year);
    }
    if has(MissingField::Genre) && candidate.genre.is_some() && existing.genre_missing() {
        out.push(MissingField::Genre);
    }
    if has(MissingField::TrackNo)
        && candidate.track_no.is_some()
        && existing.track_no_missing()
    {
        out.push(MissingField::TrackNo);
    }
    if has(MissingField::DiscNo)
        && candidate.disc_no.is_some()
        && existing.disc_no_missing()
    {
        out.push(MissingField::DiscNo);
    }
    if has(MissingField::Cover) && existing.cover_missing() {
        out.push(MissingField::Cover);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cand(title: Option<&str>) -> MetadataCandidate {
        MetadataCandidate {
            title: title.map(String::from),
            artist: Some("Marconi Union".into()),
            album: Some("Ambient Transmissions".into()),
            year: Some(2012),
            genre: Some("Ambient".into()),
            track_no: Some(1),
            disc_no: Some(1),
            ..Default::default()
        }
    }

    const ALL: &[MissingField] = &[
        MissingField::Title,
        MissingField::Artist,
        MissingField::Album,
        MissingField::Year,
        MissingField::Genre,
        MissingField::TrackNo,
        MissingField::DiscNo,
        MissingField::Cover,
    ];

    #[test]
    fn fills_only_missing_fields() {
        let existing = ExistingTags {
            title: Some("Weightless".into()),
            artist: Some("Somebody".into()),
            album: Some("Some Album".into()),
            year: Some(1999),
            genre: Some("Rock".into()),
            track_no: Some(3),
            disc_no: Some(1),
            cover_path: Some("covers/albums/x.jpg".into()),
        };
        let fields = applicable_fields(&cand(Some("Weightless")), ALL, &existing, "file");
        assert!(fields.is_empty(), "normal tags must not be touched: {fields:?}");
    }

    #[test]
    fn placeholder_values_count_as_missing() {
        let existing = ExistingTags {
            title: Some("track 01".into()),
            artist: Some("Unknown Artist".into()),
            album: Some("Синглы".into()),
            ..Default::default()
        };
        let fields = applicable_fields(&cand(Some("Weightless")), ALL, &existing, "file");
        assert!(fields.contains(&MissingField::Title));
        assert!(fields.contains(&MissingField::Artist));
        assert!(fields.contains(&MissingField::Album));
        assert!(fields.contains(&MissingField::Year));
        assert!(fields.contains(&MissingField::Cover));
    }

    #[test]
    fn title_equal_to_file_name_is_missing() {
        let existing = ExistingTags { title: Some("01 - intro".into()), ..Default::default() };
        assert!(existing.title_missing("01 - intro"));
        assert!(!existing.title_missing("other"));
    }

    #[test]
    fn decision_thresholds() {
        let t = Thresholds::default();
        assert_eq!(decide(Some(0.9), t), Decision::AutoApply);
        assert_eq!(decide(Some(0.85), t), Decision::AutoApply);
        assert_eq!(decide(Some(0.7), t), Decision::Review);
        assert_eq!(decide(Some(0.65), t), Decision::Review);
        assert_eq!(decide(Some(0.5), t), Decision::NoMatch);
        assert_eq!(decide(None, t), Decision::NoMatch);
    }

    #[test]
    fn missing_json_roundtrip() {
        let json = missing_to_json(&[MissingField::Title, MissingField::Cover]);
        assert_eq!(json, r#"["title","cover"]"#);
        assert_eq!(
            missing_from_json(&json),
            vec![MissingField::Title, MissingField::Cover]
        );
        assert!(missing_from_json("not json").is_empty());
    }
}
