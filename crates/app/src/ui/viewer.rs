//! The interactive study document: the rendered `lecture.html` in an iframe, a contents list,
//! and a bridge that saves widget progress and restores it on load.

use std::path::PathBuf;

use dioxus::prelude::*;
use library::{Meta, Step};
use serde_json::Value;

use crate::pipeline;
use crate::progress::{load_progress, merge_progress};
use crate::state::{ROUTE, Route, SETTINGS};

/// Registers a `message` listener on the app window that forwards the document's
/// `{lecturise: ...}` messages to Rust. The iframe is only rendered once it reports ready, so
/// no message can be missed. Replaces any listener left by an earlier viewer.
const BRIDGE_JS: &str = r#"
if (window.__lecturiseBridge) window.removeEventListener("message", window.__lecturiseBridge);
window.__lecturiseBridge = (e) => {
  const frame = document.getElementById("doc");
  const d = e.data;
  if (frame && e.source === frame.contentWindow && d && typeof d === "object" && d.lecturise) {
    dioxus.send(d);
  }
};
window.addEventListener("message", window.__lecturiseBridge);
dioxus.send({ bridge: "ready" });
"#;

#[derive(Clone, PartialEq)]
struct TocItem {
    id: String,
    text: String,
}

fn parse_toc(msg: &Value) -> Vec<TocItem> {
    let field = |item: &Value, key: &str| item.get(key).and_then(Value::as_str).map(String::from);
    msg.get("items")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|i| {
                    Some(TocItem {
                        id: field(i, "id")?,
                        text: field(i, "text")?,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Sends `message` (a JSON value) into the document iframe.
fn post_to_doc(message: &Value) {
    let js = format!(
        "const f = document.getElementById('doc'); if (f && f.contentWindow) f.contentWindow.postMessage({message}, '*');"
    );
    let _ = document::eval(&js);
}

fn open_folder(dir: PathBuf) -> Result<(), String> {
    let mut child = std::process::Command::new("xdg-open")
        .arg(dir)
        .spawn()
        .map_err(|e| format!("Could not open the folder: {e}"))?;
    // Reap the launcher without blocking the UI.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

#[component]
pub fn ViewerView(id: String) -> Element {
    let lookup_id = id.clone();
    let entry = use_resource(move || {
        let root = SETTINGS.peek().library_root.clone();
        let id = lookup_id.clone();
        async move {
            tokio::task::spawn_blocking(move || {
                library::list(&root).into_iter().find(|e| e.meta.id == id)
            })
            .await
            .ok()
            .flatten()
        }
    });
    let loaded = entry.read().clone();
    match loaded {
        None => rsx! { section { class: "screen", p { class: "muted", "Loading..." } } },
        Some(None) => rsx! {
            section { class: "screen",
                h1 { "Lecture" }
                div { class: "card empty", p { class: "muted", "This lecture is not in your library." } }
            }
        },
        Some(Some(e)) => rsx! { Document { id, dir: e.dir, meta: e.meta } },
    }
}

#[component]
fn Document(id: String, dir: PathBuf, meta: Meta) -> Element {
    let mut ready = use_signal(|| false);
    let mut toc = use_signal(Vec::<TocItem>::new);
    let mut show_transcript = use_signal(|| false);
    let mut confirm_regen = use_signal(|| false);
    let mut notice = use_signal(|| None::<String>);

    let bridge_dir = dir.clone();
    use_future(move || {
        let dir = bridge_dir.clone();
        async move {
            let mut eval = document::eval(BRIDGE_JS);
            while let Ok(msg) = eval.recv::<Value>().await {
                if msg.get("bridge").is_some() {
                    ready.set(true);
                    continue;
                }
                match msg.get("lecturise").and_then(Value::as_str) {
                    Some("progress") => {
                        let Some(widget) = msg.get("widget").and_then(Value::as_str) else {
                            continue;
                        };
                        let widget = widget.to_string();
                        let state = msg.get("state").cloned().unwrap_or(Value::Null);
                        let dir = dir.clone();
                        // Awaited in turn so saves land in the order they were sent.
                        match tokio::task::spawn_blocking(move || {
                            merge_progress(&dir, &widget, state)
                        })
                        .await
                        {
                            Ok(Ok(())) => {}
                            Ok(Err(e)) => eprintln!("could not save progress: {e}"),
                            Err(e) => eprintln!("could not save progress: {e}"),
                        }
                    }
                    Some("toc") => {
                        // The document has loaded: bring back the saved answers.
                        toc.set(parse_toc(&msg));
                        let dir = dir.clone();
                        let saved = tokio::task::spawn_blocking(move || load_progress(&dir))
                            .await
                            .unwrap_or_default();
                        if !saved.is_empty() {
                            post_to_doc(&serde_json::json!({
                                "lecturise": "restore",
                                "progress": saved,
                            }));
                        }
                    }
                    _ => {}
                }
            }
        }
    });

    let transcript_dir = dir.clone();
    let transcript = use_resource(move || {
        let dir = transcript_dir.clone();
        let wanted = show_transcript();
        async move {
            if !wanted {
                return None;
            }
            let text = tokio::task::spawn_blocking(move || {
                std::fs::read_to_string(dir.join(library::TRANSCRIPT_TXT))
            })
            .await;
            Some(match text {
                Ok(Ok(t)) => Ok(t),
                Ok(Err(e)) => Err(e.to_string()),
                Err(e) => Err(e.to_string()),
            })
        }
    });

    let src = format!("lecturise://lecture/{id}/{}", library::HTML);
    let folder_dir = dir.clone();
    let regen_id = id.clone();
    let items = toc();

    rsx! {
        section { class: "viewer",
            header { class: "viewer-bar",
                button {
                    class: "linkish",
                    r#type: "button",
                    onclick: move |_| *ROUTE.write() = Route::Library,
                    "← Library"
                }
                div { class: "viewer-title",
                    strong { "{meta.title}" }
                    small { class: "muted", "{meta.course} · {meta.date}" }
                }
                div { class: "viewer-actions",
                    button {
                        class: "secondary",
                        r#type: "button",
                        aria_pressed: "{show_transcript()}",
                        onclick: move |_| show_transcript.toggle(),
                        if show_transcript() { "Hide transcript" } else { "Show transcript" }
                    }
                    button {
                        class: "secondary",
                        r#type: "button",
                        onclick: move |_| {
                            notice.set(open_folder(folder_dir.clone()).err());
                        },
                        "Open folder"
                    }
                    if confirm_regen() {
                        span { class: "muted", "Replace this document?" }
                        button {
                            class: "primary",
                            r#type: "button",
                            onclick: {
                                let regen_id = regen_id.clone();
                                move |_| {
                                    pipeline::retry_from(&regen_id, Step::Outline);
                                    *ROUTE.write() = Route::Job(regen_id.clone());
                                }
                            },
                            "Regenerate"
                        }
                        button {
                            class: "secondary",
                            r#type: "button",
                            onclick: move |_| confirm_regen.set(false),
                            "Keep it"
                        }
                    } else {
                        button {
                            class: "secondary",
                            r#type: "button",
                            onclick: move |_| confirm_regen.set(true),
                            "Regenerate"
                        }
                    }
                }
            }
            if let Some(message) = notice() {
                div { class: "banner", role: "alert", "{message}" }
            }
            div { class: "viewer-body",
                if !items.is_empty() {
                    nav { class: "toc", aria_label: "Contents",
                        h2 { "Contents" }
                        for item in items {
                            button {
                                key: "{item.id}",
                                class: "toc-item",
                                r#type: "button",
                                onclick: {
                                    let target = item.id.clone();
                                    move |_| {
                                        post_to_doc(&serde_json::json!({
                                            "lecturise": "scroll",
                                            "id": target,
                                        }));
                                    }
                                },
                                "{item.text}"
                            }
                        }
                    }
                }
                if ready() {
                    iframe { id: "doc", class: "doc-frame", title: "{meta.title}", src }
                }
                if show_transcript() {
                    aside { class: "transcript", aria_label: "Transcript",
                        h2 { "Transcript" }
                        match transcript.read().as_ref() {
                            Some(Some(Ok(text))) => rsx! { pre { "{text}" } },
                            Some(Some(Err(e))) => rsx! { p { class: "muted", "No transcript available ({e})." } },
                            _ => rsx! { p { class: "muted", "Loading..." } },
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn toc_items_are_read_and_malformed_ones_skipped() {
        let msg = json!({"lecturise": "toc", "items": [
            {"id": "a", "text": "Intro"},
            {"id": "b"},
            {"id": "c", "text": "End"},
        ]});
        let items = parse_toc(&msg);
        assert_eq!(items.len(), 2);
        assert_eq!(items[1].id, "c");
        assert!(parse_toc(&json!({"lecturise": "toc"})).is_empty());
    }
}
