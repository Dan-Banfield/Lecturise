//! Screens. Each lives in its own file so later tasks extend it in place.

mod job;
mod library_view;
mod new_lecture;
mod settings_view;
mod sidebar;
mod viewer;

use dioxus::prelude::*;

use crate::deps::{DepStatus, check_deps};
use crate::state::{ROUTE, Route, SETTINGS};

#[component]
pub fn App() -> Element {
    let deps = use_resource(|| async {
        let settings = SETTINGS.peek().clone();
        tokio::task::spawn_blocking(move || check_deps(&settings))
            .await
            .unwrap_or_default()
    });
    let failed: Vec<DepStatus> = deps
        .read()
        .as_ref()
        .map(|all| all.iter().filter(|d| !d.ok).cloned().collect())
        .unwrap_or_default();

    rsx! {
        div { class: "app",
            sidebar::Sidebar {}
            main { class: "content",
                if !failed.is_empty() {
                    div { class: "banner", role: "alert",
                        strong { "Some tools are missing" }
                        ul {
                            for d in failed {
                                li { key: "{d.name}",
                                    code { "{d.name}" }
                                    " {d.fix}"
                                }
                            }
                        }
                    }
                }
                match ROUTE() {
                    Route::Library => rsx! { library_view::LibraryView {} },
                    Route::NewLecture => rsx! { new_lecture::NewLectureView {} },
                    Route::Job(id) => rsx! { job::JobView { id } },
                    Route::Viewer(id) => rsx! { viewer::ViewerView { id } },
                    Route::Settings => rsx! { settings_view::SettingsView {} },
                }
            }
        }
    }
}

/// Shared "Coming soon" panel for screens later tasks will fill in.
#[component]
pub fn ComingSoon(title: String, blurb: String) -> Element {
    rsx! {
        section { class: "screen",
            h1 { "{title}" }
            div { class: "card empty",
                p { class: "empty-title", "Coming soon" }
                p { class: "muted", "{blurb}" }
            }
        }
    }
}
