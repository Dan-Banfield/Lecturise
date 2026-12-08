//! `lecturise --signin <host> --out <path>`: a plain tao + wry window (not Dioxus, whose
//! windows open every http(s) navigation in the system browser) that waits for a fresh
//! Panopto `.ASPXAUTH` cookie and saves the session.
//!
//! Exit codes: 0 session saved, 2 window closed by the user, 1 error or timeout (message on
//! stderr, never cookie values).

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use panopto::{AUTH_COOKIE, Session, StoredCookie};
use tao::dpi::LogicalSize;
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop};
use tao::window::WindowBuilder;
use wry::{WebContext, WebView, WebViewBuilder};

const POLL_EVERY: Duration = Duration::from_secs(1);
const SIGNIN_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const USAGE: &str = "usage: lecturise --signin <host> --out <session-path>";

/// Parsed `--signin` command line.
#[derive(Debug, PartialEq, Eq)]
pub struct SigninArgs {
    pub host: String,
    pub out: PathBuf,
}

/// `args` excludes the program name. `None` = not a sign-in invocation (launch the app).
pub fn parse_args(args: &[OsString]) -> Option<Result<SigninArgs, String>> {
    if args.first().map(OsString::as_os_str) != Some(OsStr::new("--signin")) {
        return None;
    }
    Some(match args {
        [_, host, flag, out] if flag.as_os_str() == OsStr::new("--out") => {
            match host.to_str().filter(|h| !h.starts_with("--")) {
                Some(host) => Ok(SigninArgs {
                    host: host.trim_end_matches('/').to_string(),
                    out: PathBuf::from(out),
                }),
                None => Err(USAGE.to_string()),
            }
        }
        _ => Err(USAGE.to_string()),
    })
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

/// True when the cookies hold an `.ASPXAUTH` whose value differs from `before`.
fn is_new_auth(before: Option<&str>, cookies: &[StoredCookie]) -> bool {
    cookies
        .iter()
        .any(|c| c.name == AUTH_COOKIE && Some(c.value.as_str()) != before)
}

/// The host's cookies in the webview jar. `cookies_for_url` is tried first; some platforms
/// hide HttpOnly cookies there, so the full list filtered by domain is added as a fallback.
fn host_cookies(webview: &WebView, host: &str) -> Vec<cookie::Cookie<'static>> {
    let mut found = webview.cookies_for_url(host).unwrap_or_default();
    if !found.iter().any(|c| c.name() == AUTH_COOKIE) {
        found.extend(webview.cookies().unwrap_or_default());
    }
    found
}

/// Returns the existing `.ASPXAUTH` value for the host, then best-effort deletes the host's cookies.
fn clear_host_cookies(webview: &WebView, host: &str) -> Option<String> {
    let session = cookies_to_session(host, host_cookies(webview, host));
    let before = session
        .cookies
        .iter()
        .find(|c| c.name == AUTH_COOKIE)
        .map(|c| c.value.clone());
    let name = host_name(host);
    for c in webview.cookies().unwrap_or_default() {
        if domain_matches(name, c.domain().unwrap_or(name)) {
            let _ = webview.delete_cookie(&c);
        }
    }
    before
}

/// Prefix of every message meant for the user; the parent shows only these lines.
pub const MSG_PREFIX: &str = "lecturise-signin: ";

fn fail(msg: &str) -> ! {
    eprintln!("{MSG_PREFIX}{msg}");
    std::process::exit(1)
}

/// Run the sign-in window; never returns (the process exits with the documented code).
pub fn run(args: SigninArgs) -> ! {
    // Read first: the watch below must compare against the parent that spawned us.
    #[cfg(unix)]
    let parent = std::os::unix::process::parent_id();
    let SigninArgs { host, out } = args;
    let event_loop = EventLoop::new();
    let window = WindowBuilder::new()
        .with_title("Sign in to Recap")
        .with_inner_size(LogicalSize::new(900.0, 750.0))
        .build(&event_loop)
        .unwrap_or_else(|e| fail(&format!("could not open the window: {e}")));

    let dir = crate::auth::webview_dir();
    if let Err(e) = std::fs::create_dir_all(&dir) {
        fail(&format!("could not create the webview data dir: {e}"));
    }
    let mut context = WebContext::new(Some(dir));
    let builder = WebViewBuilder::new_with_web_context(&mut context).with_url("about:blank");
    #[cfg(any(
        target_os = "linux",
        target_os = "dragonfly",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd"
    ))]
    let webview = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        match window.default_vbox() {
            Some(vbox) => builder.build_gtk(vbox),
            None => fail("could not get the window container"),
        }
    };
    #[cfg(not(any(
        target_os = "linux",
        target_os = "dragonfly",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd"
    )))]
    let webview = builder.build(&window);
    let webview = webview.unwrap_or_else(|e| fail(&format!("could not create the webview: {e}")));

    // A dead `.ASPXAUTH` may still sit in the jar: remember it and clear the host's cookies so
    // only a freshly issued one counts as signing in.
    let before = clear_host_cookies(&webview, &host);
    let login = format!("{host}/Panopto/Pages/Auth/Login.aspx");
    if let Err(e) = webview.load_url(&login) {
        fail(&format!("could not load the sign-in page: {e}"));
    }

    let deadline = Instant::now() + SIGNIN_TIMEOUT;
    event_loop.run(move |event, _, flow| {
        // Keep the window, context and webview alive for the whole loop.
        let _keep = (&window, &context);
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => *flow = ControlFlow::ExitWithCode(2),
            Event::NewEvents(StartCause::Init | StartCause::ResumeTimeReached { .. }) => {
                *flow = ControlFlow::WaitUntil(Instant::now() + POLL_EVERY);
                #[cfg(unix)]
                if std::os::unix::process::parent_id() != parent {
                    eprintln!("{MSG_PREFIX}the app exited");
                    *flow = ControlFlow::ExitWithCode(1);
                    return;
                }
                if Instant::now() >= deadline {
                    eprintln!("{MSG_PREFIX}sign-in timed out after 10 minutes");
                    *flow = ControlFlow::ExitWithCode(1);
                    return;
                }
                let session = cookies_to_session(&host, host_cookies(&webview, &host));
                if is_new_auth(before.as_deref(), &session.cookies) {
                    *flow = match session.save(&out) {
                        Ok(()) => ControlFlow::ExitWithCode(0),
                        Err(e) => {
                            eprintln!("{MSG_PREFIX}could not save the session: {e}");
                            ControlFlow::ExitWithCode(1)
                        }
                    };
                }
            }
            _ => {}
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn stored(name: &str, value: &str) -> StoredCookie {
        StoredCookie {
            name: name.into(),
            value: value.into(),
            domain: "h".into(),
            path: "/".into(),
            secure: true,
            expires: None,
        }
    }

    #[test]
    fn is_new_auth_cases() {
        let auth = |v| vec![stored(AUTH_COOKIE, v)];
        assert!(is_new_auth(None, &auth("a")));
        assert!(!is_new_auth(Some("a"), &auth("a")));
        assert!(is_new_auth(Some("a"), &auth("b")));
        assert!(!is_new_auth(None, &[stored("other", "a")]));
        assert!(!is_new_auth(Some("a"), &[]));
    }

    #[test]
    fn host_name_strips_scheme_port_path() {
        assert_eq!(host_name("https://a.b:8443/x"), "a.b");
        assert_eq!(host_name("a.b"), "a.b");
        assert!(!domain_matches("notpanopto.eu", "panopto.eu"));
    }

    fn argv(a: &[&str]) -> Vec<OsString> {
        a.iter().map(OsString::from).collect()
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_args_do_not_panic() {
        use std::os::unix::ffi::OsStringExt;
        let bad = OsString::from_vec(vec![0xff, 0xfe]);
        assert_eq!(parse_args(std::slice::from_ref(&bad)), None);
        let a = [
            OsString::from("--signin"),
            OsString::from("https://h"),
            OsString::from("--out"),
            bad,
        ];
        assert!(matches!(parse_args(&a), Some(Ok(_))));
        let a = [
            OsString::from("--signin"),
            OsString::from_vec(vec![0xff]),
            "--out".into(),
            "x".into(),
        ];
        assert!(matches!(parse_args(&a), Some(Err(_))));
    }

    #[test]
    fn signin_argv_parsing() {
        assert_eq!(parse_args(&argv(&[])), None);
        assert_eq!(parse_args(&argv(&["--other"])), None);
        assert_eq!(
            parse_args(&argv(&[
                "--signin",
                "https://h.example/",
                "--out",
                "/tmp/s.json"
            ])),
            Some(Ok(SigninArgs {
                host: "https://h.example".into(),
                out: PathBuf::from("/tmp/s.json"),
            }))
        );
        assert!(matches!(parse_args(&argv(&["--signin"])), Some(Err(_))));
        assert!(matches!(
            parse_args(&argv(&["--signin", "https://h", "--to", "x"])),
            Some(Err(_))
        ));
    }
}
