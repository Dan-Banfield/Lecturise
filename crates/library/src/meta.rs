use crate::atomic::write_atomic;
use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const META: &str = "meta.json";
pub const AUDIO: &str = "audio.wav";
pub const TRANSCRIPT_JSON: &str = "transcript.json";
pub const TRANSCRIPT_TXT: &str = "transcript.txt";
pub const LMD: &str = "lecture.lmd";
pub const HTML: &str = "lecture.html";
pub const PROGRESS: &str = "progress.json";
pub const GEN_DIR: &str = "gen";

#[derive(Debug, thiserror::Error)]
pub enum LibraryError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Step {
    Download,
    Transcribe,
    Outline,
    Sections,
    Coverage,
    Render,
}

impl Step {
    pub const ALL: [Step; 6] = [
        Step::Download,
        Step::Transcribe,
        Step::Outline,
        Step::Sections,
        Step::Coverage,
        Step::Render,
    ];
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Eq, Debug)]
#[serde(tag = "state")]
pub enum StepState {
    Pending,
    Running,
    Done,
    Failed { message: String },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LectureStatus {
    Ready,
    InProgress(Step),
    Failed(Step),
    Interrupted(Step),
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Meta {
    /// Panopto delivery id.
    pub id: String,
    pub source_url: String,
    pub host: String,
    pub title: String,
    pub course: String,
    pub date: NaiveDate,
    pub duration_secs: f64,
    pub language: Option<String>,
    pub whisper_model: Option<String>,
    pub steps: BTreeMap<Step, StepState>,
    pub created_at: DateTime<Utc>,
}

impl Meta {
    pub fn load(dir: &Path) -> Result<Meta, LibraryError> {
        let bytes = std::fs::read(dir.join(META))?;
        Ok(serde_json::from_slice(&bytes)?)
    }

    pub fn save(&self, dir: &Path) -> Result<(), LibraryError> {
        let bytes = serde_json::to_vec_pretty(self)?;
        write_atomic(&dir.join(META), &bytes)?;
        Ok(())
    }

    fn state(&self, step: Step) -> &StepState {
        self.steps.get(&step).unwrap_or(&StepState::Pending)
    }

    /// First step that is not `Done`.
    pub fn next_step(&self) -> Option<Step> {
        Step::ALL
            .into_iter()
            .find(|s| !matches!(self.state(*s), StepState::Done))
    }

    /// `Running` on a loaded meta means no live job owns it: interrupted.
    pub fn status(&self) -> LectureStatus {
        for s in Step::ALL {
            match self.state(s) {
                StepState::Failed { .. } => return LectureStatus::Failed(s),
                StepState::Running => return LectureStatus::Interrupted(s),
                _ => {}
            }
        }
        match self.next_step() {
            Some(s) => LectureStatus::InProgress(s),
            None => LectureStatus::Ready,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct LectureEntry {
    pub dir: PathBuf,
    pub meta: Meta,
}

/// Scan `<root>/<course>/<lecture>/meta.json`, skipping unreadable entries; newest first (date, then creation time).
pub fn list(root: &Path) -> Vec<LectureEntry> {
    let mut out = Vec::new();
    let Ok(courses) = std::fs::read_dir(root) else {
        return out;
    };
    for course in courses.flatten().filter(|e| e.path().is_dir()) {
        let Ok(lectures) = std::fs::read_dir(course.path()) else {
            continue;
        };
        for lecture in lectures.flatten() {
            let dir = lecture.path();
            if let Ok(meta) = Meta::load(&dir) {
                out.push(LectureEntry { dir, meta });
            }
        }
    }
    sort_entries(&mut out);
    out
}

/// Newest first: by date, then by creation time for lectures on the same day.
pub fn sort_entries(entries: &mut [LectureEntry]) {
    entries.sort_by_key(|e| std::cmp::Reverse((e.meta.date, e.meta.created_at)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn sample(date: (i32, u32, u32)) -> Meta {
        Meta {
            id: "abc".into(),
            source_url: "https://x/y".into(),
            host: "https://x".into(),
            title: "T".into(),
            course: "C".into(),
            date: NaiveDate::from_ymd_opt(date.0, date.1, date.2).unwrap(),
            duration_secs: 60.0,
            language: None,
            whisper_model: None,
            steps: BTreeMap::new(),
            created_at: DateTime::from_timestamp(0, 0).unwrap(),
        }
    }

    #[test]
    fn meta_roundtrip() {
        let d = tempfile::tempdir().unwrap();
        let mut m = sample((2026, 11, 3));
        m.steps.insert(Step::Download, StepState::Done);
        m.steps.insert(
            Step::Transcribe,
            StepState::Failed {
                message: "x".into(),
            },
        );
        m.save(d.path()).unwrap();
        assert_eq!(Meta::load(d.path()).unwrap(), m);
    }

    #[test]
    fn next_step_skips_done() {
        let mut m = sample((2026, 11, 3));
        m.steps.insert(Step::Download, StepState::Done);
        m.steps.insert(Step::Transcribe, StepState::Done);
        assert_eq!(m.next_step(), Some(Step::Outline));
    }

    #[test]
    fn running_on_load_is_interrupted() {
        let d = tempfile::tempdir().unwrap();
        let mut m = sample((2026, 11, 3));
        m.steps.insert(Step::Download, StepState::Done);
        m.steps.insert(Step::Transcribe, StepState::Running);
        m.save(d.path()).unwrap();
        let loaded = Meta::load(d.path()).unwrap();
        assert_eq!(
            loaded.status(),
            LectureStatus::Interrupted(Step::Transcribe)
        );
    }

    #[test]
    fn status_ready_and_failed() {
        let mut m = sample((2026, 11, 3));
        for s in Step::ALL {
            m.steps.insert(s, StepState::Done);
        }
        assert_eq!(m.status(), LectureStatus::Ready);
        m.steps.insert(
            Step::Sections,
            StepState::Failed {
                message: "e".into(),
            },
        );
        assert_eq!(m.status(), LectureStatus::Failed(Step::Sections));
    }

    #[test]
    fn list_skips_garbage_meta_and_sorts_desc() {
        let root = tempfile::tempdir().unwrap();
        let good = root.path().join("C/a");
        let newer = root.path().join("C/b");
        let bad = root.path().join("C/c");
        for p in [&good, &newer, &bad] {
            fs::create_dir_all(p).unwrap();
        }
        sample((2026, 1, 1)).save(&good).unwrap();
        sample((2026, 2, 1)).save(&newer).unwrap();
        fs::write(bad.join(META), "not json").unwrap();
        let l = list(root.path());
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].dir, newer);
    }

    #[test]
    fn same_date_ties_break_on_created_at_desc() {
        let entry = |name: &str, secs: i64| {
            let mut meta = sample((2026, 1, 1));
            meta.created_at = DateTime::from_timestamp(secs, 0).unwrap();
            LectureEntry {
                dir: name.into(),
                meta,
            }
        };
        let names = |v: &[LectureEntry]| {
            v.iter()
                .map(|e| e.dir.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        // Given in both orders, so a missing tiebreak cannot pass by input order.
        let mut older_first = vec![entry("old", 100), entry("new", 200)];
        sort_entries(&mut older_first);
        assert_eq!(names(&older_first), ["new", "old"]);
        let mut newer_first = vec![entry("new", 200), entry("old", 100)];
        sort_entries(&mut newer_first);
        assert_eq!(names(&newer_first), ["new", "old"]);
    }
}
