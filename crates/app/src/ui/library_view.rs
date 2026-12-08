//! The library: saved lectures grouped by course, with search and per-lecture status.

use std::collections::BTreeMap;

use dioxus::prelude::*;
use library::{LectureEntry, LectureStatus};

use super::job_view::step_label;
use crate::pipeline::{self, JOBS, JobEvent, format_duration};
use crate::state::{ROUTE, Route, SETTINGS};

/// Entries whose title or course contains `query` (case-insensitive); all when it is blank.
pub fn filter_entries<'a>(entries: &'a [LectureEntry], query: &str) -> Vec<&'a LectureEntry> {
    let query = query.trim().to_lowercase();
    entries
        .iter()
        .filter(|e| {
            query.is_empty()
                || e.meta.title.to_lowercase().contains(&query)
                || e.meta.course.to_lowercase().contains(&query)
        })
        .collect()
}

/// Events after which a lecture's saved status differs.
fn changes_status(event: &JobEvent) -> bool {
    !matches!(event, JobEvent::Progress(..) | JobEvent::Detail(..))
}

/// Groups by course (alphabetical), keeping each course's entries in their given order.
fn group_by_course<'a>(entries: &[&'a LectureEntry]) -> BTreeMap<&'a str, Vec<&'a LectureEntry>> {
    let mut groups: BTreeMap<&str, Vec<&LectureEntry>> = BTreeMap::new();
    for e in entries {
        groups.entry(e.meta.course.as_str()).or_default().push(e);
    }
    groups
}

/// Badge class and text. A lecture whose job is running in this app is in progress even though
/// the saved metadata says its step is running.
fn badge(status: LectureStatus, live: bool) -> (&'static str, String) {
    match status {
        LectureStatus::Ready => ("ready", "Ready".to_string()),
        LectureStatus::Failed(s) => ("failed", format!("Failed ({})", step_label(s))),
        LectureStatus::InProgress(s) if live => {
            ("progress", format!("In progress ({})", step_label(s)))
        }
        LectureStatus::InProgress(s) => ("interrupted", format!("Paused ({})", step_label(s))),
        LectureStatus::Interrupted(s) if live => {
            ("progress", format!("In progress ({})", step_label(s)))
        }
        LectureStatus::Interrupted(_) => ("interrupted", "Interrupted".to_string()),
    }
}

#[component]
pub fn LibraryView() -> Element {
    // Rescan when a job changes a step's outcome; the memo only changes then, so progress
    // ticks never reach the resource.
    let revision = use_memo(|| -> usize {
        JOBS.read()
            .values()
            .map(|h| h.events.read().iter().filter(|e| changes_status(e)).count())
            .sum()
    });
    let entries = use_resource(move || {
        let root = SETTINGS().library_root;
        let _revision = revision();
        async move {
            tokio::task::spawn_blocking(move || library::list(&root))
                .await
                .unwrap_or_default()
        }
    });
    let mut query = use_signal(String::new);

    let loaded = entries.read().clone();
    let Some(all) = loaded else {
        return rsx! { section { class: "screen wide", h1 { "Library" } p { class: "muted", "Loading..." } } };
    };
    if all.is_empty() {
        return rsx! {
            section { class: "screen wide",
                h1 { "Library" }
                div { class: "card empty",
                    p { class: "empty-title", "No lectures yet" }
                    p { class: "muted", "Paste a Panopto link and Lecturise will turn the recording into a study document." }
                    div { class: "actions center",
                        button {
                            class: "primary",
                            r#type: "button",
                            onclick: move |_| *ROUTE.write() = Route::NewLecture,
                            "Add your first lecture"
                        }
                    }
                }
            }
        };
    }

    let matching = filter_entries(&all, &query());
    let groups = group_by_course(&matching);

    rsx! {
        section { class: "screen wide",
            div { class: "library-head",
                h1 { "Library" }
                input {
                    r#type: "search",
                    class: "search",
                    placeholder: "Search lectures",
                    aria_label: "Search lectures",
                    value: "{query}",
                    oninput: move |e| query.set(e.value()),
                }
            }
            if matching.is_empty() {
                div { class: "card empty", p { class: "muted", "No lectures match your search." } }
            }
            for (course, lectures) in groups {
                div { key: "{course}", class: "course",
                    h2 { "{course}" }
                    div { class: "lecture-list",
                        for e in lectures {
                            LectureCard { key: "{e.meta.id}", entry: e.clone() }
                        }
                    }
                }
            }
        }
    }
}

/// A running job keeps its progress screen; otherwise a finished document opens in the viewer.
fn open_viewer(status: LectureStatus, live: bool, html_exists: bool) -> bool {
    !live && (status == LectureStatus::Ready || html_exists)
}

#[component]
fn LectureCard(entry: LectureEntry) -> Element {
    let meta = &entry.meta;
    let id = meta.id.clone();
    let live = pipeline::is_live(&id);
    let status = meta.status();
    let (class, text) = badge(status, live);
    // A finished document stays openable even if a later regenerate failed or paused.
    let ready = open_viewer(status, live, entry.dir.join(library::HTML).exists());
    let failed = matches!(status, LectureStatus::Failed(_));
    let can_resume = !live && meta.next_step().is_some();
    let duration = format_duration(meta.duration_secs);
    let date = meta.date.format("%-d %b %Y").to_string();

    let open_id = id.clone();
    let resume_id = id.clone();
    rsx! {
        article { class: "lecture-card",
            div { class: "lecture-main",
                button {
                    class: "lecture-open",
                    r#type: "button",
                    onclick: move |_| {
                        *ROUTE.write() = if ready {
                            Route::Viewer(open_id.clone())
                        } else {
                            Route::Job(open_id.clone())
                        };
                    },
                    "{meta.title}"
                }
                small { class: "muted", "{date} · {duration}" }
            }
            span { class: "badge {class}", "{text}" }
            if can_resume {
                button {
                    class: "secondary lecture-resume",
                    r#type: "button",
                    onclick: move |_| {
                        if failed {
                            pipeline::try_again(&resume_id);
                        } else {
                            pipeline::resume_job(&resume_id);
                        }
                        *ROUTE.write() = Route::Job(resume_id.clone());
                    },
                    if failed { "Try again" } else { "Resume" }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use library::{Meta, Step};

    fn entry(course: &str, title: &str) -> LectureEntry {
        LectureEntry {
            dir: format!("/x/{title}").into(),
            meta: Meta {
                id: title.into(),
                source_url: String::new(),
                host: String::new(),
                title: title.into(),
                course: course.into(),
                date: chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
                duration_secs: 60.0,
                language: None,
                whisper_model: None,
                steps: Default::default(),
                created_at: chrono::DateTime::from_timestamp(0, 0).unwrap(),
            },
        }
    }

    #[test]
    fn search_filter_matches_course_and_title() {
        let all = vec![
            entry("Algorithms", "Sorting"),
            entry("Databases", "Joins"),
            entry("Databases", "Algorithmic joins"),
        ];
        let titles = |q: &str| -> Vec<String> {
            filter_entries(&all, q)
                .iter()
                .map(|e| e.meta.title.clone())
                .collect()
        };
        assert_eq!(titles("").len(), 3);
        assert_eq!(titles("  ").len(), 3);
        assert_eq!(titles("sort"), ["Sorting"]);
        assert_eq!(titles("DATABASES"), ["Joins", "Algorithmic joins"]);
        assert_eq!(titles("algorithm"), ["Sorting", "Algorithmic joins"]);
        assert!(titles("zzz").is_empty());
    }

    #[test]
    fn paused_lecture_without_a_live_job_says_paused() {
        let s = LectureStatus::InProgress(Step::Sections);
        assert!(badge(s, false).1.starts_with("Paused"));
        assert!(badge(s, true).1.starts_with("In progress"));
    }

    #[test]
    fn live_job_routes_to_progress_not_viewer() {
        let s = LectureStatus::InProgress(Step::Sections);
        assert!(!open_viewer(s, true, true));
        assert!(open_viewer(s, false, true));
        assert!(!open_viewer(s, false, false));
        assert!(!open_viewer(LectureStatus::Ready, true, true));
    }
}
