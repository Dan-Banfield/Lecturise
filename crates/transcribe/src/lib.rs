//! On-device transcription: Whisper model management, WAV loading, output files.

pub mod audio;
pub mod model;
pub mod output;
pub mod whisper;

pub use audio::load_wav_16k_mono;
pub use library::Segment;
pub use model::{LARGE_V3_TURBO_Q5, ModelSpec, SMALL_EN_Q5_1, TINY, ensure_model};
pub use output::{to_txt, write_outputs};
pub use whisper::{TranscribeOptions, transcribe};

#[derive(Debug, thiserror::Error)]
pub enum TranscribeError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("download failed: {0}")]
    Http(#[from] reqwest::Error),
    #[error("model download stalled (no data received) — check your connection and try again")]
    DownloadTimeout,
    #[error("model hash mismatch: expected {expected}, got {actual}")]
    HashMismatch { expected: String, actual: String },
    #[error("unsupported audio: {0}")]
    BadAudio(String),
    #[error("wav error: {0}")]
    Wav(#[from] hound::Error),
    #[error("whisper error: {0}")]
    Whisper(#[from] whisper_rs::WhisperError),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("transcription cancelled")]
    Cancelled,
    #[error("background task failed: {0}")]
    Task(String),
}
