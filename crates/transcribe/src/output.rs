use std::path::Path;

use library::{Segment, TRANSCRIPT_JSON, TRANSCRIPT_TXT, write_atomic};

use crate::TranscribeError;

fn marker(ms: i64) -> String {
    let total = ms.max(0) / 1000;
    let (h, m, s) = (total / 3600, total / 60 % 60, total % 60);
    if h > 0 {
        format!("[{h}:{m:02}:{s:02}]")
    } else {
        format!("[{m:02}:{s:02}]")
    }
}

/// Paragraph per minute; the first segment of each new minute gets a time marker.
pub fn to_txt(segments: &[Segment]) -> String {
    let mut out = String::new();
    let mut current_minute: Option<i64> = None;
    for seg in segments {
        let text = seg.text.trim();
        if text.is_empty() {
            continue;
        }
        let minute = seg.start_ms.max(0) / 60_000;
        if current_minute == Some(minute) {
            out.push(' ');
        } else {
            if current_minute.is_some() {
                out.push_str("\n\n");
            }
            out.push_str(&marker(seg.start_ms));
            out.push(' ');
            current_minute = Some(minute);
        }
        out.push_str(text);
    }
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

pub fn write_outputs(dir: &Path, segments: &[Segment]) -> Result<(), TranscribeError> {
    write_atomic(
        &dir.join(TRANSCRIPT_JSON),
        &serde_json::to_vec_pretty(segments)?,
    )?;
    write_atomic(&dir.join(TRANSCRIPT_TXT), to_txt(segments).as_bytes())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(start_s: i64, text: &str) -> Segment {
        Segment {
            start_ms: start_s * 1000,
            end_ms: start_s * 1000 + 2000,
            text: text.into(),
        }
    }

    #[test]
    fn txt_minute_markers() {
        let segs = [seg(0, "a"), seg(30, "b"), seg(61, "c"), seg(3725, "d")];
        let txt = to_txt(&segs);
        assert_eq!(txt, "[00:00] a b\n\n[01:01] c\n\n[1:02:05] d\n");
    }

    #[test]
    fn json_roundtrip() {
        let d = tempfile::tempdir().unwrap();
        let segs = vec![seg(0, "hello"), seg(61, "world")];
        write_outputs(d.path(), &segs).unwrap();
        let back: Vec<Segment> =
            serde_json::from_slice(&std::fs::read(d.path().join(TRANSCRIPT_JSON)).unwrap())
                .unwrap();
        assert_eq!(back, segs);
        assert!(d.path().join(TRANSCRIPT_TXT).exists());
    }
}
