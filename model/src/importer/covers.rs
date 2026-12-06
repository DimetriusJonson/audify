//! Album covers stored next to the audio files ("sidecar" images).
//!
//! When the name of a folder holding tracks is relevant to the album title from the
//! tracks' tags, the image files inside that folder are the album's artwork: the best
//! one of them becomes the album cover.

use std::path::{Path, PathBuf};

/// Is the name of the folder that holds the tracks relevant to the album title from
/// the tags?
///
/// The comparison is deliberately tolerant: case, whitespace and punctuation may
/// differ ("AC_DC" ~ "AC/DC"), decorative brackets may be present ("Album (1999)" ~
/// "Album"), and "Artist - Album" folder naming is understood.
pub fn folder_matches_album(folder: &str, album: &str) -> bool {
    let album = album.trim();
    if album.is_empty() {
        return false;
    }

    let folder = folder.trim();
    loose_eq(folder, album)
        || loose_eq(&strip_brackets(folder), album)
        || loose_eq(folder, &strip_brackets(album))
        || SEPARATORS.iter().any(|sep| {
            // "Artist - Album": the album is the tail after the last separator.
            folder.rsplit_once(*sep).is_some_and(|(_, tail)| loose_eq(tail, album))
        })
}

const SEPARATORS: [&str; 3] = [" - ", " – ", " — "];

/// Case/punctuation-insensitive equality: only letters and digits take part.
fn loose_eq(a: &str, b: &str) -> bool {
    let squeeze = |s: &str| -> String {
        s.chars().filter(|c| c.is_alphanumeric()).flat_map(|c| c.to_lowercase()).collect()
    };
    let (a, b) = (squeeze(a), squeeze(b));
    !a.is_empty() && a == b
}

/// Drops bracketed groups: "(1999)", "[Deluxe]", "{bonus}".
fn strip_brackets(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut depth = 0u32;
    for ch in s.chars() {
        match ch {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(ch),
            _ => {}
        }
    }
    out
}

/// Picks the main cover out of the image files found inside one folder.
///
/// Priority:
/// 1. `front.*` (any case, any image extension);
/// 2. the first image whose dimensions look square;
/// 3. the first image in order (the scan sorts each folder by file name).
pub fn pick_cover(images: &[PathBuf]) -> Option<PathBuf> {
    if let Some(front) = images.iter().find(|p| is_front(p)) {
        return Some(front.clone());
    }
    if let Some(square) = images.iter().find(|p| is_square(p)) {
        return Some(square.clone());
    }
    images.first().cloned()
}

/// `front` stem, any extension, case-insensitive: `front.jpg`, `FRONT.PNG`, ...
fn is_front(path: &Path) -> bool {
    path.file_stem().and_then(|s| s.to_str()).is_some_and(|stem| stem.eq_ignore_ascii_case("front"))
}

/// Header probe only — the pixels are never decoded. Square means the sides differ
/// by at most 5%.
fn is_square(path: &Path) -> bool {
    let Ok(size) = imagesize::size(path) else {
        return false;
    };
    let (w, h) = (size.width.max(1) as u64, size.height.max(1) as u64);
    let max = w.max(h);
    (max - w) * 20 <= max && (max - h) * 20 <= max
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Minimal PNG: signature + IHDR with the given dimensions. Enough for the
    /// header-only probe in `is_square` (offsets 0x10/0x14 of the file).
    fn write_png(path: &Path, width: u32, height: u32) {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        bytes.extend_from_slice(&13u32.to_be_bytes());
        bytes.extend_from_slice(b"IHDR");
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&height.to_be_bytes());
        std::fs::write(path, bytes).unwrap();
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("audify-covers-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn matches_folder_names() {
        assert!(folder_matches_album("The Album", "The Album"));
        assert!(folder_matches_album("the album", "The Album"));
        assert!(folder_matches_album("The Album ", " The Album"));
        assert!(folder_matches_album("AC_DC", "AC/DC"));
        assert!(folder_matches_album("Back in Black!", "back in black"));
        assert!(folder_matches_album("Album (1999)", "Album"));
        assert!(folder_matches_album("Album [Deluxe Edition]", "Album"));
        assert!(folder_matches_album("Artist - Album", "Album"));
        assert!(folder_matches_album("Artist – Album", "Album"));
        assert!(folder_matches_album("Artist — Album", "Album"));
        assert!(folder_matches_album("1999 - Artist - Album", "Album"));
    }

    #[test]
    fn rejects_unrelated_names() {
        assert!(!folder_matches_album("Some Other Folder", "Album"));
        assert!(!folder_matches_album("Album Two", "Album"));
        assert!(!folder_matches_album("", "Album"));
        assert!(!folder_matches_album("Album", "   "));
        assert!(!folder_matches_album("Album", ""));
    }

    #[test]
    fn picks_front_first() {
        let dir = temp_dir("front");
        let wide = dir.join("a_wide.png");
        write_png(&wide, 800, 400);
        let square = dir.join("z_square.png");
        write_png(&square, 500, 500);
        // Not square and sorts after both, but `front` still wins.
        let front = dir.join("fRONT.png");
        write_png(&front, 900, 300);

        let picked = pick_cover(&[wide, square, front.clone()]).unwrap();
        assert_eq!(picked, front);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn picks_square_when_no_front() {
        let dir = temp_dir("square");
        let wide_first = dir.join("a_wide.png");
        write_png(&wide_first, 800, 400);
        let square_last = dir.join("z_square.png");
        write_png(&square_last, 500, 500);

        // The square one wins even though a non-square file comes first in order.
        let picked = pick_cover(&[wide_first, square_last.clone()]).unwrap();
        assert_eq!(picked, square_last);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn picks_first_in_order_as_fallback() {
        let dir = temp_dir("order");
        let first = dir.join("a.png");
        write_png(&first, 800, 400);
        let second = dir.join("b.png");
        write_png(&second, 640, 480);

        let picked = pick_cover(&[first.clone(), second]).unwrap();
        assert_eq!(picked, first);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn no_images_no_cover() {
        assert_eq!(pick_cover(&[]), None);
    }
}
