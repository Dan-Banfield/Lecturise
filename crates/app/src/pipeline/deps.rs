//! The heavy operations of a job, behind a trait so tests can substitute fakes.

use std::fmt::Display;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use library::{Meta, Segment};
use panopto::{Client, PanoptoError, Session, parse_lecture_url};
use summarise::{AgyRunner, CliRunner, GeminiRunner, GenContext, GenEvent, GenStore, SummariseError};
use tokio_util::sync::CancellationToken;
use transcribe::{
    LARGE_V3_TURBO_Q5, ModelSpec, SMALL_EN_Q5_1, TINY, TranscribeError, TranscribeOptions,
    ensure_model, load_wav_16k_mono,
};

use crate::settings::{LlmProvider, MODEL_TINY, MODEL_TURBO, Settings};

/// Why a step stopped early.
#[derive(Debug, Clone, PartialEq)]
pub enum StepError {
    Cancelled,
    /// The Recap session is missing or rejected.
    NotAuthorized,
    Failed(String),
}

impl StepError {
    pub fn failed(e: impl Display) -> Self {
        Self::Failed(e.to_string())
    }
}

impl From<PanoptoError> for StepError {
    fn from(e: PanoptoError) -> Self {
        match e {
            PanoptoError::Cancelled => Self::Cancelled,
            PanoptoError::NotAuthorized => Self::NotAuthorized,
            other => Self::failed(other),
        }
    }
}

impl From<TranscribeError> for StepError {
    fn from(e: TranscribeError) -> Self {
        match e {
            TranscribeError::Cancelled => Self::Cancelled,
            other => Self::failed(other),
        }
    }
}

impl From<SummariseError> for StepError {
    fn from(e: SummariseError) -> Self {
        match e {
            SummariseError::Cancelled => Self::Cancelled,
            other => Self::failed(other),
        }
    }
}

/// Progress of the transcribe step, which first may have to download the speech model.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TranscribeProgress {
    ModelDownload(f32),
    /// The model is on disk and is being loaded into memory (or onto the GPU).
    Loading,
    Transcribing(f32),
    /// Another job is transcribing; this one queues behind it.
    Waiting,
}

/// One transcription at a time: jobs would share the model's `.part` file and thrash the cores.
static TRANSCRIBE_LOCK: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

pub struct Transcript {
    pub segments: Vec<Segment>,
    pub language: String,
    pub model: String,
}

/// The three heavy operations of a job.
pub trait Deps {
    /// Fetch fresh delivery info for `meta` and download its audio to `out`.
    async fn download(
        &self,
        meta: &Meta,
        session: &Session,
        out: &Path,
        on_progress: &(dyn Fn(f32) + Send + Sync),
        cancel: &CancellationToken,
    ) -> Result<(), StepError>;

    /// Ensure the speech model, then transcribe `audio`.
    async fn transcribe(
        &self,
        audio: &Path,
        settings: &Settings,
        meta: &Meta,
        on_progress: Arc<dyn Fn(TranscribeProgress) + Send + Sync>,
        cancel: &CancellationToken,
    ) -> Result<Transcript, StepError>;

    /// Produce the full lecture markdown, reporting progress through `on_event`.
    async fn generate(
        &self,
        ctx: &GenContext,
        dir: &Path,
        settings: &Settings,
        on_event: &(dyn Fn(GenEvent) + Send + Sync),
        cancel: &CancellationToken,
    ) -> Result<String, StepError>;
}

pub struct RealDeps;

fn models_dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_default()
        .join("lecturise")
        .join("models")
}

/// Unknown names fall back to the default, small.en.
pub fn model_spec(name: &str) -> &'static ModelSpec {
    match name {
        MODEL_TINY => &TINY,
        MODEL_TURBO => &LARGE_V3_TURBO_Q5,
        _ => &SMALL_EN_Q5_1,
    }
}

fn thread_count() -> i32 {
    let n = std::thread::available_parallelism().map_or(8, std::num::NonZero::get);
    threads_for(n)
}

/// Physical cores are about half the logical ones; whisper gains nothing from hyper-threads.
fn threads_for(logical: usize) -> i32 {
    i32::try_from((logical / 2).clamp(1, 8)).unwrap_or(4)
}

impl Deps for RealDeps {
    async fn download(
        &self,
        meta: &Meta,
        session: &Session,
        out: &Path,
        on_progress: &(dyn Fn(f32) + Send + Sync),
        cancel: &CancellationToken,
    ) -> Result<(), StepError> {
        let result = async {
            let lecture = parse_lecture_url(&meta.source_url)?;
            let info = Client::new(session.clone()).delivery_info(&lecture).await?;
            panopto::download_audio(
                &info.audio_url,
                session,
                out,
                info.duration_secs,
                on_progress,
                cancel.clone(),
            )
            .await
        }
        .await;
        Ok(result?)
    }

    async fn transcribe(
        &self,
        audio: &Path,
        settings: &Settings,
        meta: &Meta,
        on_progress: Arc<dyn Fn(TranscribeProgress) + Send + Sync>,
        cancel: &CancellationToken,
    ) -> Result<Transcript, StepError> {
        let _permit = match TRANSCRIBE_LOCK.try_acquire() {
            Ok(p) => p,
            Err(_) => {
                on_progress(TranscribeProgress::Waiting);
                let p = tokio::select! {
                    p = TRANSCRIBE_LOCK.acquire() => p.map_err(StepError::failed)?,
                    () = cancel.cancelled() => return Err(StepError::Cancelled),
                };
                on_progress(TranscribeProgress::Transcribing(0.0));
                p
            }
        };
        let spec = model_spec(&settings.whisper_model);
        let sink = Arc::clone(&on_progress);
        let models = models_dir();
        let model = tokio::select! {
            r = ensure_model(spec, &models, move |f| sink(TranscribeProgress::ModelDownload(f))) => r?,
            () = cancel.cancelled() => return Err(StepError::Cancelled),
        };

        on_progress(TranscribeProgress::Loading);
        let wav = audio.to_owned();
        let samples = tokio::task::spawn_blocking(move || load_wav_16k_mono(&wav))
            .await
            .map_err(StepError::failed)??;

        let opts = TranscribeOptions {
            threads: thread_count(),
            gpu: true,
            english_only: spec.english_only(),
            language: settings.language.clone(),
            initial_prompt: format!("{} — {}", meta.title, meta.course),
        };
        let abort = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&abort);
        let token = cancel.clone();
        let watcher = tokio::spawn(async move {
            token.cancelled().await;
            flag.store(true, Ordering::Relaxed);
        });
        let sink = Arc::clone(&on_progress);
        let run = tokio::task::spawn_blocking(move || {
            transcribe::transcribe(
                &model,
                &samples,
                &opts,
                move |f| sink(TranscribeProgress::Transcribing(f)),
                abort,
            )
        })
        .await;
        watcher.abort();
        let (segments, language) = run.map_err(StepError::failed)??;
        Ok(Transcript {
            segments,
            language,
            model: spec.name.to_string(),
        })
    }

    async fn generate(
        &self,
        ctx: &GenContext,
        dir: &Path,
        settings: &Settings,
        on_event: &(dyn Fn(GenEvent) + Send + Sync),
        cancel: &CancellationToken,
    ) -> Result<String, StepError> {
        let store = GenStore::new(dir);
        let doc = match settings.llm_provider {
            LlmProvider::Claude => {
                let runner = CliRunner::new(&settings.claude_bin, settings.claude_model.clone());
                summarise::generate(&runner, ctx, &store, on_event, cancel.clone()).await?
            }
            LlmProvider::Gemini => {
                let runner = GeminiRunner::new(&settings.gemini_bin, settings.gemini_model.clone());
                summarise::generate(&runner, ctx, &store, on_event, cancel.clone()).await?
            }
            LlmProvider::Antigravity => {
                let runner = AgyRunner::new(&settings.agy_bin, settings.agy_model.clone());
                summarise::generate(&runner, ctx, &store, on_event, cancel.clone()).await?
            }
        };
        Ok(doc)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn model_names_map_to_specs_and_unknown_falls_back_to_small_en() {
        assert_eq!(model_spec("tiny").name, "tiny");
        assert_eq!(
            model_spec("large-v3-turbo-q5_0").name,
            "large-v3-turbo-q5_0"
        );
        assert_eq!(model_spec("small.en-q5_1").name, "small.en-q5_1");
        assert_eq!(model_spec("whatever").name, "small.en-q5_1");
    }

    #[test]
    fn thread_count_is_half_the_logical_cores_within_bounds() {
        assert_eq!(threads_for(1), 1);
        assert_eq!(threads_for(8), 4);
        assert_eq!(threads_for(64), 8);
    }

    #[tokio::test]
    async fn second_transcription_waits_and_can_be_cancelled() {
        let _held = TRANSCRIBE_LOCK.acquire().await.unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&seen);
        let cancel = CancellationToken::new();
        let c2 = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            c2.cancel();
        });
        let meta = Meta {
            id: "i".into(),
            source_url: String::new(),
            host: String::new(),
            title: "T".into(),
            course: "C".into(),
            date: chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
            duration_secs: 1.0,
            language: None,
            whisper_model: None,
            steps: Default::default(),
            created_at: chrono::DateTime::from_timestamp(0, 0).unwrap(),
        };
        let r = RealDeps
            .transcribe(
                Path::new("/nonexistent.wav"),
                &Settings::default(),
                &meta,
                Arc::new(move |p| log.lock().unwrap().push(p)),
                &cancel,
            )
            .await;
        assert!(matches!(r, Err(StepError::Cancelled)));
        assert_eq!(*seen.lock().unwrap(), vec![TranscribeProgress::Waiting]);
    }
}
