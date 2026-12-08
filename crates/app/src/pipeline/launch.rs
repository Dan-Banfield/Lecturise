//! Starting, resuming and tracking jobs: the Dioxus-facing side of the pipeline.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Instant;

use dioxus::prelude::*;
use library::{Meta, Step, lecture_dir};
use panopto::{Client, PanoptoError, Session, parse_lecture_url};
use tokio::sync::mpsc::unbounded_channel;
use tokio_util::sync::CancellationToken;

use super::deps::RealDeps;
use super::job::{reset_failed, reset_from, run_job};
use super::{JobEvent, SIGN_IN_MESSAGE, push_event};
use crate::settings::Settings;
use crate::state::{SESSION, SETTINGS, SETTINGS_ERROR};

/// Handle to a job started in this run of the app.
#[derive(Clone)]
pub struct JobHandle {
    pub events: Signal<Vec<JobEvent>>,
    pub started: Instant,
    cancel: CancellationToken,
}

pub static JOBS: GlobalSignal<HashMap<String, JobHandle>> = Signal::global(HashMap::new);

/// Delivery ids whose `start_job` is between "requested" and "job launched".
static STARTING: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// Marks `id` as starting; false when it already was.
fn claim(set: &mut BTreeSet<String>, id: &str) -> bool {
    set.insert(id.to_string())
}

/// Releases the in-flight claim on drop, whatever way `start_job` exits.
struct Claim(String);

impl Claim {
    fn try_new(id: &str) -> Option<Self> {
        let mut set = STARTING.lock().unwrap_or_else(|e| e.into_inner());
        claim(&mut set, id).then(|| Self(id.to_string()))
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        STARTING
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.0);
    }
}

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
            if matches!(&event, JobEvent::Failed(_, m) if m == SIGN_IN_MESSAGE) {
                // So the UI shows the sign-in button again.
                *SESSION.write() = None;
            }
            push_event(&mut events.write(), event);
        }
    });
    dioxus::core::spawn_forever(async move {
        run_job(&RealDeps, &dir, &settings, session.as_ref(), &tx, &cancel).await;
    });
}

/// The lecture with delivery id `id`, if it is in the library. Scans off the UI thread.
async fn find_existing(root: PathBuf, id: String) -> Option<(String, PathBuf)> {
    tokio::task::spawn_blocking(move || {
        library::list(&root)
            .into_iter()
            .find(|e| e.meta.id == id)
            .map(|e| (e.meta.id, e.dir))
    })
    .await
    .ok()
    .flatten()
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
        crate::protocol::set_library_root(settings.library_root.clone());
        *SETTINGS.write() = settings.clone();
    }

    let _claim = Claim::try_new(&lecture.delivery_id)
        .ok_or_else(|| anyhow::anyhow!("This lecture is already being started."))?;
    let root = settings.library_root.clone();
    let (id, dir) = match find_existing(root.clone(), lecture.delivery_id.clone()).await {
        Some(existing) => existing,
        None => {
            let info = Client::new(session.clone())
                .delivery_info(&lecture)
                .await
                .inspect_err(|e| {
                    if matches!(e, PanoptoError::NotAuthorized) {
                        // The saved session is for another host or has expired.
                        *SESSION.write() = None;
                    }
                })?;
            // The library may have gained this lecture while we waited for Panopto.
            match find_existing(root.clone(), lecture.delivery_id.clone()).await {
                Some(existing) => existing,
                None => {
                    let date = info
                        .date
                        .unwrap_or_else(|| chrono::Local::now().date_naive());
                    let meta = Meta {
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
                    };
                    let dir = tokio::task::spawn_blocking(move || -> anyhow::Result<PathBuf> {
                        let dir = free_dir(lecture_dir(&root, &meta.course, date, &meta.title));
                        std::fs::create_dir_all(&dir)?;
                        meta.save(&dir)?;
                        Ok(dir)
                    })
                    .await??;
                    (lecture.delivery_id.clone(), dir)
                }
            }
        }
    };
    launch(id.clone(), dir, settings, Some(session));
    Ok(id)
}

/// Continues a paused, failed or interrupted lecture from its next step.
pub fn resume_job(id: &str) {
    let id = id.to_string();
    dioxus::core::spawn_forever(async move {
        let settings = SETTINGS.peek().clone();
        let session = SESSION.peek().clone();
        if let Some((_, dir)) = find_existing(settings.library_root.clone(), id.clone()).await {
            launch(id, dir, settings, session);
        }
    });
}

/// Continues after a failure: the failed step goes back to `Pending` with all finished work
/// and caches kept. True when a job was launched.
pub async fn resume_failed(id: &str) -> bool {
    if is_live(id) {
        return false;
    }
    let settings = SETTINGS.peek().clone();
    let session = SESSION.peek().clone();
    let Some((_, dir)) = find_existing(settings.library_root.clone(), id.to_string()).await else {
        return false;
    };
    if is_live(id) {
        return false;
    }
    let reset_dir = dir.clone();
    match tokio::task::spawn_blocking(move || reset_failed(&reset_dir)).await {
        Ok(Ok(())) => {
            launch(id.to_string(), dir, settings, session);
            true
        }
        Ok(Err(e)) => {
            eprintln!("could not reset the lecture: {e}");
            false
        }
        Err(e) => {
            eprintln!("could not reset the lecture: {e}");
            false
        }
    }
}

/// Fire-and-forget [`resume_failed`].
pub fn try_again(id: &str) {
    let id = id.to_string();
    dioxus::core::spawn_forever(async move {
        resume_failed(&id).await;
    });
}

/// Re-runs the lecture from `step`, discarding that step's and later steps' results.
pub fn retry_from(id: &str, step: Step) {
    let id = id.to_string();
    dioxus::core::spawn_forever(async move {
        restart_from(&id, step).await;
    });
}

/// Like [`retry_from`] but resolves once the reset is done and the job launched. True when a
/// job was launched.
pub async fn restart_from(id: &str, step: Step) -> bool {
    if is_live(id) {
        return false;
    }
    let settings = SETTINGS.peek().clone();
    let session = SESSION.peek().clone();
    let Some((_, dir)) = find_existing(settings.library_root.clone(), id.to_string()).await else {
        return false;
    };
    // A job may have started while the library was being scanned.
    if is_live(id) {
        return false;
    }
    let reset_dir = dir.clone();
    match tokio::task::spawn_blocking(move || reset_from(&reset_dir, step)).await {
        Ok(Ok(())) => {
            launch(id.to_string(), dir, settings, session);
            true
        }
        Ok(Err(e)) => {
            eprintln!("could not reset the lecture: {e}");
            false
        }
        Err(e) => {
            eprintln!("could not reset the lecture: {e}");
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_claim_for_the_same_lecture_is_refused() {
        let mut set = BTreeSet::new();
        assert!(claim(&mut set, "a"));
        assert!(!claim(&mut set, "a"));
        assert!(claim(&mut set, "b"));
    }

    #[test]
    fn claim_is_released_on_drop() {
        let first = Claim::try_new("claim-drop-test").unwrap();
        assert!(Claim::try_new("claim-drop-test").is_none());
        drop(first);
        assert!(Claim::try_new("claim-drop-test").is_some());
    }

    #[test]
    fn free_dir_skips_directories_holding_another_lecture() {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().join("C").join("2026-11-03 T");
        assert_eq!(free_dir(base.clone()), base);
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(base.join(library::META), "{}").unwrap();
        assert_eq!(
            free_dir(base.clone()),
            root.path().join("C").join("2026-11-03 T (2)")
        );
    }
}
