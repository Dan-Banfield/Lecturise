use std::path::PathBuf;

use dioxus::prelude::*;

use crate::settings::{LlmProvider, MODEL_DEFAULT, MODEL_TINY, MODEL_TURBO, Settings, ThemeMode};
use crate::state::{SETTINGS, SETTINGS_ERROR};

/// `Course=Level` per line, as edited in the textarea.
fn format_overrides(settings: &Settings) -> String {
    settings
        .background_per_course
        .iter()
        .map(|(course, level)| format!("{course}={level}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn parse_overrides(text: &str) -> std::collections::BTreeMap<String, String> {
    text.lines()
        .filter_map(|line| line.split_once('='))
        .map(|(c, l)| (c.trim().to_string(), l.trim().to_string()))
        .filter(|(c, l)| !c.is_empty() && !l.is_empty())
        .collect()
}

fn non_empty(s: &str) -> Option<String> {
    let t = s.trim();
    (!t.is_empty()).then(|| t.to_string())
}

#[component]
pub fn SettingsView() -> Element {
    let mut draft = use_signal(|| SETTINGS.peek().clone());
    let mut overrides = use_signal(|| format_overrides(&SETTINGS.peek()));
    let mut status = use_signal(|| None::<Result<String, String>>);

    let save = move |_| {
        let mut next = draft.peek().clone();
        next.background_per_course = parse_overrides(&overrides.peek());
        next.normalize();
        match next.save() {
            Ok(()) => {
                crate::protocol::set_library_root(next.library_root.clone());
                *SETTINGS.write() = next;
                *SETTINGS_ERROR.write() = None;
                status.set(Some(Ok("Settings saved.".into())));
            }
            Err(e) => status.set(Some(Err(e.to_string()))),
        }
    };

    let s = draft.read().clone();
    rsx! {
        section { class: "screen",
            h1 { "Settings" }
            form { class: "card form", onsubmit: move |e| e.prevent_default(),
                h2 { "Appearance" }
                label { class: "field",
                    span { "Theme" }
                    select {
                        value: "{s.theme.value()}",
                        onchange: move |e| draft.write().theme = ThemeMode::from_value(&e.value()),
                        option { value: "system", selected: s.theme == ThemeMode::System,
                            "System (follow my device)"
                        }
                        option { value: "light", selected: s.theme == ThemeMode::Light, "Light" }
                        option { value: "dark", selected: s.theme == ThemeMode::Dark, "Dark" }
                    }
                }

                h2 { "Panopto" }
                label { class: "field",
                    span { "Host" }
                    input {
                        r#type: "url",
                        value: "{s.host}",
                        oninput: move |e| draft.write().host = e.value(),
                    }
                    small { class: "muted", "Updated automatically when you paste a lecture link." }
                }

                h2 { "Library" }
                label { class: "field",
                    span { "Library folder" }
                    input {
                        value: "{s.library_root.display()}",
                        oninput: move |e| draft.write().library_root = PathBuf::from(e.value()),
                    }
                }
                label { class: "check",
                    input {
                        r#type: "checkbox",
                        checked: s.keep_audio,
                        onchange: move |e| draft.write().keep_audio = e.checked(),
                    }
                    span { "Keep the downloaded audio after transcription" }
                }

                h2 { "Transcription" }
                label { class: "field",
                    span { "Whisper model" }
                    select {
                        value: "{s.whisper_model}",
                        onchange: move |e| draft.write().whisper_model = e.value(),
                        option { value: MODEL_DEFAULT, selected: s.whisper_model == MODEL_DEFAULT,
                            "Small English (fast, recommended)"
                        }
                        option { value: MODEL_TURBO, selected: s.whisper_model == MODEL_TURBO,
                            "Large v3 turbo (most accurate, much slower)"
                        }
                        option { value: MODEL_TINY, selected: s.whisper_model == MODEL_TINY,
                            "Tiny (fastest, rough)"
                        }
                    }
                }
                label { class: "field",
                    span { "Spoken language" }
                    input {
                        placeholder: "Auto-detect (or a code such as en)",
                        value: "{s.language.clone().unwrap_or_default()}",
                        oninput: move |e| draft.write().language = non_empty(&e.value()),
                    }
                    small { "English-only models (Small English) always transcribe English." }
                }
                label { class: "check",
                    input {
                        r#type: "checkbox",
                        checked: s.doc_language_english,
                        onchange: move |e| draft.write().doc_language_english = e.checked(),
                    }
                    span { "Write study documents in English" }
                }

                h2 { "Study document" }
                label { class: "field",
                    span { "Default background level" }
                    input {
                        value: "{s.background_default}",
                        oninput: move |e| draft.write().background_default = e.value(),
                    }
                }
                label { class: "field",
                    span { "Per-course overrides" }
                    textarea {
                        rows: "4",
                        placeholder: "COMP2011=Third-year, strong on maths",
                        value: "{overrides}",
                        oninput: move |e| overrides.set(e.value()),
                    }
                    small { class: "muted", "One per line, as Course=Level." }
                }

                h2 { "Language model" }
                label { class: "field",
                    span { "Provider" }
                    select {
                        value: "{s.llm_provider.value()}",
                        onchange: move |e| {
                            draft.write().llm_provider = LlmProvider::from_value(&e.value());
                        },
                        option {
                            value: "claude",
                            selected: s.llm_provider == LlmProvider::Claude,
                            "Claude (Claude Code CLI)"
                        }
                        option {
                            value: "gemini",
                            selected: s.llm_provider == LlmProvider::Gemini,
                            "Gemini (Gemini CLI)"
                        }
                        option {
                            value: "antigravity",
                            selected: s.llm_provider == LlmProvider::Antigravity,
                            "Antigravity (agy CLI)"
                        }
                    }
                }
                match s.llm_provider {
                    LlmProvider::Claude => rsx! {
                        label { class: "field",
                            span { "Claude executable" }
                            input {
                                value: "{s.claude_bin.display()}",
                                oninput: move |e| draft.write().claude_bin = PathBuf::from(e.value()),
                            }
                        }
                        label { class: "field",
                            span { "Model" }
                            input {
                                placeholder: "Default model",
                                value: "{s.claude_model.clone().unwrap_or_default()}",
                                oninput: move |e| draft.write().claude_model = non_empty(&e.value()),
                            }
                        }
                    },
                    LlmProvider::Gemini => rsx! {
                        label { class: "field",
                            span { "Gemini executable" }
                            input {
                                value: "{s.gemini_bin.display()}",
                                oninput: move |e| draft.write().gemini_bin = PathBuf::from(e.value()),
                            }
                        }
                        label { class: "field",
                            span { "Model" }
                            input {
                                placeholder: "Default model (e.g. gemini-2.5-pro)",
                                value: "{s.gemini_model.clone().unwrap_or_default()}",
                                oninput: move |e| draft.write().gemini_model = non_empty(&e.value()),
                            }
                        }
                    },
                    LlmProvider::Antigravity => rsx! {
                        label { class: "field",
                            span { "Antigravity executable" }
                            input {
                                value: "{s.agy_bin.display()}",
                                oninput: move |e| draft.write().agy_bin = PathBuf::from(e.value()),
                            }
                        }
                        label { class: "field",
                            span { "Model" }
                            input {
                                placeholder: "Default model (e.g. gemini-4-hydrogen-high)",
                                value: "{s.agy_model.clone().unwrap_or_default()}",
                                oninput: move |e| draft.write().agy_model = non_empty(&e.value()),
                            }
                        }
                    },
                }

                div { class: "actions",
                    button { class: "primary", r#type: "button", onclick: save, "Save" }
                    match status() {
                        Some(Ok(msg)) => rsx! { span { class: "ok", role: "status", "{msg}" } },
                        Some(Err(msg)) => rsx! { span { class: "err", role: "alert", "{msg}" } },
                        None => rsx! {},
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overrides_roundtrip_and_skip_junk() {
        let parsed = parse_overrides("A=One\n bad line \nB = Two = three\n=x\nC=");
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed["A"], "One");
        assert_eq!(parsed["B"], "Two = three");
        let s = Settings {
            background_per_course: parsed,
            ..Settings::default()
        };
        assert_eq!(
            parse_overrides(&format_overrides(&s)),
            s.background_per_course
        );
    }
}
