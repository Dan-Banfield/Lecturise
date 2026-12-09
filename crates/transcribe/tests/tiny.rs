#![cfg(feature = "integration")]

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use transcribe::{TINY, TranscribeOptions, ensure_model, transcribe};

#[tokio::test]
async fn tiny_model_transcribes_sample() {
    // Cached under target/ so repeat runs skip the ~75 MB download.
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("models");
    let model = ensure_model(&TINY, &dir, |_| {}).await.unwrap();
    let samples = vec![0.0f32; 16_000 * 3];
    let opts = TranscribeOptions {
        threads: 4,
        ..Default::default()
    };
    let res = tokio::task::spawn_blocking(move || {
        transcribe(&model, &samples, &opts, |_| {}, Arc::new(AtomicBool::new(false)))
    })
    .await
    .unwrap();
    let (_segments, lang) = res.unwrap();
    assert!(!lang.is_empty());
}
