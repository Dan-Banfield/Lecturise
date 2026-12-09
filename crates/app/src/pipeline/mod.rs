//! Lecture processing: resumable jobs wiring download, transcription, generation and rendering.
//!
//! `job::run_job` is generic over [`deps::Deps`] so the step logic is testable without network,
//! models or the `claude` CLI; `deps::RealDeps` wires the library crates and `launch` owns the
//! Dioxus-facing registry of running jobs.

mod deps;
mod job;
mod launch;
mod throttle;

use library::Step;

pub use deps::model_spec;
pub use job::format_duration;
pub use launch::{
    JOBS, cancel_job, is_live, restart_from, resume_job, retry_from, start_job, try_again,
};

pub const MODEL_DOWNLOAD_DETAIL: &str = "Downloading speech model (one-time)";
pub const LOADING_DETAIL: &str = "Loading speech model…";
pub const TRANSCRIBING_DETAIL: &str = "Transcribing…";
pub const SIGN_IN_MESSAGE: &str = "Signed out of Recap — sign in again";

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

#[cfg(test)]
mod tests {
    use super::*;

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
