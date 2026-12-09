//! App stylesheet, injected into the webview head at launch, and theme resolution.
//!
//! WebKitGTK does not follow the desktop's dark-mode setting (the freedesktop portal or
//! GNOME's `color-scheme`), so `prefers-color-scheme` cannot be trusted. The system choice is
//! read here instead and the page always gets an explicit `data-theme`.

use std::sync::OnceLock;

use crate::settings::ThemeMode;

/// The theme actually shown: `"dark"` or `"light"`.
pub fn effective(mode: ThemeMode) -> &'static str {
    match mode {
        ThemeMode::Dark => "dark",
        ThemeMode::Light => "light",
        ThemeMode::System if system_prefers_dark() => "dark",
        ThemeMode::System => "light",
    }
}

pub fn window_theme(mode: ThemeMode) -> tao::window::Theme {
    match effective(mode) {
        "dark" => tao::window::Theme::Dark,
        _ => tao::window::Theme::Light,
    }
}

/// Read once at startup; later desktop changes take effect on the next launch.
fn system_prefers_dark() -> bool {
    static DARK: OnceLock<bool> = OnceLock::new();
    *DARK.get_or_init(detect_dark)
}

#[cfg(target_os = "linux")]
fn detect_dark() -> bool {
    match portal_color_scheme() {
        Some(1) => true,
        Some(2) => false,
        _ => gnome_prefers_dark().unwrap_or(false),
    }
}

#[cfg(not(target_os = "linux"))]
fn detect_dark() -> bool {
    false
}

/// `org.freedesktop.appearance color-scheme`: 0 no preference, 1 dark, 2 light.
#[cfg(target_os = "linux")]
fn portal_color_scheme() -> Option<u32> {
    use gio::glib::{Variant, VariantTy, prelude::*};
    let conn = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).ok()?;
    let args = ("org.freedesktop.appearance", "color-scheme").to_variant();
    // `ReadOne` is portal v2; older portals only have `Read`, which wraps the value once more.
    let reply = ["ReadOne", "Read"].into_iter().find_map(|method| {
        conn.call_sync(
            Some("org.freedesktop.portal.Desktop"),
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.portal.Settings",
            method,
            Some(&args),
            Some(VariantTy::new("(v)").ok()?),
            gio::DBusCallFlags::NONE,
            1000,
            gio::Cancellable::NONE,
        )
        .ok()
    })?;
    let mut value: Variant = reply.child_value(0);
    while let Some(inner) = value.as_variant() {
        value = inner;
    }
    value.get::<u32>()
}

/// GNOME's `color-scheme`, else a GTK theme whose name says dark.
#[cfg(target_os = "linux")]
fn gnome_prefers_dark() -> Option<bool> {
    use gio::prelude::*;
    const SCHEMA: &str = "org.gnome.desktop.interface";
    let schema = gio::SettingsSchemaSource::default()?.lookup(SCHEMA, true)?;
    let settings = gio::Settings::new(SCHEMA);
    if schema.has_key("color-scheme") {
        match settings.string("color-scheme").as_str() {
            "prefer-dark" => return Some(true),
            "prefer-light" => return Some(false),
            _ => {}
        }
    }
    schema
        .has_key("gtk-theme")
        .then(|| settings.string("gtk-theme").to_lowercase().contains("dark"))
}

pub const APP_CSS: &str = r#"
:root {
  color-scheme: light dark;
  --accent: #5b6cff;
  --accent-hover: #4a5af0;
  --on-accent: #ffffff;
  --bg: #f6f7f9;
  --surface: #ffffff;
  --sidebar: #eceef2;
  --border: #e1e4ea;
  --text: #1c1f26;
  --muted: #6a7080;
  --hover: rgba(91, 108, 255, 0.08);
  --active: rgba(91, 108, 255, 0.14);
  --warn-bg: #fff6e5;
  --warn-border: #f0d9a8;
  --warn-text: #6b4a00;
  --ok: #1d7a46;
  --err: #b3261e;
  --s1: 8px; --s2: 16px; --s3: 24px; --s4: 32px; --s5: 40px;
  --radius: 10px;
}
@media (prefers-color-scheme: dark) {
  :root:not([data-theme="light"]) {
    --accent: #7c89ff;
    --accent-hover: #939eff;
    --on-accent: #101322;
    --bg: #15171c;
    --surface: #1d2027;
    --sidebar: #181a20;
    --border: #2b2f39;
    --text: #e6e8ee;
    --muted: #9399a8;
    --hover: rgba(124, 137, 255, 0.10);
    --active: rgba(124, 137, 255, 0.18);
    --warn-bg: #2b2415;
    --warn-border: #5a4a22;
    --warn-text: #f0d9a8;
    --ok: #5fcf8b;
    --err: #ff8a80;
    color-scheme: dark;
  }
}
:root[data-theme="dark"] {
  --accent: #7c89ff;
  --accent-hover: #939eff;
  --on-accent: #101322;
  --bg: #15171c;
  --surface: #1d2027;
  --sidebar: #181a20;
  --border: #2b2f39;
  --text: #e6e8ee;
  --muted: #9399a8;
  --hover: rgba(124, 137, 255, 0.10);
  --active: rgba(124, 137, 255, 0.18);
  --warn-bg: #2b2415;
  --warn-border: #5a4a22;
  --warn-text: #f0d9a8;
  --ok: #5fcf8b;
  --err: #ff8a80;
  color-scheme: dark;
}
:root[data-theme="light"] { color-scheme: light; }
* { box-sizing: border-box; }
html, body { margin: 0; height: 100%; }
body {
  background: var(--bg);
  color: var(--text);
  font: 15px/1.5 system-ui, -apple-system, "Segoe UI", Roboto, "Noto Sans", sans-serif;
  -webkit-font-smoothing: antialiased;
}
#main { height: 100%; }
.app { display: flex; height: 100vh; }

.sidebar {
  width: 220px; flex: none;
  background: var(--sidebar);
  border-right: 1px solid var(--border);
  padding: var(--s3) var(--s2);
  display: flex; flex-direction: column; gap: 4px;
}
.brand { font-weight: 650; font-size: 17px; letter-spacing: -0.01em; padding: 0 var(--s1) var(--s2); }
.nav-item {
  all: unset; box-sizing: border-box; cursor: pointer;
  padding: var(--s1) 12px; border-radius: 8px; color: var(--muted);
  transition: background 120ms, color 120ms;
}
.nav-item:hover { background: var(--hover); color: var(--text); }
.nav-item.active { background: var(--active); color: var(--text); font-weight: 600; }

.sidebar-footer { margin-top: auto; padding: var(--s2) var(--s1) 0; }
.signin { display: flex; flex-direction: column; align-items: flex-start; gap: 6px; }
.signin-state { font-size: 13px; }
button.linkish {
  all: unset; cursor: pointer; font-size: 13px; color: var(--muted); text-decoration: underline;
}
button.linkish:hover { color: var(--text); }
button.primary:disabled { opacity: 0.6; cursor: default; }

.content { flex: 1; min-width: 0; overflow-y: auto; padding: var(--s4) var(--s5); }
.screen { max-width: 760px; margin: 0 auto; }
h1 { font-size: 24px; letter-spacing: -0.015em; margin: 0 0 var(--s3); }
h2 { font-size: 13px; text-transform: uppercase; letter-spacing: 0.06em; color: var(--muted); margin: var(--s3) 0 var(--s1); font-weight: 600; }
h2:first-child { margin-top: 0; }
.muted { color: var(--muted); }
small.muted { font-size: 13px; }

.card {
  background: var(--surface); border: 1px solid var(--border);
  border-radius: var(--radius); padding: var(--s3);
}
.empty { text-align: center; padding: var(--s5) var(--s3); }
.empty-title { font-size: 17px; font-weight: 600; margin: 0 0 4px; }
.empty p { margin: 0; }

.banner {
  max-width: 760px; margin: 0 auto var(--s3);
  background: var(--warn-bg); border: 1px solid var(--warn-border); color: var(--warn-text);
  border-radius: var(--radius); padding: var(--s2) var(--s3);
}
.banner ul { margin: var(--s1) 0 0; padding-left: 20px; }
.banner p { margin: 4px 0 0; }
.banner code { font-weight: 600; }

.form { display: flex; flex-direction: column; gap: var(--s2); }
.field { display: flex; flex-direction: column; gap: 6px; }
.field > span { font-weight: 550; }
input:not([type=checkbox]), select, textarea {
  font: inherit; color: var(--text); background: var(--bg);
  border: 1px solid var(--border); border-radius: 8px; padding: 8px 12px; width: 100%;
}
textarea { resize: vertical; }
.check { display: flex; align-items: center; gap: 12px; cursor: pointer; }
.check input { width: 16px; height: 16px; accent-color: var(--accent); margin: 0; }

button.primary {
  font: inherit; font-weight: 600; cursor: pointer; border: 0; border-radius: 8px;
  padding: 8px var(--s3); background: var(--accent); color: var(--on-accent);
  transition: background 120ms;
}
button.primary:hover { background: var(--accent-hover); }
.actions { display: flex; align-items: center; gap: var(--s2); margin-top: var(--s1); }
.ok { color: var(--ok); }
.err { color: var(--err); }

button.secondary {
  font: inherit; cursor: pointer; border: 1px solid var(--border); border-radius: 8px;
  padding: 8px var(--s3); background: var(--surface); color: var(--text);
}
button.secondary:hover { background: var(--hover); }
.sr-only { position: absolute; width: 1px; height: 1px; overflow: hidden; clip: rect(0 0 0 0); white-space: nowrap; }

.stepper { list-style: none; margin: var(--s3) 0; padding: 0; display: flex; flex-direction: column; gap: var(--s2); }
.step { display: flex; gap: 12px; align-items: flex-start; color: var(--muted); }
.step-icon {
  flex: none; width: 24px; height: 24px; border-radius: 50%; border: 1px solid var(--border);
  display: grid; place-items: center; font-size: 13px; background: var(--surface);
}
.step-body { display: flex; flex-direction: column; gap: 4px; flex: 1; min-width: 0; padding-top: 2px; }
.step-name { font-weight: 550; }
.step.running, .step.done { color: var(--text); }
.step.running .step-icon { border-color: var(--accent); color: var(--accent); }
.step.done .step-icon { color: var(--ok); border-color: var(--ok); }
.step.failed { color: var(--text); }
.step.failed .step-icon { color: var(--err); border-color: var(--err); }
progress { width: 100%; height: 8px; accent-color: var(--accent); }

.screen.wide { max-width: 880px; }
.library-head { display: flex; align-items: center; justify-content: space-between; gap: var(--s2); margin-bottom: var(--s3); }
.library-head h1 { margin: 0; }
.search { max-width: 260px; }
.course { margin-bottom: var(--s3); }
.lecture-list { display: flex; flex-direction: column; gap: var(--s1); }
.lecture-card {
  position: relative; display: flex; align-items: center; gap: var(--s2);
  background: var(--surface); border: 1px solid var(--border); border-radius: var(--radius);
  padding: 14px var(--s2) 14px var(--s3);
  transition: border-color 120ms, background 120ms;
}
.lecture-card:hover { border-color: var(--accent); }
.lecture-main { flex: 1; min-width: 0; display: flex; flex-direction: column; gap: 2px; }
.lecture-open {
  all: unset; cursor: pointer; font-weight: 600; font-size: 16px;
  white-space: nowrap; overflow: hidden; text-overflow: ellipsis;
}
.lecture-open::after { content: ""; position: absolute; inset: 0; border-radius: var(--radius); }
.lecture-open:focus-visible { outline: none; }
.lecture-open:focus-visible::after { outline: 2px solid var(--accent); outline-offset: 2px; }
.lecture-resume { position: relative; z-index: 1; padding: 6px var(--s2); }
.badge {
  flex: none; font-size: 12px; font-weight: 600; padding: 3px 10px; border-radius: 999px;
  background: var(--hover); color: var(--muted);
}
.badge.ready { background: color-mix(in srgb, var(--ok) 14%, transparent); color: var(--ok); }
.badge.failed { background: color-mix(in srgb, var(--err) 14%, transparent); color: var(--err); }
.badge.progress { background: var(--active); color: var(--accent); }
.badge.interrupted { background: var(--warn-bg); color: var(--warn-text); }
.actions.center { justify-content: center; margin-top: var(--s2); }
input[type=search] { -webkit-appearance: none; appearance: none; }

.content:has(.viewer) { padding: var(--s2) var(--s3); overflow: hidden; }
.viewer { display: flex; flex-direction: column; height: calc(100vh - 2 * var(--s2)); gap: var(--s1); }
.viewer-bar { display: flex; align-items: center; gap: var(--s2); padding-bottom: var(--s1); }
.viewer-title { flex: 1; min-width: 0; display: flex; flex-direction: column; }
.viewer-title strong { white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.viewer-actions { display: flex; align-items: center; gap: var(--s1); }
.viewer-actions button { padding: 6px 14px; }
.viewer-body { flex: 1; min-height: 0; display: flex; gap: var(--s2); }
.doc-frame { flex: 1; min-width: 0; height: 100%; border: 1px solid var(--border); border-radius: var(--radius); background: var(--surface); }
.toc, .transcript {
  flex: none; overflow-y: auto; background: var(--surface);
  border: 1px solid var(--border); border-radius: var(--radius); padding: var(--s2);
}
.toc { width: 200px; display: flex; flex-direction: column; gap: 2px; }
.transcript { width: 340px; }
.toc-item {
  all: unset; box-sizing: border-box; cursor: pointer; padding: 6px 10px; border-radius: 6px;
  color: var(--muted); font-size: 14px; line-height: 1.35;
}
.toc-item:hover { background: var(--hover); color: var(--text); }
.toc-item:focus-visible { outline: 2px solid var(--accent); }
.transcript pre { margin: 0; white-space: pre-wrap; font: inherit; font-size: 13px; line-height: 1.6; }

:focus { outline: none; }
:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; }
input:focus-visible, select:focus-visible, textarea:focus-visible { outline-offset: 0; border-color: var(--accent); }
"#;
