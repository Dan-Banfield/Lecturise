//! Lecture library: folder layout, metadata and listing.

pub mod atomic;
pub mod meta;
pub mod paths;
pub mod transcript;

pub use atomic::write_atomic;
pub use meta::{
    AUDIO, GEN_DIR, HTML, LMD, LectureEntry, LectureStatus, LibraryError, META, Meta, PROGRESS,
    Step, StepState, TRANSCRIPT_JSON, TRANSCRIPT_TXT, list, sort_entries,
};
pub use paths::{lecture_dir, sanitize_component};
pub use transcript::Segment;
