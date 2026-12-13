use std::path::{Path, PathBuf};

/// Characters that are illegal or pathological in file names on at least one of the
/// platforms the app ships to (Windows, FAT, macOS bundles).
const ILLEGAL: &[char] = &['<', '>', ':', '"', '/', '\\', '|', '?', '*'];

/// Turns a tag value (artist/album/title) into a single safe path component.
///
/// The result is never empty and never longer than `max_len` chars; anything that
/// sanitizes away to nothing falls back to `fallback`.
pub fn sanitize_component(input: &str, fallback: &str, max_len: usize) -> String {
    let mut out = String::with_capacity(input.len().min(max_len));

    for ch in input.chars() {
        if ILLEGAL.contains(&ch) || ch.is_control() {
            out.push('_');
        } else {
            out.push(ch);
        }
    }

    // Windows also rejects trailing dots/spaces on a component.
    let trimmed = out.trim_matches(|c: char| c == '.' || c == ' ');

    let mut cleaned = String::new();
    let mut prev_space = false;
    for ch in trimmed.chars() {
        if ch == ' ' {
            if prev_space {
                continue;
            }
            prev_space = true;
        } else {
            prev_space = false;
        }
        cleaned.push(ch);
    }

    let cleaned: String = cleaned.chars().take(max_len.max(1)).collect();
    let cleaned = cleaned.trim().to_string();

    if cleaned.is_empty() { fallback.to_string() } else { cleaned }
}

/// Returns `candidate` if it lives inside `root`, otherwise `None`.
///
/// Both sides are canonicalized, so `..` segments and symlinks cannot escape the root.
/// A missing `candidate` is still checked lexically against its nearest existing
/// ancestor, because the file may not exist yet (the importer creates it).
pub fn is_within(root: &Path, candidate: &Path) -> bool {
    let root = match root.canonicalize() {
        Ok(p) => p,
        Err(_) => return false,
    };

    if let Ok(p) = candidate.canonicalize() {
        return p.starts_with(&root);
    }

    // Walk up to the deepest existing ancestor and canonicalize that; the remaining
    // (non-existing) tail is then checked for `..` components lexically.
    let mut existing = candidate.to_path_buf();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    loop {
        match existing.canonicalize() {
            Ok(p) => {
                let mut full = p;
                for comp in tail.iter().rev() {
                    full.push(comp);
                }
                return full.starts_with(&root);
            }
            Err(_) => match existing.parent() {
                Some(parent) if parent != existing.as_path() => {
                    tail.push(existing.file_name().unwrap_or_default().to_owned());
                    existing = parent.to_path_buf();
                }
                _ => return false,
            },
        }
    }
}

/// `dir/<stem>.<ext>`, or `dir/<stem> (2).<ext>`, ` (3)`, ... when taken.
pub fn unique_path(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let first = dir.join(format!("{stem}.{ext}"));
    if !first.exists() {
        return first;
    }
    let mut n = 2;
    loop {
        let candidate = dir.join(format!("{stem} ({n}).{ext}"));
        if !candidate.exists() {
            return candidate;
        }
        n += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_illegal_chars() {
        assert_eq!(sanitize_component("AC/DC", "x", 100), "AC_DC");
        assert_eq!(sanitize_component("a:b|c?d*e\"f<g>h", "x", 100), "a_b_c_d_e_f_g_h");
    }

    #[test]
    fn falls_back_when_empty() {
        assert_eq!(sanitize_component("...", "Неизвестный артист", 100), "Неизвестный артист");
        assert_eq!(sanitize_component("", "x", 10), "x");
    }

    #[test]
    fn truncates_and_collapses_spaces() {
        assert_eq!(sanitize_component("a   b", "x", 100), "a b");
        assert_eq!(sanitize_component("abcdefgh", "x", 4), "abcd");
    }

    #[test]
    fn control_chars_become_underscore() {
        assert_eq!(sanitize_component("a\u{0}b", "x", 10), "a_b");
    }

    #[test]
    fn within_allows_children() {
        let dir = std::env::temp_dir().join(format!("audify-sanitize-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let file = dir.join("sub").join("f.mp3");
        std::fs::write(&file, b"x").unwrap();

        assert!(is_within(&dir, &file));
        assert!(is_within(&dir, &dir.join("new.mp3")));
        assert!(!is_within(&dir, &dir.join("..").join("etc").join("passwd")));
        assert!(!is_within(&dir, Path::new("/etc/passwd")));

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn unique_path_avoids_collisions() {
        let dir = std::env::temp_dir().join(format!("audify-unique-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("t.mp3"), b"").unwrap();
        std::fs::write(dir.join("t (2).mp3"), b"").unwrap();

        assert_eq!(unique_path(&dir, "t", "mp3"), dir.join("t (3).mp3"));

        std::fs::remove_dir_all(&dir).ok();
    }
}
