//! Recap (Panopto) sign-in: an embedded SSO window whose cookies we capture.
//! The app never sees or stores a password, only the resulting session cookies.

use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use dioxus::desktop::wry::WebView;
use dioxus::desktop::{Config, PendingDesktopContext, WindowBuilder, window};
use dioxus::prelude::*;
use panopto::{Client, Session, StoredCookie};

use crate::state::SESSION;

const POLL_EVERY: Duration = Duration::from_secs(1);
const SIGNIN_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// `~/.local/share/lecturise/session.json` (0600, written by `Session::save`).
pub fn session_path() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_default()
        .join("lecturise")
        .join("session.json")
}

/// Host name without scheme, port or path: `https://a.b:443/x` -> `a.b`.
fn host_name(host: &str) -> &str {
    let rest = host.split_once("://").map_or(host, |(_, r)| r);
    rest.split(['/', ':']).next().unwrap_or(rest)
}

/// A cookie belongs to the host when its domain (leading '.' trimmed) is the host or a parent of it.
fn domain_matches(host: &str, domain: &str) -> bool {
    let domain = domain.trim_start_matches('.');
    !domain.is_empty()
        && (host.eq_ignore_ascii_case(domain)
            || host
                .to_ascii_lowercase()
                .ends_with(&format!(".{}", domain.to_ascii_lowercase())))
}

/// Keep only cookies for `host` (SSO provider cookies are dropped) and map them to a [`Session`].
/// `host` is the full `scheme://host` string, stored as `Session.host`.
pub fn cookies_to_session(host: &str, cookies: Vec<cookie::Cookie<'static>>) -> Session {
    let name = host_name(host);
    let cookies = cookies
        .into_iter()
        .filter(|c| domain_matches(name, c.domain().unwrap_or(name)))
        .map(|c| StoredCookie {
            name: c.name().to_string(),
            value: c.value().to_string(),
            domain: c.domain().unwrap_or(name).to_string(),
            path: c.path().unwrap_or("/").to_string(),
            secure: c.secure().unwrap_or(false),
            expires: c.expires_datetime().map(|t| t.unix_timestamp()),
        })
        .collect();
    Session {
        host: host.to_string(),
        cookies,
    }
}

/// How an attempt to sign in ended.
pub enum SignInOutcome {
    /// Session captured and saved.
    Done(Session),
    /// The user closed the window; not an error.
    Closed,
    Failed(String),
}

#[component]
fn SigninWindow() -> Element {
    // The poller in the main window drives navigation; this is only shown until the page loads.
    rsx! { p { style: "font-family: sans-serif; padding: 24px;", "Opening Recap sign-in..." } }
}

/// Open the SSO window and watch it for the Panopto auth cookie. Must be called from a
/// Dioxus event handler or task. `on_done` runs once, whatever the outcome.
pub fn open_signin_window(host: String, on_done: impl FnOnce(SignInOutcome) + 'static) {
    let cfg = Config::new()
        .with_menu(None)
        .with_window(WindowBuilder::new().with_title("Sign in to Recap"));
    let pending = window().new_window(VirtualDom::new(SigninWindow), cfg);
    // Not tied to the calling component: it may unmount (e.g. navigating away) mid sign-in.
    dioxus::core::spawn_forever(async move { on_done(watch_signin(host, pending).await) });
}

async fn watch_signin(host: String, pending: PendingDesktopContext) -> SignInOutcome {
    let Ok(ctx) = pending.try_resolve().await else {
        return SignInOutcome::Failed("could not open the sign-in window".into());
    };
    let login = format!("{host}/Panopto/Pages/Auth/Login.aspx");
    if let Err(e) = ctx.webview.load_url(&login) {
        ctx.close();
        return SignInOutcome::Failed(format!("could not load the sign-in page: {e}"));
    }
    // A weak handle: when the user closes the window it stops upgrading.
    let weak = Rc::downgrade(&ctx);
    drop(ctx);
    let deadline = Instant::now() + SIGNIN_TIMEOUT;
    loop {
        tokio::time::sleep(POLL_EVERY).await;
        let Some(ctx) = weak.upgrade() else {
            return SignInOutcome::Closed;
        };
        if Instant::now() >= deadline {
            ctx.close();
            return SignInOutcome::Failed("sign-in timed out after 10 minutes".into());
        }
        if let Some(session) = capture_session(&ctx.webview, &host) {
            ctx.close();
            return match save_session(&session) {
                Ok(()) => SignInOutcome::Done(session),
                Err(e) => SignInOutcome::Failed(format!("could not save the session: {e}")),
            };
        }
    }
}

/// The session once `.ASPXAUTH` is visible. `cookies_for_url` is tried first; some platforms
/// hide HttpOnly cookies there, so fall back to the full cookie list filtered by domain.
fn capture_session(webview: &WebView, host: &str) -> Option<Session> {
    let first = webview
        .cookies_for_url(host)
        .map(|c| cookies_to_session(host, c))
        .ok()
        .filter(Session::has_auth_cookie);
    first.or_else(|| {
        let all = webview.cookies().ok()?;
        Some(cookies_to_session(host, all)).filter(Session::has_auth_cookie)
    })
}

fn save_session(session: &Session) -> Result<(), String> {
    let path = session_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    session.save(&path).map_err(|e| e.to_string())
}

/// On startup: load the saved session, then check it in the background. Only a definite
/// "signed out" clears it; an unreachable server keeps it (the file is always kept).
pub async fn restore_session() {
    let Ok(Some(session)) = Session::load(&session_path()) else {
        return;
    };
    *SESSION.write() = Some(session.clone());
    if let Ok(false) = Client::new(session).check_session().await {
        *SESSION.write() = None;
    }
}

/// Delete the session file, clear the signal and best-effort clear webview cookies.
pub fn sign_out() {
    if let Err(e) = std::fs::remove_file(session_path())
        && e.kind() != std::io::ErrorKind::NotFound
    {
        eprintln!("could not delete the session file: {e}");
    }
    *SESSION.write() = None;
    // The webview's cookie jar is shared by the app's windows; clearing it also drops the SSO
    // provider's login so the next sign-in asks for credentials again.
    let webview = &window().webview;
    if let Ok(cookies) = webview.cookies() {
        for c in cookies {
            let _ = webview.delete_cookie(&c);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use panopto::AUTH_COOKIE;

    fn cookie(name: &str, domain: &str) -> cookie::Cookie<'static> {
        cookie::Cookie::build((name.to_string(), "v".to_string()))
            .domain(domain.to_string())
            .path("/")
            .secure(true)
            .build()
    }

    #[test]
    fn cookies_to_session_filters_foreign_domains() {
        let s = cookies_to_session(
            "https://newcastle.cloud.panopto.eu",
            vec![
                cookie("a", "newcastle.cloud.panopto.eu"),
                cookie("b", ".panopto.eu"),
                cookie("c", "login.microsoftonline.com"),
            ],
        );
        let names: Vec<_> = s.cookies.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["a", "b"]);
        assert_eq!(s.host, "https://newcastle.cloud.panopto.eu");
        assert!(s.cookies[0].secure);
        assert_eq!(s.cookies[0].path, "/");
    }

    #[test]
    fn aspxauth_detected() {
        let host = "https://newcastle.cloud.panopto.eu";
        let with = cookies_to_session(
            host,
            vec![cookie(AUTH_COOKIE, "newcastle.cloud.panopto.eu")],
        );
        assert!(with.has_auth_cookie());
        let without = cookies_to_session(host, vec![cookie("other", "newcastle.cloud.panopto.eu")]);
        assert!(!without.has_auth_cookie());
        // The auth cookie on a foreign domain must not count.
        let foreign = cookies_to_session(host, vec![cookie(AUTH_COOKIE, "evil.example.com")]);
        assert!(!foreign.has_auth_cookie());
    }

    #[test]
    fn host_name_strips_scheme_port_path() {
        assert_eq!(host_name("https://a.b:8443/x"), "a.b");
        assert_eq!(host_name("a.b"), "a.b");
        assert!(!domain_matches("notpanopto.eu", "panopto.eu"));
    }
}
