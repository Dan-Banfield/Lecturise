use chrono::NaiveDate;
use std::path::{Path, PathBuf};

const MAX_LEN: usize = 80;
/// Byte cap, well under Linux's 255-byte NAME_MAX even with wide characters and a " (n)" suffix.
const MAX_BYTES: usize = 200;

/// Make `s` safe to use as a single path component.
pub fn sanitize_component(s: &str) -> String {
    let replaced: String = s
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() {
                '-'
            } else {
                c
            }
        })
        .collect();
    let collapsed = replaced.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut truncated = String::new();
    for c in collapsed.chars().take(MAX_LEN) {
        if truncated.len() + c.len_utf8() > MAX_BYTES {
            break;
        }
        truncated.push(c);
    }
    let trimmed = truncated.trim_matches(|c| c == '.' || c == ' ');
    if trimmed.is_empty() {
        "Untitled".to_string()
    } else {
        trimmed.to_string()
    }
}

/// `<root>/<Course>/<YYYY-MM-DD> <Title>`, always exactly two levels below `root`.
pub fn lecture_dir(root: &Path, course: &str, date: NaiveDate, title: &str) -> PathBuf {
    root.join(sanitize_component(course))
        .join(sanitize_component(&format!("{date} {title}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_strips_separators() {
        assert_eq!(
            sanitize_component("CSC2021: Algorithms / Week 3?"),
            "CSC2021- Algorithms - Week 3-"
        );
    }

    #[test]
    fn sanitize_truncates_on_char_boundary() {
        let out = sanitize_component(&"é".repeat(200));
        assert_eq!(out.chars().count(), 80);
        let wide = sanitize_component(&"𝔸".repeat(100));
        assert!(wide.len() <= MAX_BYTES && wide.chars().all(|c| c == '𝔸'), "{}", wide.len());
    }

    #[test]
    fn sanitize_empty_is_untitled() {
        assert_eq!(sanitize_component("  ..  "), "Untitled");
    }

    #[test]
    fn lecture_dir_shape() {
        let d = NaiveDate::from_ymd_opt(2026, 11, 3).unwrap();
        assert_eq!(
            lecture_dir(Path::new("/r"), "CSC2021", d, "Graphs"),
            PathBuf::from("/r/CSC2021/2026-11-03 Graphs")
        );
    }

    #[test]
    fn lecture_dir_never_escapes_root() {
        let d = NaiveDate::from_ymd_opt(2026, 11, 3).unwrap();
        let root = Path::new("/r");
        let p = lecture_dir(root, "..", d, "../../etc");
        let rel = p.strip_prefix(root).unwrap();
        assert_eq!(rel.components().count(), 2);
        assert!(
            rel.components()
                .all(|c| matches!(c, std::path::Component::Normal(_)))
        );
    }
}
