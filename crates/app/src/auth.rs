//! Recap (Panopto) sign-in. The SSO page runs in a separate process (`lecturise --signin`,
//! see `signin_child`) because a Dioxus window opens every http(s) navigation in the system
//! browser. The app never sees or stores a password, only the resulting session cookies.

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};

use dioxus::prelude::*;
use panopto::{Client, Session};

use crate::state::{SESSION, SIGNIN_BUSY};

/// Bumped by every sign-in success and sign-out, so a slow startup check can tell its
/// result is stale.
static AUTH_GEN: AtomicU64 = AtomicU64::new(0);

/// `~/.local/share/lecturise/session.json` (0600, written by `Session::save`).
pub fn session_path() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_default()
        .join("lecturise")
        .join("session.json")
}

/// Persistent data dir of the sign-in webview, so the SSO provider can remember the user.
pub fn webview_dir() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_default()
        .join("lecturise")
        .join("webview")
}

/// How an attempt to sign in ended.
pub enum SignInOutcome {
    /// Session captured and saved.
    Done(Session),
    /// The user closed the window; not an error.
    Closed,
    Failed(String),
}

/// How the sign-in child process ended.
#[derive(Debug, PartialEq, Eq)]
enum ChildEnd {
    Success,
    Closed,
    Failed,
}

/// Exit-code contract of `signin_child`: 0 saved, 2 window closed, anything else failed.
fn classify_exit(code: Option<i32>) -> ChildEnd {
    match code {
        Some(0) => ChildEnd::Success,
        Some(2) => ChildEnd::Closed,
        _ => ChildEnd::Failed,
    }
}

/// The last few lines the child meant for the user (prefixed), prefix stripped. GTK/WebKit
/// noise on stderr is never shown.
fn stderr_tail(stderr: &str) -> String {
    let lines: Vec<&str> = stderr
        .lines()
        .filter_map(|l| l.strip_prefix(crate::signin_child::MSG_PREFIX))
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let from = lines.len().saturating_sub(3);
    let tail = lines[from..].join(" ");
    if tail.is_empty() {
        "sign-in failed".into()
    } else {
        tail
    }
}

/// Run the SSO window in a child process and wait for it. Must be called from a Dioxus
/// event handler or task. `on_done` runs once, whatever the outcome.
pub fn open_signin_window(host: String, on_done: impl FnOnce(SignInOutcome) + 'static) {
    if *SIGNIN_BUSY.peek() {
        return;
    }
    *SIGNIN_BUSY.write() = true;
    let host = host.trim_end_matches('/').to_string();
    // Not tied to the calling component: it may unmount (e.g. navigating away) mid sign-in.
    dioxus::core::spawn_forever(async move {
        let outcome = run_child(&host).await;
        on_done(outcome);
        *SIGNIN_BUSY.write() = false;
    });
}

async fn run_child(host: &str) -> SignInOutcome {
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => return SignInOutcome::Failed(format!("could not find the app binary: {e}")),
    };
    let path = session_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let child = tokio::process::Command::new(exe)
        .arg("--signin")
        .arg(host)
        .arg("--out")
        .arg(&path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        // The window must not outlive the app.
        .kill_on_drop(true)
        .spawn();
    let out = match child {
        Ok(c) => c.wait_with_output().await,
        Err(e) => return SignInOutcome::Failed(format!("could not open the sign-in window: {e}")),
    };
    let out = match out {
        Ok(o) => o,
        Err(e) => return SignInOutcome::Failed(format!("sign-in window failed: {e}")),
    };
    match classify_exit(out.status.code()) {
        ChildEnd::Closed => SignInOutcome::Closed,
        ChildEnd::Failed => {
            SignInOutcome::Failed(stderr_tail(&String::from_utf8_lossy(&out.stderr)))
        }
        ChildEnd::Success => match Session::load(&path) {
            Ok(Some(session)) => {
                AUTH_GEN.fetch_add(1, Ordering::SeqCst);
                SignInOutcome::Done(session)
            }
            _ => SignInOutcome::Failed("sign-in finished but no session was saved".into()),
        },
    }
}
/// On startup: load the saved session, then check it in the background. Only a definite
/// "signed out" clears it; an unreachable server keeps it (the file is always kept).
pub async fn restore_session() {
    let Ok(Some(session)) = Session::load(&session_path()) else {
        return;
    };
    let generation = AUTH_GEN.load(Ordering::SeqCst);
    *SESSION.write() = Some(session.clone());
    if let Ok(false) = Client::new(session).check_session().await
        && generation_unchanged(generation, AUTH_GEN.load(Ordering::SeqCst))
    {
        *SESSION.write() = None;
    }
}

/// A check result may clear the session only if no sign-in or sign-out happened meanwhile.
fn generation_unchanged(before: u64, now: u64) -> bool {
    before == now
}

/// Delete the session file and the sign-in webview's data (which also drops the SSO
/// provider's login), clear the signal.
pub fn sign_out() {
    for r in [
        std::fs::remove_file(session_path()),
        std::fs::remove_dir_all(webview_dir()),
    ] {
        if let Err(e) = r
            && e.kind() != std::io::ErrorKind::NotFound
        {
            eprintln!("could not delete sign-in data: {e}");
        }
    }
    AUTH_GEN.fetch_add(1, Ordering::SeqCst);
    *SESSION.write() = None;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_check_result_is_ignored() {
        assert!(generation_unchanged(3, 3));
        assert!(!generation_unchanged(3, 4));
    }

    #[test]
    fn exit_codes_map_to_outcomes() {
        assert_eq!(classify_exit(Some(0)), ChildEnd::Success);
        assert_eq!(classify_exit(Some(2)), ChildEnd::Closed);
        assert_eq!(classify_exit(Some(1)), ChildEnd::Failed);
        assert_eq!(classify_exit(None), ChildEnd::Failed);
    }

    #[test]
    fn stderr_tail_keeps_last_lines() {
        let p = crate::signin_child::MSG_PREFIX;
        let noisy =
            format!("(WebKit:1): Gtk-WARNING noise\n{p}a\n{p}b\n\nGLib noise\n{p}c\n{p}d\n");
        assert_eq!(stderr_tail(&noisy), "b c d");
        assert_eq!(stderr_tail("only noise\n"), "sign-in failed");
        assert_eq!(stderr_tail(""), "sign-in failed");
    }
}
