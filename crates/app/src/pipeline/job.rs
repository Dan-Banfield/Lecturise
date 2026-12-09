//! The job state machine: runs the remaining steps of one lecture and keeps `meta.json` current.
//!
//! All file IO runs through `spawn_blocking` so it never stalls the UI thread.

use std::fmt::Display;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use library::{
    AUDIO, GEN_DIR, HTML, LMD, LibraryError, Meta, Segment, Step, StepState, TRANSCRIPT_JSON,
    TRANSCRIPT_TXT, write_atomic,
};
use panopto::Session;
use summarise::{GenContext, GenEvent};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio_util::sync::CancellationToken;

use super::deps::{Deps, StepError, TranscribeProgress};
use super::throttle::SharedThrottle;
use super::{
    JobEvent, LOADING_DETAIL, MODEL_DOWNLOAD_DETAIL, SIGN_IN_MESSAGE, TRANSCRIBING_DETAIL,
};
use crate::settings::Settings;

const INVALID_DOCUMENT: &str = "Generated document is invalid — regenerating will fix it";
const WAITING_DETAIL: &str = "Waiting for another transcription to finish";
const AUDIO_MISSING: &str = "The audio file is missing — download it again";

/// English name for a Whisper language code; unknown codes are returned as they are.
fn language_name(code: &str) -> String {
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

/// Both transcript files exist and parse: transcription already finished.
fn transcript_usable(dir: &Path) -> bool {
    let json = std::fs::read(dir.join(TRANSCRIPT_JSON))
        .is_ok_and(|b| serde_json::from_slice::<Vec<Segment>>(&b).is_ok());
    json && std::fs::read_to_string(dir.join(TRANSCRIPT_TXT)).is_ok()
}

/// Why `run_all` stopped.
enum Halt {
    Cancelled,
    Failed(Step, String),
}

fn halt(step: Step, e: StepError) -> Halt {
    match e {
        StepError::Cancelled => Halt::Cancelled,
        StepError::NotAuthorized => Halt::Failed(step, SIGN_IN_MESSAGE.to_string()),
        StepError::Failed(m) => Halt::Failed(step, m),
    }
}

/// Runs blocking `f` off the async threads; failures are attributed to `step`.
async fn io<T, E>(
    step: Step,
    what: &str,
    f: impl FnOnce() -> Result<T, E> + Send + 'static,
) -> Result<T, Halt>
where
    T: Send + 'static,
    E: Display + Send + 'static,
{
    match tokio::task::spawn_blocking(f).await {
        Ok(Ok(v)) => Ok(v),
        Ok(Err(e)) => Err(Halt::Failed(step, format!("{what}: {e}"))),
        Err(e) => Err(Halt::Failed(step, format!("background task failed: {e}"))),
    }
}

const GEN_STEPS: [Step; 3] = [Step::Outline, Step::Sections, Step::Coverage];

struct Job<'a> {
    dir: PathBuf,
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

    async fn save(&self, step: Step) -> Result<(), Halt> {
        let (meta, dir) = (self.meta.clone(), self.dir.clone());
        io(step, "could not save progress", move || meta.save(&dir)).await
    }

    async fn set(&mut self, step: Step, state: StepState) -> Result<(), Halt> {
        self.meta.steps.insert(step, state);
        self.save(step).await
    }

    async fn start(&mut self, step: Step) -> Result<(), Halt> {
        self.set(step, StepState::Running).await?;
        self.emit(JobEvent::StepStarted(step));
        Ok(())
    }

    async fn finish(&mut self, step: Step) -> Result<(), Halt> {
        self.set(step, StepState::Done).await?;
        self.emit(JobEvent::StepDone(step));
        Ok(())
    }

    /// Starts `step` unless it is already running or done. False when it was already done.
    async fn begin(&mut self, step: Step) -> Result<bool, Halt> {
        if self.state_is(step, |s| matches!(s, StepState::Done)) {
            return Ok(false);
        }
        if !self.state_is(step, |s| matches!(s, StepState::Running)) {
            self.start(step).await?;
        }
        Ok(true)
    }

    async fn complete(&mut self, step: Step) -> Result<(), Halt> {
        if self.state_is(step, |s| matches!(s, StepState::Done)) {
            Ok(())
        } else {
            self.finish(step).await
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
                Step::Render => self.render().await?,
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
        self.start(step).await?;
        let tx = self.tx.clone();
        let throttle = SharedThrottle::default();
        let sink = move |f: f32| {
            if throttle.allow(f) {
                let _ = tx.send(JobEvent::Progress(step, f));
            }
        };
        deps.download(&self.meta, session, &self.dir.join(AUDIO), &sink, cancel)
            .await
            .map_err(|e| halt(step, e))?;
        self.finish(step).await
    }

    async fn transcribe<D: Deps>(
        &mut self,
        deps: &D,
        settings: &Settings,
        cancel: &CancellationToken,
    ) -> Result<(), Halt> {
        let step = Step::Transcribe;
        let dir = self.dir.clone();
        let audio = dir.join(AUDIO);
        let (have_transcript, have_audio) = io(step, "could not inspect the lecture", {
            let dir = dir.clone();
            move || Ok::<_, String>((transcript_usable(&dir), dir.join(AUDIO).exists()))
        })
        .await?;

        // A crash after the transcript was written but before `Done` was saved.
        if have_transcript {
            self.start(step).await?;
            return self.finish_transcribe(settings).await;
        }
        if !have_audio {
            self.meta.steps.insert(step, StepState::Pending);
            return Err(Halt::Failed(Step::Download, AUDIO_MISSING.to_string()));
        }

        self.start(step).await?;
        let tx = self.tx.clone();
        let downloading = AtomicBool::new(false);
        let throttle = SharedThrottle::default();
        let sink: Arc<dyn Fn(TranscribeProgress) + Send + Sync> = Arc::new(move |p| match p {
            TranscribeProgress::ModelDownload(f) => {
                if !downloading.swap(true, Ordering::Relaxed) {
                    let _ = tx.send(JobEvent::Detail(step, MODEL_DOWNLOAD_DETAIL.to_string()));
                }
                if throttle.allow(f) {
                    let _ = tx.send(JobEvent::Progress(step, f));
                }
            }
            TranscribeProgress::Loading => {
                downloading.store(true, Ordering::Relaxed);
                let _ = tx.send(JobEvent::Detail(step, LOADING_DETAIL.to_string()));
            }
            TranscribeProgress::Waiting => {
                downloading.store(true, Ordering::Relaxed);
                let _ = tx.send(JobEvent::Detail(step, WAITING_DETAIL.to_string()));
            }
            TranscribeProgress::Transcribing(f) => {
                if downloading.swap(false, Ordering::Relaxed) {
                    let _ = tx.send(JobEvent::Detail(step, TRANSCRIBING_DETAIL.to_string()));
                }
                if throttle.allow(f) {
                    let _ = tx.send(JobEvent::Progress(step, f));
                }
            }
        });
        let out = deps
            .transcribe(&audio, settings, &self.meta, sink, cancel)
            .await
            .map_err(|e| halt(step, e))?;
        let segments = out.segments;
        let write_dir = dir.clone();
        io(step, "could not save the transcript", move || {
            transcribe::write_outputs(&write_dir, &segments)
        })
        .await?;
        if !out.language.is_empty() {
            self.meta.language = Some(out.language);
        }
        self.meta.whisper_model = Some(out.model);
        self.finish_transcribe(settings).await
    }

    /// Saves `Done` first; only then is the audio disposable, and failing to delete it is harmless.
    async fn finish_transcribe(&mut self, settings: &Settings) -> Result<(), Halt> {
        self.finish(Step::Transcribe).await?;
        if !settings.keep_audio {
            let audio = self.dir.join(AUDIO);
            let removed = tokio::task::spawn_blocking(move || match std::fs::remove_file(audio) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            })
            .await;
            if let Ok(Err(e)) = removed {
                eprintln!("could not delete the audio file: {e}");
            }
        }
        Ok(())
    }

    async fn on_gen_event(&mut self, event: GenEvent) -> Result<(), Halt> {
        match event {
            GenEvent::Outline => {
                self.begin(Step::Outline).await?;
            }
            GenEvent::Section { index, total } => {
                self.complete(Step::Outline).await?;
                if self.begin(Step::Sections).await? {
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
                self.complete(Step::Outline).await?;
                self.complete(Step::Sections).await?;
                self.begin(Step::Coverage).await?;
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
        let dir = self.dir.clone();
        let ctx = {
            let (dir, meta, settings) = (dir.clone(), self.meta.clone(), settings.clone());
            // Missing transcript files mean the transcription output is gone, not the outline.
            io(Step::Transcribe, "Transcript unavailable", move || {
                build_context(&dir, &meta, &settings)
            })
            .await?
        };
        let (gtx, mut grx) = unbounded_channel();
        let sink = move |e: GenEvent| {
            let _ = gtx.send(e);
        };
        let run = deps.generate(&ctx, &dir, settings, &sink, cancel);
        tokio::pin!(run);
        let result = loop {
            tokio::select! {
                biased;
                Some(e) = grx.recv() => self.on_gen_event(e).await?,
                r = &mut run => break r,
            }
        };
        while let Ok(e) = grx.try_recv() {
            self.on_gen_event(e).await?;
        }
        match result {
            Ok(document) => {
                let dir = self.dir.clone();
                io(Step::Coverage, "could not save the document", move || {
                    save_generated(&dir, &document)
                })
                .await?;
                for step in GEN_STEPS {
                    self.complete(step).await?;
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

    async fn render(&mut self) -> Result<(), Halt> {
        let step = Step::Render;
        self.start(step).await?;
        let (dir, id) = (self.dir.clone(), self.meta.id.clone());
        let outcome = tokio::task::spawn_blocking(move || render_files(&dir, id))
            .await
            .map_err(|e| Halt::Failed(step, format!("background task failed: {e}")))?;
        match outcome {
            Ok(()) => self.finish(step).await,
            Err(RenderError::Invalid(m)) => {
                eprintln!("generated document is invalid: {m}");
                // Re-reading the same file cannot help; send the user back to regenerate it.
                self.meta.steps.insert(step, StepState::Pending);
                Err(Halt::Failed(Step::Sections, INVALID_DOCUMENT.to_string()))
            }
            Err(RenderError::Io(m)) => Err(Halt::Failed(step, m)),
        }
    }

    /// A cancelled step goes back to `Pending` so the lecture reads as paused, not failed.
    async fn pause(&mut self) {
        let running: Vec<Step> = Step::ALL
            .into_iter()
            .filter(|s| self.state_is(*s, |st| matches!(st, StepState::Running)))
            .collect();
        for step in running {
            self.meta.steps.insert(step, StepState::Pending);
        }
        // Best effort: a stale `Running` still reads as interrupted, which also resumes.
        let _ = self.save(Step::Download).await;
    }
}

/// Writes the new lecture source. Answers saved against the old document are dropped in the
/// same step, so they can never be restored onto the new widgets (even if rendering fails).
fn save_generated(dir: &Path, document: &str) -> std::io::Result<()> {
    match std::fs::remove_file(dir.join(library::PROGRESS)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    write_atomic(&dir.join(LMD), document.as_bytes())
}

enum RenderError {
    Invalid(String),
    Io(String),
}

fn render_files(dir: &Path, lecture_id: String) -> Result<(), RenderError> {
    let source = std::fs::read_to_string(dir.join(LMD))
        .map_err(|e| RenderError::Io(format!("could not read the document: {e}")))?;
    let doc = lmd::parse(&source).map_err(|e| RenderError::Invalid(e.to_string()))?;
    let html = lmd::render_html(
        &doc,
        &lmd::RenderOptions {
            dark: None,
            lecture_id,
        },
    );
    write_atomic(&dir.join(HTML), html.as_bytes())
        .map_err(|e| RenderError::Io(format!("could not save the page: {e}")))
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
    let load_dir = dir.to_path_buf();
    let loaded = tokio::task::spawn_blocking(move || Meta::load(&load_dir)).await;
    let meta = match loaded {
        Ok(Ok(m)) => m,
        Ok(Err(e)) => {
            let _ = tx.send(JobEvent::Failed(
                Step::Download,
                format!("could not read the lecture: {e}"),
            ));
            return;
        }
        Err(e) => {
            let _ = tx.send(JobEvent::Failed(
                Step::Download,
                format!("background task failed: {e}"),
            ));
            return;
        }
    };
    let mut job = Job {
        dir: dir.to_path_buf(),
        meta,
        tx,
    };
    match job.run_all(deps, settings, session, cancel).await {
        Ok(()) => job.emit(JobEvent::Finished),
        Err(Halt::Cancelled) => {
            job.pause().await;
            job.emit(JobEvent::Cancelled);
        }
        Err(Halt::Failed(step, message)) => {
            let _ = job
                .set(
                    step,
                    StepState::Failed {
                        message: message.clone(),
                    },
                )
                .await;
            job.emit(JobEvent::Failed(step, message));
        }
    }
}

/// Puts every `Failed` step back to `Pending` and keeps all files, so resuming continues
/// from the failed step with finished work (transcript, generated sections) intact.
/// Blocking: call from `spawn_blocking`.
pub fn reset_failed(dir: &Path) -> Result<(), LibraryError> {
    let mut meta = Meta::load(dir)?;
    for s in Step::ALL {
        if matches!(meta.steps.get(&s), Some(StepState::Failed { .. })) {
            meta.steps.insert(s, StepState::Pending);
        }
    }
    meta.save(dir)
}

/// Resets `step` and every later step to `Pending` and drops the files they own.
/// Blocking: call from `spawn_blocking`.
pub fn reset_from(dir: &Path, step: Step) -> Result<(), LibraryError> {
    let mut meta = Meta::load(dir)?;
    for s in Step::ALL.into_iter().filter(|s| *s >= step) {
        meta.steps.insert(s, StepState::Pending);
    }
    let remove_in = |base: &Path, name: &str| match std::fs::remove_file(base.join(name)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    };
    let gen_dir = dir.join(GEN_DIR);
    let remove = |name: &str| remove_in(&gen_dir, name);
    if step <= Step::Sections {
        // Saved answers belong to the old widgets, which are about to be replaced.
        remove_in(dir, library::PROGRESS)?;
    }
    if step <= Step::Transcribe {
        // Otherwise the stale transcript would be taken as finished work.
        remove_in(dir, TRANSCRIPT_JSON)?;
        remove_in(dir, TRANSCRIPT_TXT)?;
    }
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
                    if name.starts_with(summarise::SECTION_PREFIX) {
                        remove(&name)?;
                    }
                }
            }
            remove(summarise::PRIMERS_FILE)?;
            remove(summarise::CLOSING_FILE)?;
            remove(summarise::COVERAGE_FILE)?;
        }
        Step::Coverage => remove(summarise::COVERAGE_FILE)?,
        Step::Render => {}
    }
    meta.save(dir)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::deps::Transcript;
    use library::LectureStatus;
    use std::collections::BTreeMap;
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
            on_progress(TranscribeProgress::Loading);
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
        std::fs::write(d.path().join(library::PROGRESS), "{}").unwrap();
        let fake = Fake::default();
        let events = run(&fake, d.path(), &settings(), Some(&session())).await;
        assert!(
            !d.path().join(library::PROGRESS).exists(),
            "generation clears answers saved for the old document"
        );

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
        let detail_at = |d: &str| {
            events
                .iter()
                .position(|e| *e == JobEvent::Detail(Step::Transcribe, d.into()))
        };
        let (loading, transcribing) = (detail_at(LOADING_DETAIL), detail_at(TRANSCRIBING_DETAIL));
        assert!(loading.is_some() && loading < transcribing, "{events:?}");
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

        write_transcript(d.path());
        std::fs::write(d.path().join(library::PROGRESS), "{}").unwrap();
        reset_from(d.path(), Step::Coverage).unwrap();
        assert!(d.path().join(library::PROGRESS).exists());
        reset_from(d.path(), Step::Sections).unwrap();
        assert!(!d.path().join(library::PROGRESS).exists());
        reset_from(d.path(), Step::Outline).unwrap();
        assert!(!gen_dir.exists());
        assert!(
            d.path().join(TRANSCRIPT_JSON).exists(),
            "Outline reset keeps the transcript"
        );
        assert_eq!(
            Meta::load(d.path()).unwrap().next_step(),
            Some(Step::Outline)
        );

        reset_from(d.path(), Step::Transcribe).unwrap();
        assert!(!d.path().join(TRANSCRIPT_JSON).exists());
        assert!(!d.path().join(TRANSCRIPT_TXT).exists());
        assert_eq!(
            Meta::load(d.path()).unwrap().next_step(),
            Some(Step::Transcribe)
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
        std::fs::write(d.path().join(AUDIO), b"wav").unwrap();
        assert_eq!(
            Meta::load(d.path()).unwrap().status(),
            LectureStatus::Interrupted(Step::Transcribe)
        );
        let fake = Fake::default();
        let events = run(&fake, d.path(), &settings(), Some(&session())).await;
        assert_eq!(fake.called(), ["transcribe", "generate"]);
        assert_eq!(events.last(), Some(&JobEvent::Finished));
    }

    fn write_transcript(dir: &Path) {
        transcribe::write_outputs(
            dir,
            &[Segment {
                start_ms: 0,
                end_ms: 1000,
                text: "hello".into(),
            }],
        )
        .unwrap();
    }

    #[tokio::test]
    async fn finished_transcript_is_not_redone_after_a_crash() {
        let mut m = meta();
        done(&mut m, &[Step::Download]);
        m.steps.insert(Step::Transcribe, StepState::Running);
        m.language = Some("fr".into());
        let d = dir_with(&m);
        write_transcript(d.path());
        // No audio on disk: it was deleted just before the crash.
        let fake = Fake::default();
        let events = run(&fake, d.path(), &settings(), Some(&session())).await;
        assert_eq!(fake.called(), ["generate"]);
        assert_eq!(events.last(), Some(&JobEvent::Finished));
        assert_eq!(
            Meta::load(d.path()).unwrap().steps[&Step::Transcribe],
            StepState::Done
        );
    }

    #[tokio::test]
    async fn missing_audio_without_transcript_sends_user_back_to_download() {
        let mut m = meta();
        done(&mut m, &[Step::Download]);
        let d = dir_with(&m);
        let fake = Fake::default();
        let events = run(&fake, d.path(), &settings(), Some(&session())).await;
        assert_eq!(
            events.last(),
            Some(&JobEvent::Failed(Step::Download, AUDIO_MISSING.into()))
        );
        assert!(fake.called().is_empty());
        assert_eq!(
            Meta::load(d.path()).unwrap().next_step(),
            Some(Step::Download)
        );
    }

    #[test]
    fn saving_a_generated_document_drops_saved_answers() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(library::PROGRESS), "{}").unwrap();
        save_generated(d.path(), "new").unwrap();
        assert!(!d.path().join(library::PROGRESS).exists());
        assert_eq!(std::fs::read_to_string(d.path().join(LMD)).unwrap(), "new");
        save_generated(d.path(), "again").unwrap();
    }

    #[tokio::test]
    async fn invalid_document_is_blamed_on_sections() {
        let mut m = meta();
        for s in [
            Step::Download,
            Step::Transcribe,
            Step::Outline,
            Step::Sections,
            Step::Coverage,
        ] {
            m.steps.insert(s, StepState::Done);
        }
        let d = dir_with(&m);
        std::fs::write(d.path().join(LMD), "no front matter here").unwrap();
        let events = run(&Fake::default(), d.path(), &settings(), None).await;
        assert_eq!(
            events.last(),
            Some(&JobEvent::Failed(Step::Sections, INVALID_DOCUMENT.into()))
        );
        let m = Meta::load(d.path()).unwrap();
        assert_eq!(m.steps[&Step::Render], StepState::Pending);
        assert!(matches!(m.steps[&Step::Sections], StepState::Failed { .. }));
        assert!(!d.path().join(HTML).exists());
    }

    #[tokio::test]
    async fn missing_transcript_files_are_blamed_on_transcribe() {
        let mut m = meta();
        done(&mut m, &[Step::Download, Step::Transcribe]);
        let d = dir_with(&m);
        let fake = Fake::default();
        let events = run(&fake, d.path(), &settings(), None).await;
        assert!(matches!(
            events.last(),
            Some(JobEvent::Failed(Step::Transcribe, _))
        ));
        assert!(fake.called().is_empty());
        assert_eq!(
            Meta::load(d.path()).unwrap().status(),
            LectureStatus::Failed(Step::Transcribe)
        );
    }

    #[tokio::test]
    async fn not_authorized_fails_with_sign_in_message() {
        struct Denied;
        impl Deps for Denied {
            async fn download(
                &self,
                _: &Meta,
                _: &Session,
                _: &Path,
                _: &(dyn Fn(f32) + Send + Sync),
                _: &CancellationToken,
            ) -> Result<(), StepError> {
                Err(StepError::NotAuthorized)
            }
            async fn transcribe(
                &self,
                _: &Path,
                _: &Settings,
                _: &Meta,
                _: Arc<dyn Fn(TranscribeProgress) + Send + Sync>,
                _: &CancellationToken,
            ) -> Result<Transcript, StepError> {
                unreachable!()
            }
            async fn generate(
                &self,
                _: &GenContext,
                _: &Path,
                _: &Settings,
                _: &(dyn Fn(GenEvent) + Send + Sync),
                _: &CancellationToken,
            ) -> Result<String, StepError> {
                unreachable!()
            }
        }
        let d = dir_with(&meta());
        let (tx, mut rx) = unbounded_channel();
        run_job(
            &Denied,
            d.path(),
            &settings(),
            Some(&session()),
            &tx,
            &CancellationToken::new(),
        )
        .await;
        assert_eq!(
            drain(&mut rx).last(),
            Some(&JobEvent::Failed(Step::Download, SIGN_IN_MESSAGE.into()))
        );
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
    fn reset_failed_only_flips_the_failed_step() {
        let mut m = meta();
        for st in [
            Step::Download,
            Step::Transcribe,
            Step::Outline,
            Step::Sections,
        ] {
            m.steps.insert(st, StepState::Done);
        }
        m.steps.insert(
            Step::Coverage,
            StepState::Failed {
                message: "x".into(),
            },
        );
        let d = dir_with(&m);
        let gen_dir = d.path().join(GEN_DIR);
        std::fs::create_dir_all(&gen_dir).unwrap();
        std::fs::write(gen_dir.join("section-00.lmd"), "x").unwrap();
        write_transcript(d.path());
        reset_failed(d.path()).unwrap();
        let m = Meta::load(d.path()).unwrap();
        assert_eq!(m.steps[&Step::Coverage], StepState::Pending);
        assert_eq!(m.steps[&Step::Sections], StepState::Done);
        assert_eq!(m.next_step(), Some(Step::Coverage));
        assert!(gen_dir.join("section-00.lmd").exists());
        assert!(d.path().join(TRANSCRIPT_JSON).exists());
    }
}
