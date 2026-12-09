use dioxus::prelude::*;

use crate::state::{ROUTE, Route};

#[component]
pub fn Sidebar() -> Element {
    let items = [
        ("Library", Route::Library),
        ("New lecture", Route::NewLecture),
        ("Settings", Route::Settings),
    ];
    rsx! {
        nav { class: "sidebar", aria_label: "Main",
            div { class: "brand", "Lecturise" }
            for (label, target) in items {
                {
                    let active = is_section(&ROUTE(), &target);
                    let class = if active { "nav-item active" } else { "nav-item" };
                    rsx! {
                        button {
                            key: "{label}",
                            class,
                            aria_current: if active { "page" },
                            onclick: move |_| *ROUTE.write() = target.clone(),
                            "{label}"
                        }
                    }
                }
            }
            div { class: "sidebar-footer", super::SignInButton {} }
        }
    }
}

/// A running job belongs under New lecture, the viewer under Library.
fn is_section(current: &Route, item: &Route) -> bool {
    match (current, item) {
        (Route::Viewer(_), Route::Library) | (Route::Job(_), Route::NewLecture) => true,
        _ => current == item,
    }
}
