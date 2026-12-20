//! Diversification pass (plan §7.5): reorder the scored list so the same
//! artist/album/sound is not consecutive, and cap tracks per artist.

use std::collections::HashMap;

use super::score::Scored;

/// Reorders `scored` (best first) applying adjacency penalties against the
/// last placed items and dropping tracks beyond the per-artist cap. The cap
/// is best-effort: when every remaining artist is capped out but `max_out`
/// items are not yet placed, the cap is relaxed rather than returning a short
/// list.
///
/// The greedy choice at each step depends only on already placed items, so
/// stopping once `max_out` items are placed yields exactly the same prefix as
/// a full pass followed by `take(max_out)` — the cap semantics are unaffected.
pub fn diversify(scored: Vec<Scored>, max_per_artist: usize, max_out: usize) -> Vec<Scored> {
    let max_per_artist = max_per_artist.max(1);
    let max_out = max_out.max(1);
    let mut out: Vec<Scored> = Vec::with_capacity(scored.len().min(max_out));
    let mut artist_counts: HashMap<i64, usize> = HashMap::new();

    // Each item keeps its base score; the effective score is base minus
    // adjacency penalties computed against the last three placed items.
    let mut pool: Vec<Scored> = scored;

    // Pass 1: greedy choice honoring the per-artist cap.
    // Pass 2 (fallback): if every remaining artist is capped out but the
    // output is still below `max_out`, keep filling from the best remaining
    // tracks ignoring the cap — a small library must not come out short.
    for cap in [Some(max_per_artist), None] {
        while !pool.is_empty() && out.len() < max_out {
            let mut chosen: Option<(usize, f64)> = None;
            for (i, s) in pool.iter().enumerate() {
                if let Some(cap) = cap {
                    let used = artist_counts.get(&s.candidate.artist_id).copied().unwrap_or(0);
                    if used >= cap {
                        continue;
                    }
                }
                let mut adj = s.score;
                for (j, placed) in out.iter().rev().take(3).enumerate() {
                    let distance = f64::from(j as u32 + 1);
                    if placed.candidate.artist_id == s.candidate.artist_id {
                        adj -= 0.15 / distance;
                    }
                    if placed.candidate.album_id.is_some()
                        && placed.candidate.album_id == s.candidate.album_id
                        && placed.candidate.artist_id != s.candidate.artist_id
                    {
                        adj -= 0.08 / distance;
                    }
                    if let (Some(a), Some(b)) = (placed.candidate.energy, s.candidate.energy)
                        && (a - b).abs() < 0.1
                    {
                        adj -= 0.03 / distance;
                    }
                }
                if chosen.is_none_or(|(_, best)| adj > best) {
                    chosen = Some((i, adj));
                }
            }

            let Some((idx, _)) = chosen else {
                break;
            };
            let s = pool.remove(idx);
            *artist_counts.entry(s.candidate.artist_id).or_default() += 1;
            out.push(s);
        }
        if out.len() >= max_out {
            break;
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repo::smart::Candidate;

    fn cand(id: i64, artist_id: i64, score: f64) -> Scored {
        Scored {
            candidate: Candidate {
                id,
                title: format!("t{id}"),
                artist_id,
                artist_name: format!("a{artist_id}"),
                album_id: Some(artist_id * 100),
                album_title: None,
                duration_ms: 180_000,
                track_no: None,
                disc_no: None,
                play_count: 0,
                added_at: "2026-01-01T00:00:00Z".into(),
                bpm: None,
                energy: Some(0.5),
                valence: None,
                danceability: None,
                acousticness: None,
                instrumentalness: None,
                loudness_lufs: None,
                sample_peak_dbfs: None,
                album_loudness_lufs: None,
                integrated_lufs: None,
                true_peak_dbtp: None,
                album_integrated_lufs: None,
                album_true_peak_dbtp: None,
                cover_key: None,
                musical_mode: None,
                genre_family: None,
                mood_tags: "[]".into(),
                total_plays: 0,
                bucket_plays: 0,
                last_played_at: None,
            },
            score,
            reasons: Vec::new(),
        }
    }

    #[test]
    fn early_stop_matches_full_pass_prefix() {
        // Artist 1 dominates the top of the list; the cap must trim it while
        // other artists still have room.
        let mut scored: Vec<Scored> = (0..8).map(|i| cand(i, 1, 1.0 - i as f64 * 0.01)).collect();
        scored.extend((0..4).map(|i| cand(100 + i, 2, 0.5 - i as f64 * 0.01)));

        let limited = diversify(scored.clone(), 2, 4);
        let full = diversify(scored, 2, usize::MAX);

        let ids = |v: &[Scored]| v.iter().map(|s| s.candidate.id).collect::<Vec<_>>();
        assert_eq!(ids(&limited), ids(&full).iter().take(4).copied().collect::<Vec<_>>());
        // Artist 1 appears at most twice even though it had 8 candidates.
        assert_eq!(limited.iter().filter(|s| s.candidate.artist_id == 1).count(), 2);
    }

    #[test]
    fn cap_relaxes_when_everyone_is_capped() {
        // Single-artist library: the cap must not starve the output.
        let scored: Vec<Scored> = (0..10).map(|i| cand(i, 1, 1.0 - i as f64 * 0.01)).collect();
        let out = diversify(scored, 1, 10);
        assert_eq!(out.len(), 10);
    }
}
