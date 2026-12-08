//! MusicBrainz + Cover Art Archive client (plan §7.3, §7.4).

use serde::Deserialize;

use super::providers::{LookupRequest, LookupResult, ProviderError, RateLimiter};
use super::{USER_AGENT, fingerprint::Fingerprint};
use crate::models::MetadataCandidate;

pub const MB_BASE: &str = "https://musicbrainz.org/ws/2";
pub const CAA_BASE: &str = "https://coverartarchive.org";
/// CAA images: 20 s timeout, 5 MB cap, jpeg/png/webp only (plan §7.4).
pub const CAA_MAX_BYTES: usize = 5 * 1024 * 1024;
const MB_INTERVAL_MS: u64 = 1000;
const CAA_INTERVAL_MS: u64 = 1000;

pub struct MbClient {
    http: reqwest::Client,
    limiter: RateLimiter,
    caa_limiter: RateLimiter,
}

// --- response shapes (only the fields we consume) -------------------------

#[derive(Debug, Deserialize)]
struct MBRecording {
    #[serde(default)]
    title: Option<String>,
    #[serde(default, rename = "artist-credit")]
    artist_credit: Vec<MBArtistCredit>,
    #[serde(default)]
    releases: Vec<MBRelease>,
    #[serde(default)]
    genres: Vec<MBGenre>,
    #[serde(default)]
    tags: Vec<MBTag>,
}

#[derive(Debug, Clone, Deserialize)]
struct MBArtistCredit {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    artist: Option<MBArtist>,
}

#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
struct MBArtist {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
struct MBRelease {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    title: Option<String>,
    /// `YYYY`, `YYYY-MM` or `YYYY-MM-DD`.
    #[serde(default)]
    date: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    country: Option<String>,
    #[serde(default, rename = "release-group")]
    release_group: Option<MBReleaseGroup>,
    #[serde(default)]
    genres: Vec<MBGenre>,
    #[serde(default)]
    tags: Vec<MBTag>,
    #[serde(default)]
    media: Vec<MBMedia>,
    #[serde(default, rename = "artist-credit")]
    artist_credit: Vec<MBArtistCredit>,
}

#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
struct MBReleaseGroup {
    #[serde(default)]
    id: Option<String>,
    #[serde(default, rename = "primary-type")]
    primary_type: Option<String>,
    #[serde(default)]
    genres: Vec<MBGenre>,
    #[serde(default)]
    tags: Vec<MBTag>,
}

#[derive(Debug, Clone, Deserialize)]
struct MBMedia {
    #[serde(default)]
    position: Option<i32>,
    #[serde(default)]
    format: Option<String>,
    #[serde(default)]
    tracks: Vec<MBTrack>,
}

#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
struct MBTrack {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    position: Option<i32>,
    #[serde(default)]
    number: Option<String>,
    /// Track length in milliseconds.
    #[serde(default)]
    length: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
struct MBGenre {
    #[serde(default)]
    name: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct MBTag {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    count: Option<i64>,
}

impl MbClient {
    pub fn new(http: reqwest::Client) -> Self {
        Self {
            http,
            limiter: RateLimiter::new(std::time::Duration::from_millis(MB_INTERVAL_MS)),
            caa_limiter: RateLimiter::new(std::time::Duration::from_millis(CAA_INTERVAL_MS)),
        }
    }

    /// Fetches the recording and picks the best release (plan §7.3 scoring).
    /// `Ok(None)` when the recording itself is missing.
    pub async fn enrich(
        &self,
        recording_mbid: &str,
        duration_s: u32,
        req: &LookupRequest,
    ) -> Result<Option<LookupResult>, ProviderError> {
        let url = format!("{MB_BASE}/recording/{recording_mbid}");
        let mut last_err = None;
        let mut backoff = std::time::Duration::from_secs(1);

        // 3 attempts on 5xx/429 (plan §7.3).
        for attempt in 0..3 {
            self.limiter.wait().await;
            let resp = self
                .http
                .get(&url)
                .header(reqwest::header::USER_AGENT, USER_AGENT)
                .query(&[("inc", "artist-credits+releases+release-groups+genres+tags"), ("fmt", "json")])
                .send()
                .await;

            let resp = match resp {
                Ok(r) => r,
                Err(e) => {
                    last_err = Some(ProviderError::Transient(format!("musicbrainz: {e}")));
                    if attempt < 2 {
                        tokio::time::sleep(backoff).await;
                        backoff *= 2;
                        continue;
                    }
                    break;
                }
            };

            let status = resp.status();
            if status == reqwest::StatusCode::NOT_FOUND {
                return Ok(None);
            }
            if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
                let retry = resp
                    .headers()
                    .get(reqwest::header::RETRY_AFTER)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse::<u64>().ok())
                    .unwrap_or(5);
                self.limiter.cool_down(std::time::Duration::from_secs(retry)).await;
                last_err = Some(ProviderError::RateLimited(format!("Retry-After: {retry}s")));
                if attempt < 2 {
                    continue;
                }
                break;
            }
            if status.is_server_error() {
                last_err = Some(ProviderError::Transient(format!("musicbrainz: HTTP {status}")));
                if attempt < 2 {
                    tokio::time::sleep(backoff).await;
                    backoff *= 2;
                    continue;
                }
                break;
            }
            if !status.is_success() {
                return Err(ProviderError::Transient(format!("musicbrainz: HTTP {status}")));
            }

            let rec: MBRecording = resp
                .json()
                .await
                .map_err(|e| ProviderError::Transient(format!("musicbrainz: битый JSON: {e}")))?;

            return Ok(Some(self.build_candidate(&rec, duration_s, req)));
        }

        Err(last_err.unwrap_or_else(|| ProviderError::Transient("musicbrainz: unparsed".into())))
    }

    /// Assembles the candidate: recording fields + best release (plan §7.3).
    fn build_candidate(
        &self,
        rec: &MBRecording,
        duration_s: u32,
        _req: &LookupRequest,
    ) -> LookupResult {
        let artist_credit = credit_name(&rec.artist_credit);
        let recording_artist_id = rec
            .artist_credit
            .first()
            .and_then(|c| c.artist.as_ref())
            .and_then(|a| a.id.clone());

        let best = pick_release(&rec.releases, duration_s, artist_credit.as_deref());

        // Genre: release group → release → recording → tags (plan §7.3).
        let genre = best
            .and_then(|r| r.release_group.as_ref())
            .and_then(|rg| first_genre(rg))
            .or_else(|| best.and_then(first_genre_of_release))
            .or_else(|| first_genre(rec))
            .or_else(|| first_tag(rec));

        let candidate = MetadataCandidate {
            title: rec.title.clone().filter(|s| !s.trim().is_empty()),
            artist: artist_credit.clone().filter(|s| !s.trim().is_empty()),
            album: best.and_then(|r| r.title.clone()).filter(|s| !s.trim().is_empty()),
            album_artist: best.and_then(|r| credit_name(&r.artist_credit)).filter(|s| !s.trim().is_empty()),
            year: best.and_then(|r| r.date.as_deref()).and_then(year_from_date),
            genre,
            track_no: None,
            disc_no: None,
            acoustid_id: None,
            recording_mbid: None,
            release_mbid: best.and_then(|r| r.id.clone()),
            release_group_mbid: best
                .and_then(|r| r.release_group.as_ref())
                .and_then(|rg| rg.id.clone()),
            artist_mbid: recording_artist_id,
            cover_available: false,
        };

        let (track_no, disc_no, medium_format) = best
            .map(|r| track_positions(r))
            .unwrap_or((None, None, None));
        let _ = medium_format;
        let candidate = MetadataCandidate {
            track_no: track_no.or(candidate.track_no),
            disc_no: disc_no.or(candidate.disc_no),
            ..candidate
        };

        // The AcoustID score is kept by the caller; here we only report source.
        LookupResult { candidate, acoustid_id: None, score: None, source: "musicbrainz".to_string(), cover_available: false }
    }

    /// Checks Cover Art Archive for the release (fallback: release group).
    /// A 404 is not an error — just no cover (plan §7.4).
    pub async fn fetch_cover(&self, release_mbid: Option<&str>, rg_mbid: Option<&str>) -> Result<Option<Vec<u8>>, ProviderError> {
        for base in [
            release_mbid.map(|m| format!("{CAA_BASE}/release/{m}/front-500")),
            rg_mbid.map(|m| format!("{CAA_BASE}/release-group/{m}/front-500")),
        ]
        .into_iter()
        .flatten()
        {
            self.caa_limiter.wait().await;
            let resp = self
                .http
                .get(&base)
                .header(reqwest::header::USER_AGENT, USER_AGENT)
                .send()
                .await
                .map_err(|e| ProviderError::Transient(format!("caa: {e}")))?;

            if resp.status() == reqwest::StatusCode::NOT_FOUND {
                continue;
            }
            if !resp.status().is_success() {
                return Err(ProviderError::Transient(format!("caa: HTTP {}", resp.status())));
            }

            let mime = resp
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_string();
            if !matches!(mime.as_str(), "image/jpeg" | "image/png" | "image/webp") {
                continue;
            }

            let bytes = resp
                .bytes()
                .await
                .map_err(|e| ProviderError::Transient(format!("caa: {e}")))?;
            if bytes.len() > CAA_MAX_BYTES {
                continue;
            }
            // Header check through imagesize (plan §7.4).
            if imagesize::blob_size(&bytes).is_err() {
                continue;
            }
            return Ok(Some(bytes.to_vec()));
        }
        Ok(None)
    }
}

fn first_genre<T>(holder: T) -> Option<String>
where
    T: GenresHolder,
{
    holder.genres().and_then(|g| g.first()).and_then(|g| g.name.clone()).filter(|s| !s.trim().is_empty())
}

trait GenresHolder {
    fn genres(&self) -> Option<&Vec<MBGenre>>;
}

impl GenresHolder for MBRecording {
    fn genres(&self) -> Option<&Vec<MBGenre>> {
        Some(&self.genres)
    }
}

impl GenresHolder for MBReleaseGroup {
    fn genres(&self) -> Option<&Vec<MBGenre>> {
        Some(&self.genres)
    }
}

impl<T: GenresHolder> GenresHolder for &T {
    fn genres(&self) -> Option<&Vec<MBGenre>> {
        (*self).genres()
    }
}

fn first_genre_of_release(release: &MBRelease) -> Option<String> {
    release.genres.first().and_then(|g| g.name.clone()).filter(|s| !s.trim().is_empty())
}

fn first_tag(rec: &MBRecording) -> Option<String> {
    let mut tags = rec.tags.clone();
    tags.sort_by_key(|t| std::cmp::Reverse(t.count.unwrap_or(0)));
    tags.first().and_then(|t| t.name.clone()).filter(|s| !s.trim().is_empty())
}

fn credit_name(credit: &[MBArtistCredit]) -> Option<String> {
    let mut out = String::new();
    for c in credit {
        if let Some(name) = &c.name {
            out.push_str(name);
        }
    }
    (!out.trim().is_empty()).then_some(out)
}

fn year_from_date(date: &str) -> Option<i32> {
    let year: String = date.chars().take(4).collect();
    if year.len() == 4 && year.chars().all(|c| c.is_ascii_digit()) {
        year.parse().ok()
    } else {
        None
    }
}

/// `(track_no, disc_no, medium_format)` of the first medium containing a track
/// whose position matches; MVP takes the first medium with tracks.
fn track_positions(release: &MBRelease) -> (Option<i32>, Option<i32>, Option<String>) {
    for media in &release.media {
        if let Some(track) = media.tracks.first() {
            let number = track
                .position
                .or_else(|| track.number.as_deref().and_then(|n| n.parse().ok()));
            return (number, media.position, media.format.clone());
        }
    }
    (None, None, None)
}

/// Release ranking (plan §7.3): Official +3, Album +2, EP +1, date +1,
/// |length/1000 − duration| ≤ 3 s +2, Compilation −2. Ties: earlier date,
/// then shorter title.
fn release_score(release: &MBRelease, duration_s: u32, recording_artist: Option<&str>) -> i32 {
    let mut score = 0;
    let rg_type = release
        .release_group
        .as_ref()
        .and_then(|rg| rg.primary_type.as_deref())
        .unwrap_or("")
        .to_lowercase();

    if release.status.as_deref() == Some("Official") {
        score += 3;
    }
    match rg_type.as_str() {
        "album" => score += 2,
        "ep" => score += 1,
        "compilation" => {
            let is_various = recording_artist
                .map(|a| a.trim().eq_ignore_ascii_case("Various Artists"))
                .unwrap_or(false);
            if !is_various {
                score -= 2;
            }
        }
        _ => {}
    }
    if year_from_date(release.date.as_deref().unwrap_or("")).is_some() {
        score += 1;
    }
    let track_ms = release.media.iter().flat_map(|m| m.tracks.iter()).find_map(|t| t.length);
    if let Some(ms) = track_ms {
        let diff = (ms as f64 / 1000.0 - duration_s as f64).abs();
        if diff <= 3.0 {
            score += 2;
        }
    }
    score
}

fn pick_release<'a>(
    releases: &'a [MBRelease],
    duration_s: u32,
    recording_artist: Option<&str>,
) -> Option<&'a MBRelease> {
    releases.iter().max_by(|a, b| {
        let sa = release_score(a, duration_s, recording_artist);
        let sb = release_score(b, duration_s, recording_artist);
        sa.cmp(&sb)
            // Tie: earlier date first (unknown date loses)…
            .then_with(|| {
                let da = a.date.as_deref().unwrap_or("9999");
                let db = b.date.as_deref().unwrap_or("9999");
                db.cmp(da)
            })
            // …then the shorter title.
            .then_with(|| {
                let la = a.title.as_deref().map(str::len).unwrap_or(usize::MAX);
                let lb = b.title.as_deref().map(str::len).unwrap_or(usize::MAX);
                lb.cmp(&la)
            })
    })
}

/// Exposed for tests: fingerprint duration is what the release match uses.
#[allow(dead_code)]
pub fn cover_url(release_mbid: Option<&str>, rg_mbid: Option<&str>) -> Option<String> {
    release_mbid
        .map(|m| format!("{CAA_BASE}/release/{m}/front-500"))
        .or_else(|| rg_mbid.map(|m| format!("{CAA_BASE}/release-group/{m}/front-500")))
}

#[allow(dead_code)]
pub fn fingerprint_placeholder(_fp: &Fingerprint) {}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(json: &str) -> MBRelease {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn official_album_beats_bootleg() {
        let official = release(r#"{
            "title": "Ambient Transmissions", "date": "2012-05", "status": "Official",
            "release-group": {"primary-type": "Album"},
            "media": [{"position": 1, "tracks": [{"position": 1, "length": 485000}]}]
        }"#);
        let bootleg = release(r#"{
            "title": "Ambient Transmissions", "date": "2012-05", "status": "Bootleg",
            "release-group": {"primary-type": "Album"},
            "media": [{"position": 1, "tracks": [{"position": 1, "length": 485000}]}]
        }"#);
        let releases = [bootleg, official];
        let picked = pick_release(&releases, 485, None).unwrap();
        assert_eq!(picked.status.as_deref(), Some("Official"));
    }

    #[test]
    fn duration_match_breaks_tie() {
        let close = release(r#"{
            "title": "Long Name Album Here", "date": "2012", "status": "Official",
            "release-group": {"primary-type": "Album"},
            "media": [{"tracks": [{"length": 245000}]}]
        }"#);
        let far = release(r#"{
            "title": "Short", "date": "2012", "status": "Official",
            "release-group": {"primary-type": "Album"},
            "media": [{"tracks": [{"length": 999000}]}]
        }"#);
        let releases = [far, close];
        let picked = pick_release(&releases, 245, None).unwrap();
        assert_eq!(picked.title.as_deref(), Some("Long Name Album Here"));
    }

    #[test]
    fn compilation_penalized_unless_various() {
        let comp = release(r#"{
            "title": "Best of", "date": "2000", "status": "Official",
            "release-group": {"primary-type": "Compilation"},
            "media": []
        }"#);
        // No primary type: score is Official + date only (4).
        let plain = release(r#"{
            "title": "Ambient Works Vol 1", "date": "2000", "status": "Official",
            "media": []
        }"#);
        // Not Various Artists: the -2 penalty puts the compilation behind.
        let releases = [comp.clone(), plain.clone()];
        let picked = pick_release(&releases, 200, Some("Somebody")).unwrap();
        assert_eq!(picked.title.as_deref(), Some("Ambient Works Vol 1"));
        // Various Artists: no penalty → 4:4 tie, same date → shorter title.
        let releases = [comp.clone(), plain];
        let picked = pick_release(&releases, 200, Some("Various Artists")).unwrap();
        assert_eq!(picked.title.as_deref(), Some("Best of"));
        // A real Album still outranks any compilation (type score +2).
        let album = release(r#"{
            "title": "Studio", "date": "2001", "status": "Official",
            "release-group": {"primary-type": "Album"},
            "media": []
        }"#);
        let releases = [comp, album];
        let picked = pick_release(&releases, 200, Some("Various Artists")).unwrap();
        assert_eq!(picked.title.as_deref(), Some("Studio"));
    }

    #[test]
    fn year_from_date_variants() {
        assert_eq!(year_from_date("2012"), Some(2012));
        assert_eq!(year_from_date("2012-05-06"), Some(2012));
        assert_eq!(year_from_date("99"), None);
        assert_eq!(year_from_date(""), None);
    }
}
