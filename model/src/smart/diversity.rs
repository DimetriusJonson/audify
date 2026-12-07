//! Diversification pass (plan §7.5): reorder the scored list so the same
//! artist/album/sound is not consecutive, and cap tracks per artist.

use std::collections::HashMap;

use super::score::Scored;

/// Reorders `scored` (best first) applying adjacency penalties against the
/// last placed items and dropping tracks beyond the per-artist cap.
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

    while !pool.is_empty() && out.len() < max_out {
        let mut chosen: Option<(usize, f64)> = None;
        for (i, s) in pool.iter().enumerate() {
            let used = artist_counts.get(&s.candidate.artist_id).copied().unwrap_or(0);
            if used >= max_per_artist {
                continue;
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

        // Cap can exclude everyone only if every artist already hit the cap.
        let idx = match chosen {
            Some((i, _)) => i,
            None => break,
        };
        let s = pool.remove(idx);
        *artist_counts.entry(s.candidate.artist_id).or_default() += 1;
        out.push(s);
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
        // Artist 1 dominates the top of the list; the cap must trim it.
        let mut scored: Vec<Scored> = (0..8).map(|i| cand(i, 1, 1.0 - i as f64 * 0.01)).collect();
        scored.extend((0..4).map(|i| cand(100 + i, 2, 0.5 - i as f64 * 0.01)));

        let limited = diversify(scored.clone(), 2, 5);
        let full = diversify(scored, 2, usize::MAX);

        let ids = |v: &[Scored]| v.iter().map(|s| s.candidate.id).collect::<Vec<_>>();
        assert_eq!(ids(&limited), ids(&full).iter().take(5).copied().collect::<Vec<_>>());
        // Artist 1 appears at most twice even though it had 8 candidates.
        assert_eq!(limited.iter().filter(|s| s.candidate.artist_id == 1).count(), 2);
        assert_eq!(limited.len(), 4); // 2 + 2: everyone else is capped out.
    }
}
