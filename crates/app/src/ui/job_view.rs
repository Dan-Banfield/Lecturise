use std::time::Duration;

use dioxus::prelude::*;
use library::{Meta, Step, StepState};

use crate::pipeline::{self, JOBS, JobEvent, format_duration};
use crate::state::{ROUTE, Route, SETTINGS};

fn step_label(step: Step) -> &'static str {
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

fn load_meta(id: &str) -> Option<Meta> {
    let root = SETTINGS.peek().library_root.clone();
    library::list(&root)
        .into_iter()
        .find(|e| e.meta.id == id)
        .map(|e| e.meta)
}

#[component]
pub fn JobView(id: String) -> Element {
    // Re-read the metadata whenever this job emits an event (it is saved before each one).
    let job_id = id.clone();
    let meta = use_memo(use_reactive!(|job_id| {
        let _events = JOBS.read().get(&job_id).map(|h| h.events.read().len());
        load_meta(&job_id)
    }));
    let mut tick = use_signal(|| 0u32);
    use_future(move || async move {
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            tick += 1;
        }
    });

    let route_id = id.clone();
    use_effect(move || {
        if meta().is_some_and(|m| m.next_step().is_none()) {
            *ROUTE.write() = Route::Viewer(route_id.clone());
        }
    });

    let live = pipeline::is_live(&id);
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

    let Some(meta) = meta() else {
        return rsx! {
            section { class: "screen",
                h1 { "Lecture" }
                div { class: "card empty", p { class: "muted", "This lecture is not in your library." } }
            }
        };
    };
    let state_of = |s: Step| meta.steps.get(&s).cloned().unwrap_or(StepState::Pending);
    let failed = Step::ALL.into_iter().find_map(|s| match state_of(s) {
        StepState::Failed { message } => Some((s, message)),
        _ => None,
    });
    let can_resume = !live && failed.is_none() && meta.next_step().is_some();
    let paused =
        can_resume && !events.is_empty() || matches!(events.last(), Some(JobEvent::Cancelled));
    let sign_in_needed = failed.as_ref().is_some_and(|(_, m)| m.contains("sign in"));

    let cancel_id = id.clone();
    let resume_id = id.clone();
    let retry_id = id.clone();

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
                        onclick: move |_| pipeline::retry_from(&retry_id, step),
                        "Retry from here"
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
