//! Lecture processing: resumable jobs wiring download, transcription, generation and rendering.
//!
//! `run_job` is generic over [`Deps`] so the step logic is testable without network, models or
//! the `claude` CLI; [`RealDeps`] wires the library crates.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Display;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use dioxus::prelude::*;
use library::{
    AUDIO, GEN_DIR, HTML, LMD, LibraryError, Meta, Segment, Step, StepState, TRANSCRIPT_JSON,
    TRANSCRIPT_TXT, lecture_dir, write_atomic,
};
use panopto::{Client, PanoptoError, Session, parse_lecture_url};
use summarise::{CliRunner, GenContext, GenEvent, GenStore, SummariseError};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio_util::sync::CancellationToken;
use transcribe::{
    LARGE_V3_TURBO_Q5, TINY, TranscribeError, TranscribeOptions, ensure_model, load_wav_16k_mono,
};

use crate::settings::{MODEL_TINY, Settings};
use crate::state::{SESSION, SETTINGS, SETTINGS_ERROR};

pub const MODEL_DOWNLOAD_DETAIL: &str = "Downloading speech model (one-time, 574 MB)";
const SIGN_IN_MESSAGE: &str = "Signed out of Recap — sign in again";

#[derive(Debug, Clone, PartialEq)]
pub enum JobEvent {
    StepStarted(Step),
    Progress(Step, f32),
    Detail(Step, String),
    StepDone(Step),
    Failed(Step, String),
    /// The user cancelled; the running step is back to `Pending`.
    Cancelled,
    Finished,
}

impl JobEvent {
    /// No further events follow from the job that sent this.
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Failed(..) | Self::Cancelled | Self::Finished)
    }
}

/// Appends `event`, replacing a directly preceding `Progress`/`Detail` of the same step so a
/// long download does not grow the list without bound.
fn push_event(events: &mut Vec<JobEvent>, event: JobEvent) {
    let replaces = match (events.last(), &event) {
        (Some(JobEvent::Progress(a, _)), JobEvent::Progress(b, _)) => a == b,
        (Some(JobEvent::Detail(a, _)), JobEvent::Detail(b, _)) => a == b,
        _ => false,
    };
    if replaces {
        events.pop();
    }
    events.push(event);
}

/// Why a step stopped early.
#[derive(Debug, Clone, PartialEq)]
pub enum StepError {
    Cancelled,
    Failed(String),
}

impl StepError {
    fn failed(e: impl Display) -> Self {
        Self::Failed(e.to_string())
    }
}

impl From<PanoptoError> for StepError {
    fn from(e: PanoptoError) -> Self {
        match e {
            PanoptoError::Cancelled => Self::Cancelled,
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
    Transcribing(f32),
}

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

fn thread_count() -> i32 {
    let n = std::thread::available_parallelism().map_or(8, std::num::NonZero::get);
    i32::try_from(n.min(8)).unwrap_or(8)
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
        result.map_err(|e| {
            if matches!(e, PanoptoError::NotAuthorized) {
                // So the UI shows the sign-in button again.
                *SESSION.write() = None;
            }
            e.into()
        })
    }

    async fn transcribe(
        &self,
        audio: &Path,
        settings: &Settings,
        meta: &Meta,
        on_progress: Arc<dyn Fn(TranscribeProgress) + Send + Sync>,
        cancel: &CancellationToken,
    ) -> Result<Transcript, StepError> {
        let spec = if settings.whisper_model == MODEL_TINY {
            &TINY
        } else {
            &LARGE_V3_TURBO_Q5
        };
        let sink = Arc::clone(&on_progress);
        let models = models_dir();
        let model = tokio::select! {
            r = ensure_model(spec, &models, move |f| sink(TranscribeProgress::ModelDownload(f))) => r?,
            () = cancel.cancelled() => return Err(StepError::Cancelled),
        };

        let wav = audio.to_owned();
        let samples = tokio::task::spawn_blocking(move || load_wav_16k_mono(&wav))
            .await
            .map_err(StepError::failed)??;

        let opts = TranscribeOptions {
            threads: thread_count(),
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
                move |pct| sink(TranscribeProgress::Transcribing(pct as f32 / 100.0)),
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
        let runner = CliRunner::new(&settings.claude_bin, settings.claude_model.clone());
        Ok(
            summarise::generate(&runner, ctx, &GenStore::new(dir), on_event, cancel.clone())
                .await?,
        )
    }
}

/// English name for a Whisper language code; unknown codes are returned as they are.
pub fn language_name(code: &str) -> String {
    match code {
        "en" => "English",
        "fr" => "French",
        "de" => "German",
        "es" => "Spanish",
        "it" => "Italian",
        "pt" => "Portuguese",
        "nl" => "Dutch",
        "pl" => "Polish",
        "zh" => "Chinese",
        "ja" => "Japanese",
        "ko" => "Korean",
        "ar" => "Arabic",
        "hi" => "Hindi",
        "ru" => "Russian",
        other => other,
    }
    .to_string()
}

/// `m:ss`, or `h:mm:ss` from one hour up.
pub fn format_duration(secs: f64) -> String {
    let total = secs.max(0.0).round() as u64;
    let (h, m, s) = (total / 3600, total / 60 % 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

fn build_context(dir: &Path, meta: &Meta, settings: &Settings) -> Result<GenContext, String> {
    let transcript_txt = std::fs::read_to_string(dir.join(TRANSCRIPT_TXT))
        .map_err(|e| format!("could not read the transcript: {e}"))?;
    let segments = std::fs::read(dir.join(TRANSCRIPT_JSON))
        .map_err(|e| e.to_string())
        .and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string()))
        .map_err(|e| format!("could not read the transcript segments: {e}"))?;
    let language = if settings.doc_language_english {
        "English".to_string()
    } else {
        language_name(meta.language.as_deref().unwrap_or("en"))
    };
    Ok(GenContext {
        title: meta.title.clone(),
        course: meta.course.clone(),
        date: meta.date.to_string(),
        source: meta.source_url.clone(),
        duration: format_duration(meta.duration_secs),
        background: settings.background_for(&meta.course).to_string(),
        language,
        transcript_txt,
        segments,
    })
}

/// Why `run_all` stopped.
enum Halt {
    Cancelled,
    Failed(Step, String),
}

fn halt(step: Step, e: StepError) -> Halt {
    match e {
        StepError::Cancelled => Halt::Cancelled,
        StepError::Failed(m) => Halt::Failed(step, m),
    }
}

const GEN_STEPS: [Step; 3] = [Step::Outline, Step::Sections, Step::Coverage];

struct Job<'a> {
    dir: &'a Path,
    meta: Meta,
    tx: &'a UnboundedSender<JobEvent>,
}

impl Job<'_> {
    fn emit(&self, event: JobEvent) {
        // A closed channel only means nobody is watching.
        let _ = self.tx.send(event);
    }

    fn state_is(&self, step: Step, f: impl Fn(&StepState) -> bool) -> bool {
        self.meta.steps.get(&step).is_some_and(f)
    }

    fn set(&mut self, step: Step, state: StepState) -> Result<(), Halt> {
        self.meta.steps.insert(step, state);
        self.meta
            .save(self.dir)
            .map_err(|e| Halt::Failed(step, format!("could not save progress: {e}")))
    }

    fn start(&mut self, step: Step) -> Result<(), Halt> {
        self.set(step, StepState::Running)?;
        self.emit(JobEvent::StepStarted(step));
        Ok(())
    }

    fn finish(&mut self, step: Step) -> Result<(), Halt> {
        self.set(step, StepState::Done)?;
        self.emit(JobEvent::StepDone(step));
        Ok(())
    }

    /// Starts `step` unless it is already running or done. False when it was already done.
    fn begin(&mut self, step: Step) -> Result<bool, Halt> {
        if self.state_is(step, |s| matches!(s, StepState::Done)) {
            return Ok(false);
        }
        if !self.state_is(step, |s| matches!(s, StepState::Running)) {
            self.start(step)?;
        }
        Ok(true)
    }

    fn complete(&mut self, step: Step) -> Result<(), Halt> {
        if self.state_is(step, |s| matches!(s, StepState::Done)) {
            Ok(())
        } else {
            self.finish(step)
        }
    }

    async fn run_all<D: Deps>(
        &mut self,
        deps: &D,
        settings: &Settings,
        session: Option<&Session>,
        cancel: &CancellationToken,
    ) -> Result<(), Halt> {
        while let Some(next) = self.meta.next_step() {
            if cancel.is_cancelled() {
                return Err(Halt::Cancelled);
            }
            match next {
                Step::Download => self.download(deps, session, cancel).await?,
                Step::Transcribe => self.transcribe(deps, settings, cancel).await?,
                Step::Outline | Step::Sections | Step::Coverage => {
                    self.generate(deps, settings, cancel).await?;
                }
                Step::Render => self.render()?,
            }
        }
        Ok(())
    }

    async fn download<D: Deps>(
        &mut self,
        deps: &D,
        session: Option<&Session>,
        cancel: &CancellationToken,
    ) -> Result<(), Halt> {
        let step = Step::Download;
        let Some(session) = session else {
            return Err(Halt::Failed(step, SIGN_IN_MESSAGE.to_string()));
        };
        self.start(step)?;
        let tx = self.tx.clone();
        let sink = move |f: f32| {
            let _ = tx.send(JobEvent::Progress(step, f));
        };
        deps.download(&self.meta, session, &self.dir.join(AUDIO), &sink, cancel)
            .await
            .map_err(|e| halt(step, e))?;
        self.finish(step)
    }

    async fn transcribe<D: Deps>(
        &mut self,
        deps: &D,
        settings: &Settings,
        cancel: &CancellationToken,
    ) -> Result<(), Halt> {
        let step = Step::Transcribe;
        self.start(step)?;
        let tx = self.tx.clone();
        let downloading = AtomicBool::new(false);
        let sink: Arc<dyn Fn(TranscribeProgress) + Send + Sync> = Arc::new(move |p| match p {
            TranscribeProgress::ModelDownload(f) => {
                if !downloading.swap(true, Ordering::Relaxed) {
                    let _ = tx.send(JobEvent::Detail(step, MODEL_DOWNLOAD_DETAIL.to_string()));
                }
                let _ = tx.send(JobEvent::Progress(step, f));
            }
            TranscribeProgress::Transcribing(f) => {
                if downloading.swap(false, Ordering::Relaxed) {
                    let _ = tx.send(JobEvent::Detail(step, "Transcribing".to_string()));
                }
                let _ = tx.send(JobEvent::Progress(step, f));
            }
        });
        let audio = self.dir.join(AUDIO);
        let out = deps
            .transcribe(&audio, settings, &self.meta, sink, cancel)
            .await
            .map_err(|e| halt(step, e))?;
        transcribe::write_outputs(self.dir, &out.segments)
            .map_err(|e| Halt::Failed(step, e.to_string()))?;
        if !settings.keep_audio
            && let Err(e) = std::fs::remove_file(&audio)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            return Err(Halt::Failed(
                step,
                format!("could not delete the audio: {e}"),
            ));
        }
        if !out.language.is_empty() {
            self.meta.language = Some(out.language);
        }
        self.meta.whisper_model = Some(out.model);
        self.finish(step)
    }

    fn on_gen_event(&mut self, event: GenEvent) -> Result<(), Halt> {
        match event {
            GenEvent::Outline => {
                self.begin(Step::Outline)?;
            }
            GenEvent::Section { index, total } => {
                self.complete(Step::Outline)?;
                if self.begin(Step::Sections)? {
                    self.emit(JobEvent::Progress(
                        Step::Sections,
                        index as f32 / total.max(1) as f32,
                    ));
                    self.emit(JobEvent::Detail(
                        Step::Sections,
                        format!("Section {} of {total}", index + 1),
                    ));
                }
            }
            GenEvent::Coverage | GenEvent::Fixing { .. } => {
                self.complete(Step::Outline)?;
                self.complete(Step::Sections)?;
                self.begin(Step::Coverage)?;
                if matches!(event, GenEvent::Fixing { .. }) {
                    self.emit(JobEvent::Detail(
                        Step::Coverage,
                        "Revising flagged sections".to_string(),
                    ));
                }
            }
        }
        Ok(())
    }

    async fn generate<D: Deps>(
        &mut self,
        deps: &D,
        settings: &Settings,
        cancel: &CancellationToken,
    ) -> Result<(), Halt> {
        let dir = self.dir;
        let ctx =
            build_context(dir, &self.meta, settings).map_err(|m| Halt::Failed(Step::Outline, m))?;
        let (gtx, mut grx) = unbounded_channel();
        let sink = move |e: GenEvent| {
            let _ = gtx.send(e);
        };
        let run = deps.generate(&ctx, dir, settings, &sink, cancel);
        tokio::pin!(run);
        let result = loop {
            tokio::select! {
                biased;
                Some(e) = grx.recv() => self.on_gen_event(e)?,
                r = &mut run => break r,
            }
        };
        while let Ok(e) = grx.try_recv() {
            self.on_gen_event(e)?;
        }
        match result {
            Ok(document) => {
                write_atomic(&dir.join(LMD), document.as_bytes()).map_err(|e| {
                    Halt::Failed(Step::Coverage, format!("could not save the document: {e}"))
                })?;
                for step in GEN_STEPS {
                    self.complete(step)?;
                }
                Ok(())
            }
            Err(e) => {
                let step = GEN_STEPS
                    .into_iter()
                    .find(|s| self.state_is(*s, |st| matches!(st, StepState::Running)))
                    .unwrap_or(Step::Outline);
                Err(halt(step, e))
            }
        }
    }

    fn render(&mut self) -> Result<(), Halt> {
        let step = Step::Render;
        self.start(step)?;
        let fail = |m: String| Halt::Failed(step, m);
        let source = std::fs::read_to_string(self.dir.join(LMD))
            .map_err(|e| fail(format!("could not read the document: {e}")))?;
        let doc = lmd::parse(&source).map_err(|e| fail(e.to_string()))?;
        let html = lmd::render_html(
            &doc,
            &lmd::RenderOptions {
                dark: None,
                lecture_id: self.meta.id.clone(),
            },
        );
        write_atomic(&self.dir.join(HTML), html.as_bytes())
            .map_err(|e| fail(format!("could not save the page: {e}")))?;
        self.finish(step)
    }

    /// A cancelled step goes back to `Pending` so the lecture reads as paused, not failed.
    fn pause(&mut self) {
        let running: Vec<Step> = Step::ALL
            .into_iter()
            .filter(|s| self.state_is(*s, |st| matches!(st, StepState::Running)))
            .collect();
        for step in running {
            self.meta.steps.insert(step, StepState::Pending);
        }
        // Best effort: a stale `Running` still reads as interrupted, which also resumes.
        let _ = self.meta.save(self.dir);
    }
}

/// Runs every remaining step of the lecture in `dir`, from `meta.next_step()`.
pub async fn run_job<D: Deps>(
    deps: &D,
    dir: &Path,
    settings: &Settings,
    session: Option<&Session>,
    tx: &UnboundedSender<JobEvent>,
    cancel: &CancellationToken,
) {
    let meta = match Meta::load(dir) {
        Ok(m) => m,
        Err(e) => {
            let _ = tx.send(JobEvent::Failed(
                Step::Download,
                format!("could not read the lecture: {e}"),
            ));
            return;
        }
    };
    let mut job = Job { dir, meta, tx };
    match job.run_all(deps, settings, session, cancel).await {
        Ok(()) => job.emit(JobEvent::Finished),
        Err(Halt::Cancelled) => {
            job.pause();
            job.emit(JobEvent::Cancelled);
        }
        Err(Halt::Failed(step, message)) => {
            let _ = job.set(
                step,
                StepState::Failed {
                    message: message.clone(),
                },
            );
            job.emit(JobEvent::Failed(step, message));
        }
    }
}

/// Resets `step` and every later step to `Pending` and drops the generation files they own.
pub fn reset_from(dir: &Path, step: Step) -> Result<(), LibraryError> {
    let mut meta = Meta::load(dir)?;
    for s in Step::ALL.into_iter().filter(|s| *s >= step) {
        meta.steps.insert(s, StepState::Pending);
    }
    let gen_dir = dir.join(GEN_DIR);
    let remove = |name: &str| match std::fs::remove_file(gen_dir.join(name)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    };
    match step {
        Step::Download | Step::Transcribe | Step::Outline => {
            match std::fs::remove_dir_all(&gen_dir) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
        Step::Sections => {
            if let Ok(entries) = std::fs::read_dir(&gen_dir) {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if name.starts_with("section-") {
                        remove(&name)?;
                    }
                }
            }
            remove("primers.lmd")?;
            remove("closing.lmd")?;
            remove("coverage.json")?;
        }
        Step::Coverage => remove("coverage.json")?,
        Step::Render => {}
    }
    meta.save(dir)?;
    Ok(())
}

/// Handle to a job started in this run of the app.
#[derive(Clone)]
pub struct JobHandle {
    pub events: Signal<Vec<JobEvent>>,
    pub started: Instant,
    cancel: CancellationToken,
}

pub static JOBS: GlobalSignal<HashMap<String, JobHandle>> = Signal::global(HashMap::new);

/// A job is live until it has sent a terminal event.
pub fn is_live(id: &str) -> bool {
    JOBS.read()
        .get(id)
        .is_some_and(|h| !h.events.read().last().is_some_and(JobEvent::is_terminal))
}

pub fn cancel_job(id: &str) {
    if let Some(handle) = JOBS.peek().get(id) {
        handle.cancel.cancel();
    }
}

fn launch(id: String, dir: PathBuf, settings: Settings, session: Option<Session>) {
    if is_live(&id) {
        return;
    }
    let cancel = CancellationToken::new();
    // Owned by the root scope: the job outlives whichever screen started it.
    let events = Signal::new_in_scope(Vec::new(), ScopeId::ROOT);
    JOBS.write().insert(
        id,
        JobHandle {
            events,
            started: Instant::now(),
            cancel: cancel.clone(),
        },
    );
    let (tx, mut rx) = unbounded_channel();
    dioxus::core::spawn_forever(async move {
        let mut events = events;
        while let Some(event) = rx.recv().await {
            push_event(&mut events.write(), event);
        }
    });
    dioxus::core::spawn_forever(async move {
        run_job(&RealDeps, &dir, &settings, session.as_ref(), &tx, &cancel).await;
    });
}

fn find_dir(root: &Path, id: &str) -> Option<PathBuf> {
    library::list(root)
        .into_iter()
        .find(|e| e.meta.id == id)
        .map(|e| e.dir)
}

/// A directory for a new lecture; never one that already holds another lecture's metadata.
fn free_dir(base: PathBuf) -> PathBuf {
    if !base.join(library::META).exists() {
        return base;
    }
    let name = base
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    (2..)
        .map(|n| base.with_file_name(format!("{name} ({n})")))
        .find(|p| !p.join(library::META).exists())
        .unwrap_or(base)
}

fn same_host(a: &str, b: &str) -> bool {
    a.trim_end_matches('/') == b.trim_end_matches('/')
}

/// Starts processing the lecture at `url`; returns its lecture id. A lecture already in the
/// library is resumed rather than duplicated.
pub async fn start_job(
    url: &str,
    mut settings: Settings,
    session: Session,
) -> Result<String, anyhow::Error> {
    let lecture = parse_lecture_url(url)?;
    if !same_host(&lecture.host, &settings.host) {
        settings.host = lecture.host.clone();
        // A corrupt settings file is never overwritten by a side effect.
        if SETTINGS_ERROR.peek().is_none()
            && let Err(e) = settings.save()
        {
            eprintln!("could not save the Panopto host: {e}");
        }
        *SETTINGS.write() = settings.clone();
    }

    let (id, dir) = match library::list(&settings.library_root)
        .into_iter()
        .find(|e| e.meta.id == lecture.delivery_id)
    {
        Some(existing) => (existing.meta.id, existing.dir),
        None => {
            let info = Client::new(session.clone()).delivery_info(&lecture).await?;
            let date = info
                .date
                .unwrap_or_else(|| chrono::Local::now().date_naive());
            let dir = free_dir(lecture_dir(
                &settings.library_root,
                &info.course,
                date,
                &info.title,
            ));
            std::fs::create_dir_all(&dir)?;
            Meta {
                id: lecture.delivery_id.clone(),
                source_url: url.trim().to_string(),
                host: lecture.host.clone(),
                title: info.title,
                course: info.course,
                date,
                duration_secs: info.duration_secs,
                language: None,
                whisper_model: None,
                steps: BTreeMap::new(),
                created_at: chrono::Utc::now(),
            }
            .save(&dir)?;
            (lecture.delivery_id, dir)
        }
    };
    launch(id.clone(), dir, settings, Some(session));
    Ok(id)
}

/// Continues a paused, failed or interrupted lecture from its next step.
pub fn resume_job(id: &str) {
    let settings = SETTINGS.peek().clone();
    let session = SESSION.peek().clone();
    if let Some(dir) = find_dir(&settings.library_root, id) {
        launch(id.to_string(), dir, settings, session);
    }
}

/// Re-runs the lecture from `step`, discarding that step's and later steps' results.
pub fn retry_from(id: &str, step: Step) {
    if is_live(id) {
        return;
    }
    let settings = SETTINGS.peek().clone();
    let session = SESSION.peek().clone();
    let Some(dir) = find_dir(&settings.library_root, id) else {
        return;
    };
    if let Err(e) = reset_from(&dir, step) {
        eprintln!("could not reset the lecture: {e}");
        return;
    }
    launch(id.to_string(), dir, settings, session);
}

#[cfg(test)]
mod tests {
    use super::*;
    use library::LectureStatus;
    use std::sync::Mutex;
    use tokio::sync::mpsc::UnboundedReceiver;

    const LMD_DOC: &str = "+++\ntitle = \"T\"\ncourse = \"C\"\ndate = \"2026-11-03\"\nsource = \"https://x/y\"\nduration = \"1:00\"\n+++\n\n## Part\n\nHello.\n";

    #[derive(Default)]
    struct Fake {
        calls: Mutex<Vec<&'static str>>,
        fail_at: Option<&'static str>,
        cancel_at: Option<&'static str>,
        language: Mutex<Vec<Option<String>>>,
    }

    impl Fake {
        fn called(&self) -> Vec<&'static str> {
            self.calls.lock().unwrap().clone()
        }

        fn enter(&self, name: &'static str) -> Result<(), StepError> {
            self.calls.lock().unwrap().push(name);
            if self.fail_at == Some(name) {
                return Err(StepError::Failed(format!("{name} broke")));
            }
            if self.cancel_at == Some(name) {
                return Err(StepError::Cancelled);
            }
            Ok(())
        }
    }

    impl Deps for Fake {
        async fn download(
            &self,
            _meta: &Meta,
            _session: &Session,
            out: &Path,
            on_progress: &(dyn Fn(f32) + Send + Sync),
            _cancel: &CancellationToken,
        ) -> Result<(), StepError> {
            self.enter("download")?;
            on_progress(0.5);
            std::fs::write(out, b"wav").map_err(StepError::failed)
        }

        async fn transcribe(
            &self,
            _audio: &Path,
            settings: &Settings,
            _meta: &Meta,
            on_progress: Arc<dyn Fn(TranscribeProgress) + Send + Sync>,
            _cancel: &CancellationToken,
        ) -> Result<Transcript, StepError> {
            self.enter("transcribe")?;
            self.language
                .lock()
                .unwrap()
                .push(settings.language.clone());
            on_progress(TranscribeProgress::ModelDownload(0.5));
            on_progress(TranscribeProgress::Transcribing(0.25));
            Ok(Transcript {
                segments: vec![Segment {
                    start_ms: 0,
                    end_ms: 1000,
                    text: "hello".into(),
                }],
                language: "fr".into(),
                model: "tiny".into(),
            })
        }

        async fn generate(
            &self,
            ctx: &GenContext,
            _dir: &Path,
            _settings: &Settings,
            on_event: &(dyn Fn(GenEvent) + Send + Sync),
            _cancel: &CancellationToken,
        ) -> Result<String, StepError> {
            on_event(GenEvent::Outline);
            on_event(GenEvent::Section { index: 0, total: 3 });
            self.enter("generate")?;
            on_event(GenEvent::Section { index: 1, total: 3 });
            on_event(GenEvent::Coverage);
            assert_eq!(ctx.language, "French");
            assert_eq!(ctx.duration, "1:00");
            assert!(ctx.transcript_txt.contains("hello"));
            assert_eq!(ctx.segments.len(), 1);
            Ok(LMD_DOC.to_string())
        }
    }

    fn meta() -> Meta {
        Meta {
            id: "abc".into(),
            source_url: "https://x/y".into(),
            host: "https://x".into(),
            title: "T".into(),
            course: "C".into(),
            date: chrono::NaiveDate::from_ymd_opt(2026, 11, 3).unwrap(),
            duration_secs: 60.0,
            language: None,
            whisper_model: None,
            steps: BTreeMap::new(),
            created_at: chrono::DateTime::from_timestamp(0, 0).unwrap(),
        }
    }

    fn session() -> Session {
        Session {
            host: "https://x".into(),
            cookies: vec![],
        }
    }

    fn settings() -> Settings {
        Settings {
            doc_language_english: false,
            ..Settings::default()
        }
    }

    fn drain(rx: &mut UnboundedReceiver<JobEvent>) -> Vec<JobEvent> {
        std::iter::from_fn(|| rx.try_recv().ok()).collect()
    }

    async fn run(
        fake: &Fake,
        dir: &Path,
        settings: &Settings,
        session: Option<&Session>,
    ) -> Vec<JobEvent> {
        let (tx, mut rx) = unbounded_channel();
        run_job(fake, dir, settings, session, &tx, &CancellationToken::new()).await;
        drain(&mut rx)
    }

    fn dir_with(m: &Meta) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        m.save(d.path()).unwrap();
        d
    }

    fn done(m: &mut Meta, steps: &[Step]) {
        for s in steps {
            m.steps.insert(*s, StepState::Done);
        }
    }

    #[tokio::test]
    async fn job_runs_all_steps_in_order() {
        let d = dir_with(&meta());
        let fake = Fake::default();
        let events = run(&fake, d.path(), &settings(), Some(&session())).await;

        let started: Vec<Step> = events
            .iter()
            .filter_map(|e| match e {
                JobEvent::StepStarted(s) => Some(*s),
                _ => None,
            })
            .collect();
        assert_eq!(started, Step::ALL);
        let finished: Vec<Step> = events
            .iter()
            .filter_map(|e| match e {
                JobEvent::StepDone(s) => Some(*s),
                _ => None,
            })
            .collect();
        assert_eq!(finished, Step::ALL);
        assert_eq!(events.last(), Some(&JobEvent::Finished));
        assert!(events.contains(&JobEvent::Detail(Step::Sections, "Section 1 of 3".into())));
        assert!(events.contains(&JobEvent::Detail(Step::Sections, "Section 2 of 3".into())));
        assert!(events.contains(&JobEvent::Detail(
            Step::Transcribe,
            MODEL_DOWNLOAD_DETAIL.into()
        )));
        assert!(events.contains(&JobEvent::Detail(Step::Transcribe, "Transcribing".into())));
        assert_eq!(fake.called(), ["download", "transcribe", "generate"]);

        let m = Meta::load(d.path()).unwrap();
        assert_eq!(m.status(), LectureStatus::Ready);
        assert_eq!(m.language.as_deref(), Some("fr"));
        assert_eq!(m.whisper_model.as_deref(), Some("tiny"));
        let html = std::fs::read_to_string(d.path().join(HTML)).unwrap();
        assert!(html.contains("<html"));
        assert_eq!(
            std::fs::read_to_string(d.path().join(LMD)).unwrap(),
            LMD_DOC
        );
    }

    #[tokio::test]
    async fn job_resumes_from_next_step() {
        let mut m = meta();
        done(&mut m, &[Step::Download, Step::Transcribe]);
        let d = dir_with(&m);
        transcribe::write_outputs(
            d.path(),
            &[Segment {
                start_ms: 0,
                end_ms: 1000,
                text: "hello".into(),
            }],
        )
        .unwrap();
        m.language = Some("fr".into());
        m.save(d.path()).unwrap();

        let fake = Fake::default();
        let events = run(&fake, d.path(), &settings(), Some(&session())).await;
        assert_eq!(fake.called(), ["generate"]);
        assert_eq!(events.last(), Some(&JobEvent::Finished));
        assert!(!events.contains(&JobEvent::StepStarted(Step::Download)));
    }

    #[tokio::test]
    async fn failure_marks_step_failed_and_stops() {
        let d = dir_with(&meta());
        let fake = Fake {
            fail_at: Some("transcribe"),
            ..Fake::default()
        };
        let events = run(&fake, d.path(), &settings(), Some(&session())).await;
        assert_eq!(
            events.last(),
            Some(&JobEvent::Failed(
                Step::Transcribe,
                "transcribe broke".into()
            ))
        );
        assert_eq!(fake.called(), ["download", "transcribe"]);
        let m = Meta::load(d.path()).unwrap();
        assert_eq!(m.steps[&Step::Download], StepState::Done);
        assert_eq!(
            m.steps[&Step::Transcribe],
            StepState::Failed {
                message: "transcribe broke".into()
            }
        );
        assert_eq!(m.status(), LectureStatus::Failed(Step::Transcribe));
    }

    #[tokio::test]
    async fn generation_failure_blames_the_running_substep() {
        let mut m = meta();
        done(&mut m, &[Step::Download, Step::Transcribe]);
        let d = dir_with(&m);
        std::fs::write(d.path().join(TRANSCRIPT_TXT), "hello").unwrap();
        std::fs::write(
            d.path().join(TRANSCRIPT_JSON),
            r#"[{"start_ms":0,"end_ms":1,"text":"hello"}]"#,
        )
        .unwrap();
        let mut m = Meta::load(d.path()).unwrap();
        m.language = Some("fr".into());
        m.save(d.path()).unwrap();
        let fake = Fake {
            fail_at: Some("generate"),
            ..Fake::default()
        };
        run(&fake, d.path(), &settings(), None).await;
        let m = Meta::load(d.path()).unwrap();
        assert_eq!(m.steps[&Step::Outline], StepState::Done);
        assert!(matches!(m.steps[&Step::Sections], StepState::Failed { .. }));
    }

    #[tokio::test]
    async fn cancel_pauses_instead_of_failing() {
        let d = dir_with(&meta());
        let fake = Fake {
            cancel_at: Some("transcribe"),
            ..Fake::default()
        };
        let events = run(&fake, d.path(), &settings(), Some(&session())).await;
        assert_eq!(events.last(), Some(&JobEvent::Cancelled));
        let m = Meta::load(d.path()).unwrap();
        assert_eq!(m.steps[&Step::Transcribe], StepState::Pending);
        assert_eq!(m.next_step(), Some(Step::Transcribe));
        assert_eq!(m.status(), LectureStatus::InProgress(Step::Transcribe));
    }

    #[tokio::test]
    async fn signed_out_download_fails_with_sign_in_message() {
        let d = dir_with(&meta());
        let fake = Fake::default();
        let events = run(&fake, d.path(), &settings(), None).await;
        assert_eq!(
            events.last(),
            Some(&JobEvent::Failed(Step::Download, SIGN_IN_MESSAGE.into()))
        );
        assert!(fake.called().is_empty());
    }

    #[test]
    fn retry_from_resets_later_steps() {
        let mut m = meta();
        for s in Step::ALL {
            m.steps.insert(s, StepState::Done);
        }
        m.steps.insert(
            Step::Sections,
            StepState::Failed {
                message: "x".into(),
            },
        );
        let d = dir_with(&m);
        let gen_dir = d.path().join(GEN_DIR);
        std::fs::create_dir_all(&gen_dir).unwrap();
        for f in [
            "outline.json",
            "section-00.lmd",
            "primers.lmd",
            "closing.lmd",
            "coverage.json",
        ] {
            std::fs::write(gen_dir.join(f), "x").unwrap();
        }

        reset_from(d.path(), Step::Sections).unwrap();
        let m = Meta::load(d.path()).unwrap();
        assert_eq!(m.steps[&Step::Download], StepState::Done);
        assert_eq!(m.steps[&Step::Transcribe], StepState::Done);
        assert_eq!(m.steps[&Step::Outline], StepState::Done);
        for s in [Step::Sections, Step::Coverage, Step::Render] {
            assert_eq!(m.steps[&s], StepState::Pending);
        }
        assert!(gen_dir.join("outline.json").exists());
        for f in [
            "section-00.lmd",
            "primers.lmd",
            "closing.lmd",
            "coverage.json",
        ] {
            assert!(!gen_dir.join(f).exists(), "{f} should be gone");
        }

        reset_from(d.path(), Step::Outline).unwrap();
        assert!(!gen_dir.exists());
        assert_eq!(
            Meta::load(d.path()).unwrap().next_step(),
            Some(Step::Outline)
        );
    }

    #[tokio::test]
    async fn audio_deleted_unless_keep_audio() {
        for (keep, expected) in [(false, false), (true, true)] {
            let mut m = meta();
            done(&mut m, &[Step::Download]);
            let d = dir_with(&m);
            std::fs::write(d.path().join(AUDIO), b"wav").unwrap();
            let s = Settings {
                keep_audio: keep,
                ..settings()
            };
            run(&Fake::default(), d.path(), &s, Some(&session())).await;
            assert_eq!(d.path().join(AUDIO).exists(), expected, "keep_audio={keep}");
        }
    }

    #[tokio::test]
    async fn running_meta_after_crash_resumes() {
        let mut m = meta();
        done(&mut m, &[Step::Download]);
        m.steps.insert(Step::Transcribe, StepState::Running);
        let d = dir_with(&m);
        assert_eq!(
            Meta::load(d.path()).unwrap().status(),
            LectureStatus::Interrupted(Step::Transcribe)
        );
        let fake = Fake::default();
        let events = run(&fake, d.path(), &settings(), Some(&session())).await;
        assert_eq!(fake.called(), ["transcribe", "generate"]);
        assert_eq!(events.last(), Some(&JobEvent::Finished));
    }

    #[test]
    fn language_names_and_durations() {
        assert_eq!(language_name("de"), "German");
        assert_eq!(language_name("sv"), "sv");
        assert_eq!(format_duration(59.6), "1:00");
        assert_eq!(format_duration(3725.0), "1:02:05");
        assert_eq!(format_duration(754.0), "12:34");
    }

    #[test]
    fn progress_and_detail_events_coalesce() {
        let mut v = Vec::new();
        for e in [
            JobEvent::StepStarted(Step::Download),
            JobEvent::Progress(Step::Download, 0.1),
            JobEvent::Progress(Step::Download, 0.2),
            JobEvent::Detail(Step::Download, "a".into()),
            JobEvent::Progress(Step::Download, 0.3),
        ] {
            push_event(&mut v, e);
        }
        assert_eq!(v.len(), 4);
        assert_eq!(v[1], JobEvent::Progress(Step::Download, 0.2));
    }
}
