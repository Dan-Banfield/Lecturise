#![cfg(feature = "integration")]

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use tokio::sync::Mutex;
use transcribe::{TINY, TranscribeError, TranscribeOptions, ensure_model, transcribe};

/// Serialize whisper runs within the test binary: ggml-vulkan is not safe to
/// initialize concurrently from multiple threads (the app serializes via `TRANSCRIBE_LOCK`).
static WHISPER_TEST_LOCK: Mutex<()> = Mutex::const_new(());

#[tokio::test]
async fn tiny_model_transcribes_sample() {
    let _guard = WHISPER_TEST_LOCK.lock().await;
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

#[tokio::test]
async fn cancel_false_does_not_spuriously_abort_under_heap_churn() {
    let _guard = WHISPER_TEST_LOCK.lock().await;
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("models");
    let model = ensure_model(&TINY, &dir, |_| {}).await.unwrap();
    let samples = vec![0.0f32; 16_000 * 3];
    let opts = TranscribeOptions {
        threads: 4,
        ..Default::default()
    };
    // Fill and free 24-byte heap chunks (glibc 32-byte bin) with non-zero bytes;
    // whisper-rs 0.16's `set_abort_callback_safe` has UB that reads past the boxed
    // closure into adjacent heap memory and spuriously aborts with whisper error -6.
    let res = tokio::task::spawn_blocking(move || {
        let poison: Vec<Box<[u8; 24]>> = (0..1024).map(|_| Box::new([0xFF; 24])).collect();
        drop(poison);
        transcribe(&model, &samples, &opts, |_| {}, Arc::new(AtomicBool::new(false)))
    })
    .await
    .unwrap();
    res.expect("transcription should not fail when cancel is false");
}

#[tokio::test]
async fn cancel_true_aborts_with_cancelled() {
    let _guard = WHISPER_TEST_LOCK.lock().await;
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("models");
    let model = ensure_model(&TINY, &dir, |_| {}).await.unwrap();
    let samples = vec![0.0f32; 16_000 * 3];
    let opts = TranscribeOptions {
        threads: 4,
        ..Default::default()
    };
    let res = tokio::task::spawn_blocking(move || {
        transcribe(&model, &samples, &opts, |_| {}, Arc::new(AtomicBool::new(true)))
    })
    .await
    .unwrap();
    assert!(matches!(res, Err(TranscribeError::Cancelled)), "got {res:?}");
}
