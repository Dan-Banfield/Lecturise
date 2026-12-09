//! Screens. Each lives in its own file so later tasks extend it in place.

mod job_view;
mod library_view;
mod new_lecture;
mod settings_view;
mod sidebar;
mod signin;
mod viewer;

use dioxus::prelude::*;

use crate::auth;
use crate::deps::{DepStatus, check_deps};
use crate::settings::Settings;
use crate::state::{ROUTE, Route, SETTINGS, SETTINGS_ERROR};

pub use signin::SignInButton;

#[component]
pub fn App() -> Element {
    // Settings are loaded once; both signals derive from that single result.
    use_hook(|| {
        match Settings::load() {
            Ok(settings) => {
                crate::protocol::set_library_root(settings.library_root.clone());
                *SETTINGS.write() = settings;
            }
            Err(e) => {
                crate::protocol::set_library_root(SETTINGS.peek().library_root.clone());
                *SETTINGS_ERROR.write() = Some(e.to_string());
            }
        }
        spawn(auth::restore_session());
    });
    // Always an explicit `data-theme` (see `theme`), and the GTK window follows so native
    // controls and scrollbars match.
    use_effect(|| {
        let mode = SETTINGS.read().theme;
        let js = format!(
            "document.documentElement.setAttribute('data-theme', '{}');",
            crate::theme::effective(mode)
        );
        let _ = document::eval(&js);
        dioxus::desktop::window()
            .window
            .set_theme(Some(crate::theme::window_theme(mode)));
    });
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
                if let Some(err) = SETTINGS_ERROR() {
                    div { class: "banner", role: "alert",
                        strong { "Your settings file could not be read" }
                        p { "{err}" }
                        p { "Defaults are in use. Saving will replace the file." }
                    }
                }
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
                    Route::Job(id) => rsx! { job_view::JobView { key: "{id}", id } },
                    Route::Viewer(id) => rsx! { viewer::ViewerView { key: "{id}", id } },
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
