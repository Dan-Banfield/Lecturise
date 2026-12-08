use std::collections::BTreeMap;
use std::time::Duration;

use dioxus::prelude::*;
use library::{Meta, Step, StepState};

use crate::pipeline::{self, JOBS, JobEvent, format_duration};
use crate::state::{ROUTE, Route, SETTINGS};

pub(super) fn step_label(step: Step) -> &'static str {
    match step {
        Step::Download => "Download audio",
        Step::Transcribe => "Transcribe speech",
        Step::Outline => "Plan the document",
        Step::Sections => "Write sections",
        Step::Coverage => "Check coverage",
        Step::Render => "Build the page",
    }
}

fn last_progress(events: &[JobEvent], step: Step) -> Option<f32> {
    events.iter().rev().find_map(|e| match e {
        JobEvent::Progress(s, f) if *s == step => Some(*f),
        _ => None,
    })
}

fn last_detail(events: &[JobEvent], step: Step) -> Option<&str> {
    events.iter().rev().find_map(|e| match e {
        JobEvent::Detail(s, d) if *s == step => Some(d.as_str()),
        _ => None,
    })
}

fn load_meta(root: std::path::PathBuf, id: String) -> Option<Meta> {
    library::list(&root)
        .into_iter()
        .find(|e| e.meta.id == id)
        .map(|e| e.meta)
}

/// Step states after replaying this job's events over the states saved on disk.
fn apply_events(
    mut steps: BTreeMap<Step, StepState>,
    events: &[JobEvent],
) -> BTreeMap<Step, StepState> {
    let reset_running = |steps: &mut BTreeMap<Step, StepState>, keep: Option<Step>| {
        for (s, st) in steps.iter_mut() {
            if Some(*s) != keep && matches!(st, StepState::Running) {
                *st = StepState::Pending;
            }
        }
    };
    for event in events {
        match event {
            JobEvent::StepStarted(s) => {
                steps.insert(*s, StepState::Running);
            }
            JobEvent::StepDone(s) => {
                steps.insert(*s, StepState::Done);
            }
            JobEvent::Failed(s, message) => {
                reset_running(&mut steps, None);
                steps.insert(
                    *s,
                    StepState::Failed {
                        message: message.clone(),
                    },
                );
            }
            JobEvent::Cancelled => reset_running(&mut steps, None),
            JobEvent::Progress(..) | JobEvent::Detail(..) | JobEvent::Finished => {}
        }
    }
    steps
}

/// True when the lecture has just become done while this screen was watching: the job was seen
/// running, or a run that started after the screen opened finished.
fn entered_done(all_done: bool, seen_live: bool, finished_this_view: bool) -> bool {
    all_done && (seen_live || finished_this_view)
}

#[component]
pub fn JobView(id: String) -> Element {
    // The saved metadata is read once per job run (off the UI thread); step states after that
    // come from replaying the job's events over it.
    let job_id = id.clone();
    let base = use_resource(move || {
        // Reload when a new job run replaces the handle, since resets change the saved states.
        let _run = JOBS.read().get(&job_id).map(|h| h.started);
        let root = SETTINGS.peek().library_root.clone();
        let job_id = job_id.clone();
        async move {
            tokio::task::spawn_blocking(move || load_meta(root, job_id))
                .await
                .ok()
                .flatten()
        }
    });

    let live = pipeline::is_live(&id);
    let mut tick = use_signal(|| 0u32);
    // Ticks (and so re-renders) only while the job runs; restarts when `live` changes.
    let tick_id = id.clone();
    use_resource(move || {
        let live = pipeline::is_live(&tick_id);
        async move {
            if live {
                loop {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                    tick += 1;
                }
            }
        }
    });

    let events: Vec<JobEvent> = JOBS
        .read()
        .get(&id)
        .map(|h| h.events.read().clone())
        .unwrap_or_default();
    let elapsed = if live {
        let _ = tick();
        JOBS.read()
            .get(&id)
            .map(|h| format_duration(h.started.elapsed().as_secs_f64()))
    } else {
        None
    };

    let loaded = base.read().clone();
    // Hooks must run on every render, so the route effect sits above the early returns.
    let steps = loaded
        .as_ref()
        .and_then(Option::as_ref)
        .map(|meta| apply_events(meta.steps.clone(), &events));
    let all_done = steps.as_ref().is_some_and(|s| {
        Step::ALL
            .into_iter()
            .all(|k| s.get(&k) == Some(&StepState::Done))
    });
    // Only a finish seen from this screen opens the document; a lecture that was already done
    // when the screen opened shows a button instead.
    let started_at_mount = use_hook(|| JOBS.peek().get(&id).map(|h| h.started));
    let mut seen_live = use_signal(|| false);
    use_effect(use_reactive!(|live| {
        if live {
            seen_live.set(true);
        }
    }));
    let current_run = JOBS.read().get(&id).map(|h| h.started);
    let finished_this_view =
        matches!(events.last(), Some(JobEvent::Finished)) && current_run != started_at_mount;
    let auto_open = entered_done(all_done, seen_live(), finished_this_view);
    let route_id = id.clone();
    use_effect(use_reactive!(|auto_open| {
        if auto_open {
            *ROUTE.write() = Route::Viewer(route_id.clone());
        }
    }));

    let Some(loaded) = loaded else {
        return rsx! { section { class: "screen", p { class: "muted", "Loading..." } } };
    };
    let (Some(meta), Some(steps)) = (loaded, steps) else {
        return rsx! {
            section { class: "screen",
                h1 { "Lecture" }
                div { class: "card empty", p { class: "muted", "This lecture is not in your library." } }
            }
        };
    };
    let state_of = |s: Step| steps.get(&s).cloned().unwrap_or(StepState::Pending);

    let failed = Step::ALL.into_iter().find_map(|s| match state_of(s) {
        StepState::Failed { message } => Some((s, message)),
        _ => None,
    });
    let can_resume = !live && failed.is_none() && !all_done;
    let paused =
        (can_resume && !events.is_empty()) || matches!(events.last(), Some(JobEvent::Cancelled));
    let sign_in_needed = failed
        .as_ref()
        .is_some_and(|(_, m)| m == pipeline::SIGN_IN_MESSAGE);

    let open_id = id.clone();
    let cancel_id = id.clone();
    let resume_id = id.clone();
    let retry_id = id.clone();
    let redo_id = id.clone();

    rsx! {
        section { class: "screen",
            h1 { "{meta.title}" }
            p { class: "muted", "{meta.course} · {meta.date}" }
            ol { class: "stepper", aria_label: "Progress",
                for step in Step::ALL {
                    {
                        let state = state_of(step);
                        let (class, icon, status) = match (&state, live) {
                            (StepState::Done, _) => ("done", "✓", "Done"),
                            (StepState::Running, true) => ("running", "●", "In progress"),
                            (StepState::Running, false) => ("paused", "◌", "Interrupted"),
                            (StepState::Failed { .. }, _) => ("failed", "✕", "Failed"),
                            (StepState::Pending, _) => ("pending", "○", "Waiting"),
                        };
                        let running = matches!(state, StepState::Running) && live;
                        let progress = if running { last_progress(&events, step) } else { None };
                        let detail = if running { last_detail(&events, step) } else { None };
                        rsx! {
                            li { key: "{step_label(step)}", class: "step {class}",
                                span { class: "step-icon", aria_hidden: "true", "{icon}" }
                                div { class: "step-body",
                                    span { class: "step-name", "{step_label(step)}" }
                                    span { class: "sr-only", " — {status}" }
                                    if let Some(d) = detail {
                                        small { class: "muted", "{d}" }
                                    }
                                    if let Some(f) = progress {
                                        progress { value: "{f}", max: "1" }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if let Some(e) = elapsed {
                p { class: "muted", "Elapsed {e}" }
            }
            if let Some((step, message)) = failed {
                div { class: "banner", role: "alert",
                    strong { "{step_label(step)} failed" }
                    p { "{message}" }
                }
                div { class: "actions",
                    if sign_in_needed { super::SignInButton {} }
                    button {
                        class: "primary",
                        r#type: "button",
                        onclick: move |_| pipeline::try_again(&retry_id),
                        "Try again"
                    }
                    button {
                        class: "secondary",
                        r#type: "button",
                        onclick: move |_| pipeline::retry_from(&redo_id, step),
                        "Redo this step"
                    }
                }
            }
            if all_done && !live {
                p { class: "muted", "Done" }
                div { class: "actions",
                    button {
                        class: "primary",
                        r#type: "button",
                        onclick: move |_| *ROUTE.write() = Route::Viewer(open_id.clone()),
                        "Done — open document"
                    }
                }
            }
            if live {
                div { class: "actions",
                    button {
                        class: "secondary",
                        r#type: "button",
                        onclick: move |_| pipeline::cancel_job(&cancel_id),
                        "Cancel"
                    }
                }
            }
            if can_resume {
                if paused {
                    p { class: "muted", "Paused" }
                }
                div { class: "actions",
                    button {
                        class: "primary",
                        r#type: "button",
                        onclick: move |_| pipeline::resume_job(&resume_id),
                        "Resume"
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_open_only_on_a_transition_seen_by_this_screen() {
        // Opened on an already-finished lecture: nothing was observed.
        assert!(!entered_done(true, false, false));
        // Job observed running, then done; or a newer run finished.
        assert!(entered_done(true, true, false));
        assert!(entered_done(true, false, true));
        // Never while steps remain.
        assert!(!entered_done(false, true, true));
    }

    #[test]
    fn events_replay_over_saved_states() {
        let saved = BTreeMap::from([
            (Step::Download, StepState::Done),
            (Step::Transcribe, StepState::Running),
        ]);
        let steps = apply_events(
            saved.clone(),
            &[
                JobEvent::StepStarted(Step::Transcribe),
                JobEvent::StepDone(Step::Transcribe),
                JobEvent::StepStarted(Step::Render),
                JobEvent::Failed(Step::Sections, "bad".into()),
            ],
        );
        assert_eq!(steps[&Step::Transcribe], StepState::Done);
        assert_eq!(steps[&Step::Render], StepState::Pending);
        assert!(matches!(steps[&Step::Sections], StepState::Failed { .. }));

        let paused = apply_events(saved, &[JobEvent::Cancelled]);
        assert_eq!(paused[&Step::Transcribe], StepState::Pending);
    }
}
