//! Per-lecture widget progress, saved next to the document as `progress.json`.

use std::io;
use std::path::Path;
use std::sync::Mutex;

use serde_json::{Map, Value};

/// Serialises read-modify-write cycles so concurrent saves cannot lose each other's widgets.
static WRITE_LOCK: Mutex<()> = Mutex::new(());

/// Saved widget states by widget id; empty when nothing is saved or the file is unreadable.
pub fn load_progress(dir: &Path) -> Map<String, Value> {
    std::fs::read(dir.join(library::PROGRESS))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Records `state` for `widget`, keeping every other widget's saved state.
pub fn merge_progress(dir: &Path, widget: &str, state: Value) -> io::Result<()> {
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut all = load_progress(dir);
    all.insert(widget.to_string(), state);
    let bytes = serde_json::to_vec_pretty(&all).map_err(io::Error::other)?;
    library::write_atomic(&dir.join(library::PROGRESS), &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn merge_progress_creates_and_updates() {
        let dir = tempfile::tempdir().unwrap();
        assert!(load_progress(dir.path()).is_empty());
        merge_progress(dir.path(), "q1", json!({"answer": 2})).unwrap();
        merge_progress(dir.path(), "q2", json!({"answer": "x"})).unwrap();
        merge_progress(dir.path(), "q1", json!({"answer": 3})).unwrap();
        let saved = load_progress(dir.path());
        assert_eq!(saved.len(), 2);
        assert_eq!(saved["q1"], json!({"answer": 3}));
        assert_eq!(saved["q2"], json!({"answer": "x"}));
    }

    #[test]
    fn corrupt_progress_file_is_replaced_not_fatal() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(library::PROGRESS), "{nope").unwrap();
        assert!(load_progress(dir.path()).is_empty());
        merge_progress(dir.path(), "q1", json!(1)).unwrap();
        assert_eq!(load_progress(dir.path())["q1"], json!(1));
    }
}
