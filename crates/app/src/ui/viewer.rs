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
let seenFrame = false;
window.__lecturiseBridge = (e) => {
  const frame = document.getElementById("doc");
  if (frame) seenFrame = true;
  else if (seenFrame) {
    window.removeEventListener("message", window.__lecturiseBridge);
    return;
  }
  const d = e.data;
  if (frame && e.source === frame.contentWindow && d && typeof d === "object" && d.lecturise) {
    dioxus.send(d);
  }
};
window.addEventListener("message", window.__lecturiseBridge);
dioxus.send("ready");
"#;

#[derive(Clone, PartialEq)]
struct TocItem {
    id: String,
    text: String,
}

const MAX_WIDGET_KEY: usize = 64;
const MAX_STATE_BYTES: usize = 64 * 1024;

/// A progress message worth saving: for this lecture, with a sane key and a bounded state.
fn parse_progress(msg: &Value, lecture: &str) -> Option<(String, Value)> {
    if msg.get("lecture")?.as_str()? != lecture {
        return None;
    }
    let widget = msg.get("widget")?.as_str()?;
    if widget.is_empty() || widget.chars().count() > MAX_WIDGET_KEY {
        return None;
    }
    let state = msg.get("state")?.clone();
    if serde_json::to_vec(&state).ok()?.len() > MAX_STATE_BYTES {
        return None;
    }
    Some((widget.to_string(), state))
}

/// Percent-encodes everything but unreserved characters, for use in a URL path segment.
fn encode_segment(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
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
    let mut regenerating = use_signal(|| false);

    let bridge_dir = dir.clone();
    let bridge_lecture = meta.id.clone();
    use_future(move || {
        let dir = bridge_dir.clone();
        let lecture_id = bridge_lecture.clone();
        async move {
            let mut eval = document::eval(BRIDGE_JS);
            // The first message is our own script's handshake; the document is not rendered
            // until then, so nothing it sends can pose as one.
            if eval.recv::<Value>().await.is_err() {
                return;
            }
            ready.set(true);
            while let Ok(msg) = eval.recv::<Value>().await {
                match msg.get("lecturise").and_then(Value::as_str) {
                    Some("progress") => {
                        let Some((widget, state)) = parse_progress(&msg, &lecture_id) else {
                            continue;
                        };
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

    // The theme is applied when the page is served, so documents generated before theming
    // existed follow it too; changing it in Settings reloads the page (answers are restored).
    let src = format!(
        "lecturise://lecture/{}/{}?theme={}",
        encode_segment(&id),
        library::HTML,
        crate::theme::effective(SETTINGS.read().theme)
    );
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
                            disabled: regenerating(),
                            onclick: {
                                let regen_id = regen_id.clone();
                                move |_| {
                                    let id = regen_id.clone();
                                    spawn(async move {
                                        regenerating.set(true);
                                        // The reset and launch finish before the job screen
                                        // opens, so it never sees the old finished state.
                                        let (tx, rx) = tokio::sync::oneshot::channel();
                                        let run_id = id.clone();
                                        dioxus::core::spawn_forever(async move {
                                            let launched =
                                                pipeline::restart_from(&run_id, Step::Outline).await;
                                            let _ = tx.send(launched);
                                        });
                                        let launched = rx.await.unwrap_or(false);
                                        regenerating.set(false);
                                        if !launched {
                                            notice.set(Some("Could not start regenerating this lecture.".into()));
                                        } else if *ROUTE.peek() == Route::Viewer(id.clone()) {
                                            *ROUTE.write() = Route::Job(id);
                                        }
                                    });
                                }
                            },
                            if regenerating() { "Regenerating..." } else { "Regenerate" }
                        }
                        button {
                            class: "secondary",
                            r#type: "button",
                            disabled: regenerating(),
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
    fn progress_messages_are_validated() {
        let ok =
            json!({"lecturise": "progress", "lecture": "L", "widget": "q1", "state": {"a": 1}});
        assert_eq!(
            parse_progress(&ok, "L"),
            Some(("q1".into(), json!({"a": 1})))
        );
        assert_eq!(parse_progress(&ok, "other"), None);
        let long = "w".repeat(65);
        assert_eq!(
            parse_progress(&json!({"lecture": "L", "widget": long, "state": 1}), "L"),
            None
        );
        let big = "x".repeat(MAX_STATE_BYTES + 1);
        assert_eq!(
            parse_progress(&json!({"lecture": "L", "widget": "q", "state": big}), "L"),
            None
        );
    }

    #[test]
    fn ids_are_percent_encoded_for_the_url() {
        assert_eq!(encode_segment("abc-1_2.x"), "abc-1_2.x");
        assert_eq!(encode_segment("a/b ../é"), "a%2Fb%20..%2F%C3%A9");
    }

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
