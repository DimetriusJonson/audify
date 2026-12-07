//! Diversification pass (plan §7.5): reorder the scored list so the same
//! artist/album/sound is not consecutive, and cap tracks per artist.

use std::collections::HashMap;

use super::score::Scored;

/// Reorders `scored` (best first) applying adjacency penalties against the
/// last placed items and dropping tracks beyond the per-artist cap.
pub fn diversify(scored: Vec<Scored>, max_per_artist: usize) -> Vec<Scored> {
    let max_per_artist = max_per_artist.max(1);
    let mut out: Vec<Scored> = Vec::with_capacity(scored.len());
    let mut artist_counts: HashMap<i64, usize> = HashMap::new();

    // Each item keeps its base score; the effective score is base minus
    // adjacency penalties computed against the last three placed items.
    let mut pool: Vec<Scored> = scored;

    while !pool.is_empty() {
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
