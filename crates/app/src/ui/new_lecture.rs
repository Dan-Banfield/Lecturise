use dioxus::prelude::*;
use panopto::parse_lecture_url;

use crate::pipeline::{model_spec, start_job};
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
    let model_mb = model_spec(&SETTINGS.read().whisper_model).size_bytes / 1_000_000;

    let start = move |_| {
        if busy() {
            return;
        }
        let Some(session) = SESSION.peek().clone() else {
            return;
        };
        error.set(None);
        busy.set(true);
        let link = url.peek().clone();
        spawn(async move {
            // The start runs outside this screen's scope, so leaving mid-start cannot drop a
            // half-created lecture; only the UI updates below go with the screen.
            let (tx, rx) = tokio::sync::oneshot::channel();
            dioxus::core::spawn_forever(async move {
                let _ = tx.send(start_job(&link, SETTINGS.peek().clone(), session).await);
            });
            let result = rx.await;
            busy.set(false);
            match result {
                Ok(Ok(id)) => *ROUTE.write() = Route::Job(id),
                Ok(Err(e)) => error.set(Some(e.to_string())),
                Err(_) => error.set(Some("Could not start the lecture.".into())),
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
                    "The first lecture downloads a one-time speech model ({model_mb} MB). Transcription runs on this computer."
                }
            }
        }
    }
}
