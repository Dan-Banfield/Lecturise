//! The `lecturise://` protocol: serves a lecture's rendered document to the viewer iframe.

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use dioxus::desktop::wry::http::{Request, Response, StatusCode, header};
use dioxus::desktop::wry::{RequestAsyncResponder, WebViewId};

/// The lecture id a request URL asks for. Only `lecture/<id>/lecture.html` resolves; wry's
/// per-platform URL forms (`lecturise://lecture/..`, `http(s)://lecturise.lecture/..`) all work.
pub fn resolve(url: &str) -> Option<String> {
    let rest = ["lecturise://", "http://lecturise.", "https://lecturise."]
        .into_iter()
        .find_map(|prefix| url.strip_prefix(prefix))?;
    let path = rest.split(['?', '#']).next().unwrap_or_default();
    let mut parts = path.split('/');
    let (Some("lecture"), Some(id), Some(file), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return None;
    };
    if file != library::HTML {
        return None;
    }
    let id = percent_decode(id)?;
    let safe = !id.is_empty() && id != "." && id != ".." && !id.contains(['/', '\\', '\0']);
    safe.then_some(id)
}

/// Decodes `%XX` escapes; `None` when malformed or the result is not UTF-8.
fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The `theme` query parameter, when it names a known theme.
fn requested_theme(url: &str) -> Option<&'static str> {
    let query = url.split('#').next()?.split_once('?')?.1;
    query.split('&').find_map(|pair| match pair {
        "theme=dark" => Some("dark"),
        "theme=light" => Some("light"),
        _ => None,
    })
}

/// Sets `data-theme` on the document's `<html>` element (the stylesheet keys off it), replacing
/// any it was rendered with. Bodies without an `<html` tag are returned unchanged.
fn apply_theme(html: Vec<u8>, theme: &str) -> Vec<u8> {
    let mut text = match String::from_utf8(html) {
        Ok(text) => text,
        Err(e) => return e.into_bytes(),
    };
    if let Some(start) = text.find("<html") {
        let end = start + text[start..].find('>').unwrap_or(5);
        let tag = &text[start..end];
        let cleaned = [" data-theme=\"dark\"", " data-theme=\"light\""]
            .into_iter()
            .fold(tag.to_string(), |t, attr| t.replace(attr, ""));
        let replaced = format!("{cleaned} data-theme=\"{theme}\"");
        text.replace_range(start..end, &replaced);
    }
    text.into_bytes()
}

/// Builds the response for `url` against the library at `root`.
pub fn respond(root: &Path, url: &str) -> Response<Cow<'static, [u8]>> {
    let html = resolve(url).and_then(|id| {
        let entry = library::list(root).into_iter().find(|e| e.meta.id == id)?;
        let body = std::fs::read(entry.dir.join(library::HTML)).ok()?;
        Some(match requested_theme(url) {
            Some(theme) => apply_theme(body, theme),
            None => body,
        })
    });
    let (status, content_type, body) = match html {
        Some(body) => (StatusCode::OK, "text/html; charset=utf-8", Cow::Owned(body)),
        None => (
            StatusCode::NOT_FOUND,
            "text/plain; charset=utf-8",
            Cow::Borrowed(&b"Not found"[..]),
        ),
    };
    let mut res = Response::new(body);
    *res.status_mut() = status;
    let headers = res.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static(content_type),
    );
    // A regenerated document must not be served from cache.
    headers.insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    res
}

/// The library root the protocol serves from; kept current by whoever changes the settings.
static LIBRARY_ROOT: RwLock<PathBuf> = RwLock::new(PathBuf::new());

pub fn set_library_root(root: PathBuf) {
    *LIBRARY_ROOT.write().unwrap_or_else(|e| e.into_inner()) = root;
}

/// Registered with the desktop `Config`. The scan and file read run on a worker thread so the
/// UI thread never blocks on disk.
pub fn handler(_id: WebViewId, req: Request<Vec<u8>>, responder: RequestAsyncResponder) {
    let root = LIBRARY_ROOT
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let url = req.uri().to_string();
    std::thread::spawn(move || responder.respond(respond(&root, &url)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use library::{Meta, Step, StepState};

    fn lecture(root: &Path, id: &str, html: &str) {
        let dir = root.join("C").join(id);
        std::fs::create_dir_all(&dir).unwrap();
        let mut meta = Meta {
            id: id.into(),
            source_url: String::new(),
            host: String::new(),
            title: "T".into(),
            course: "C".into(),
            date: chrono::NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
            duration_secs: 1.0,
            language: None,
            whisper_model: None,
            steps: Default::default(),
            created_at: chrono::DateTime::from_timestamp(0, 0).unwrap(),
        };
        for s in Step::ALL {
            meta.steps.insert(s, StepState::Done);
        }
        meta.save(&dir).unwrap();
        std::fs::write(dir.join(library::HTML), html).unwrap();
    }

    #[test]
    fn resolve_accepts_the_document_url_forms() {
        for url in [
            "lecturise://lecture/abc/lecture.html",
            "lecturise://lecture/abc/lecture.html?x=1#top",
            "http://lecturise.lecture/abc/lecture.html",
            "https://lecturise.lecture/abc/lecture.html",
        ] {
            assert_eq!(resolve(url).as_deref(), Some("abc"), "{url}");
        }
    }

    #[test]
    fn protocol_rejects_traversal() {
        let root = tempfile::tempdir().unwrap();
        lecture(root.path(), "x", "<p>hi");
        for url in [
            "lecturise://lecture/x/../../etc/passwd",
            "lecturise://lecture/../lecture.html",
            "lecturise://lecture/%2e%2e/lecture.html",
            "lecturise://lecture/%2E%2E%2Fx/lecture.html",
            "lecturise://lecture/x/%2e%2e/%2e%2e/etc/passwd",
            "lecturise://lecture/x/meta.json",
            "lecturise://lecture/x/lecture.html/extra",
            "lecturise://other/x/lecture.html",
            "lecturise://lecture//lecture.html",
        ] {
            assert_eq!(resolve(url), None, "{url}");
            assert_eq!(respond(root.path(), url).status(), 404, "{url}");
        }
    }

    #[test]
    fn protocol_unknown_id_404() {
        let root = tempfile::tempdir().unwrap();
        lecture(root.path(), "x", "<p>hi");
        let res = respond(root.path(), "lecturise://lecture/nope/lecture.html");
        assert_eq!(res.status(), 404);
    }

    #[test]
    fn protocol_serves_a_known_lecture_as_html() {
        let root = tempfile::tempdir().unwrap();
        lecture(root.path(), "x", "<p>hi");
        let res = respond(root.path(), "lecturise://lecture/x/lecture.html");
        assert_eq!(res.status(), 200);
        assert_eq!(
            res.headers()[header::CONTENT_TYPE],
            "text/html; charset=utf-8"
        );
        assert_eq!(res.body().as_ref(), b"<p>hi");
    }

    #[test]
    fn requested_theme_is_injected_into_the_html_tag() {
        let root = tempfile::tempdir().unwrap();
        lecture(
            root.path(),
            "x",
            "<!DOCTYPE html>\n<html lang=\"en\">\n<body>hi</body></html>",
        );
        let res = respond(root.path(), "lecturise://lecture/x/lecture.html?theme=dark");
        assert_eq!(
            std::str::from_utf8(res.body()).unwrap(),
            "<!DOCTYPE html>\n<html lang=\"en\" data-theme=\"dark\">\n<body>hi</body></html>"
        );
        let plain = respond(
            root.path(),
            "lecturise://lecture/x/lecture.html?theme=bogus",
        );
        assert!(
            !std::str::from_utf8(plain.body())
                .unwrap()
                .contains("data-theme")
        );
    }

    #[test]
    fn apply_theme_replaces_an_existing_theme() {
        let out = apply_theme(
            b"<html lang=\"en\" data-theme=\"dark\"><p>".to_vec(),
            "light",
        );
        assert_eq!(out, b"<html lang=\"en\" data-theme=\"light\"><p>");
        assert_eq!(apply_theme(b"<p>hi".to_vec(), "dark"), b"<p>hi");
        assert_eq!(
            requested_theme("lecturise://a?x=1&theme=light#t"),
            Some("light")
        );
        assert_eq!(requested_theme("lecturise://a#theme=dark"), None);
    }
}
