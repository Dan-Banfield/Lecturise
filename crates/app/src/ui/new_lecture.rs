use dioxus::prelude::*;
use panopto::{PanoptoError, parse_lecture_url};

use crate::pipeline::start_job;
use crate::state::{ROUTE, Route, SESSION, SETTINGS};

#[component]
pub fn NewLectureView() -> Element {
    let mut url = use_signal(String::new);
    let mut error = use_signal(|| None::<String>);
    let mut busy = use_signal(|| false);

    let text = url();
    let invalid = !text.trim().is_empty() && parse_lecture_url(&text).is_err();
    let valid = !text.trim().is_empty() && !invalid;
    let signed_in = SESSION.read().is_some();

    let start = move |_| {
        let Some(session) = SESSION.peek().clone() else {
            return;
        };
        error.set(None);
        busy.set(true);
        spawn(async move {
            let result = start_job(&url.peek(), SETTINGS.peek().clone(), session).await;
            busy.set(false);
            match result {
                Ok(id) => *ROUTE.write() = Route::Job(id),
                Err(e) => {
                    if matches!(
                        e.downcast_ref::<PanoptoError>(),
                        Some(PanoptoError::NotAuthorized)
                    ) {
                        // The saved session is for another host or has expired.
                        *SESSION.write() = None;
                    }
                    error.set(Some(e.to_string()));
                }
            }
        });
    };

    rsx! {
        section { class: "screen",
            h1 { "New lecture" }
            div { class: "card form",
                label { class: "field",
                    span { "Panopto lecture link" }
                    input {
                        r#type: "url",
                        placeholder: "https://.../Panopto/Pages/Viewer.aspx?id=...",
                        value: "{text}",
                        aria_invalid: invalid,
                        oninput: move |e| url.set(e.value()),
                    }
                }
                if invalid {
                    small { class: "err", role: "alert", "That does not look like a Panopto lecture link." }
                }
                if !signed_in {
                    p { class: "muted", "Sign in to Recap so Lecturise can download the lecture audio." }
                    super::SignInButton {}
                } else {
                    small { class: "muted", "Signed in to Recap." }
                }
                div { class: "actions",
                    button {
                        class: "primary",
                        r#type: "button",
                        disabled: !valid || !signed_in || busy(),
                        onclick: start,
                        if busy() { "Starting..." } else { "Start" }
                    }
                }
                if let Some(msg) = error() {
                    small { class: "err", role: "alert", "{msg}" }
                }
                small { class: "muted",
                    "The first lecture downloads a one-time speech model (574 MB). Transcription runs on this computer."
                }
            }
        }
    }
}
