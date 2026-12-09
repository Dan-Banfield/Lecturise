//! Audio download: ffmpeg pulls the stream and writes 16 kHz mono WAV.

use crate::{PanoptoError, Session};
use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio_util::sync::CancellationToken;

const STDERR_KEEP: usize = 20;
const FFMPEG_MISSING: &str = "ffmpeg not found — install it with: sudo pacman -S ffmpeg";

fn tmp_path(out: &Path) -> PathBuf {
    let mut t = out.as_os_str().to_owned();
    t.push(".tmp");
    PathBuf::from(t)
}

/// Host name without scheme, port or path: `https://a.b:443/x` -> `a.b`.
fn host_name(host: &str) -> &str {
    let rest = host.split_once("://").map_or(host, |(_, r)| r);
    rest.split(['/', ':']).next().unwrap_or(rest)
}

/// ffmpeg `-cookies` value: one Set-Cookie-style line per cookie, scoped to the session host so
/// ffmpeg never sends them to another host (e.g. the audio CDN).
fn cookies_option(session: &Session) -> String {
    let domain = host_name(&session.host);
    session
        .cookies
        .iter()
        .map(|c| format!("{}={}; path=/; domain={domain}; secure\n", c.name, c.value))
        .collect()
}

/// Errors with `Insecure audio URL` unless the input is `https://` or a local path.
pub fn ffmpeg_args(
    url: &str,
    session: &Session,
    out: &Path,
) -> Result<Vec<OsString>, PanoptoError> {
    let mut a: Vec<OsString> = ["-hide_banner", "-nostdin", "-y"]
        .into_iter()
        .map(OsString::from)
        .collect();
    let remote = url
        .get(..8)
        .is_some_and(|p| p.eq_ignore_ascii_case("https://"));
    // Allow-list: https only. Any other scheme (http, hls+http, crypto+http, ...) is refused;
    // only scheme-less local paths pass, for tests and local files.
    if !remote && url.contains(':') {
        return Err(PanoptoError::Api("Insecure audio URL".into()));
    }
    if remote {
        a.push("-cookies".into());
        a.push(cookies_option(session).into());
    }
    for s in [
        "-i",
        url,
        "-vn",
        "-ac",
        "1",
        "-ar",
        "16000",
        "-c:a",
        "pcm_s16le",
        "-f",
        "wav",
        "-progress",
        "pipe:1",
        "-nostats",
    ] {
        a.push(s.into());
    }
    a.push(tmp_path(out).into());
    Ok(a)
}

/// Seconds encoded by an `out_time_us=`/`out_time_ms=` progress line (both are microseconds).
pub fn parse_progress_line(line: &str) -> Option<f64> {
    let (key, val) = line.trim().split_once('=')?;
    if key != "out_time_us" && key != "out_time_ms" {
        return None;
    }
    let us: i64 = val.trim().parse().ok()?;
    Some(us as f64 / 1_000_000.0)
}

fn classify_ffmpeg_failure(stderr: &str, session: &Session) -> PanoptoError {
    if [
        "401 Unauthorized",
        "HTTP error 401",
        "403 Forbidden",
        "HTTP error 403",
    ]
    .iter()
    .any(|m| stderr.contains(m))
    {
        return PanoptoError::NotAuthorized;
    }
    let secret = |l: &str| {
        l.contains("Cookie")
            || l.contains("domain=")
            || session
                .cookies
                .iter()
                .any(|c| !c.value.is_empty() && l.contains(&c.value))
    };
    let lines: Vec<&str> = stderr.lines().filter(|l| !secret(l)).collect();
    let tail = &lines[lines.len().saturating_sub(5)..];
    PanoptoError::Api(tail.join("\n"))
}

pub async fn download_audio(
    url: &str,
    session: &Session,
    out: &Path,
    duration_secs: f64,
    on_progress: impl Fn(f32) + Send,
    cancel: CancellationToken,
) -> Result<(), PanoptoError> {
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = tmp_path(out);
    let result = run_ffmpeg(url, session, out, duration_secs, on_progress, cancel).await;
    match result {
        Ok(()) => {
            if let Err(e) = std::fs::rename(&tmp, out) {
                let _ = std::fs::remove_file(&tmp);
                return Err(e.into());
            }
            Ok(())
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

async fn run_ffmpeg(
    url: &str,
    session: &Session,
    out: &Path,
    duration_secs: f64,
    on_progress: impl Fn(f32) + Send,
    cancel: CancellationToken,
) -> Result<(), PanoptoError> {
    let args = ffmpeg_args(url, session, out)?;
    let mut child = Command::new("ffmpeg")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                std::io::Error::new(e.kind(), FFMPEG_MISSING).into()
            } else {
                PanoptoError::Io(e)
            }
        })?;
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        return Err(PanoptoError::Api("ffmpeg pipes unavailable".into()));
    };

    let stderr_task = tokio::spawn(async move {
        let mut tail: VecDeque<String> = VecDeque::new();
        // Raw lines, so one non-UTF-8 line (Latin-1 metadata, say) cannot end the capture early.
        let mut reader = BufReader::new(stderr);
        let mut buf = Vec::new();
        while reader.read_until(b'\n', &mut buf).await.is_ok_and(|n| n > 0) {
            if tail.len() == STDERR_KEEP {
                tail.pop_front();
            }
            tail.push_back(String::from_utf8_lossy(&buf).trim_end_matches(['\r', '\n']).to_string());
            buf.clear();
        }
        Vec::from(tail).join("\n")
    });

    let mut lines = BufReader::new(stdout).lines();
    let status = loop {
        tokio::select! {
            () = cancel.cancelled() => {
                let _ = child.kill().await;
                stderr_task.abort();
                return Err(PanoptoError::Cancelled);
            }
            line = lines.next_line() => match line {
                Ok(Some(l)) => {
                    if let Some(secs) = parse_progress_line(&l)
                        && duration_secs > 0.0
                    {
                        on_progress((secs / duration_secs).clamp(0.0, 1.0) as f32);
                    }
                }
                _ => {
                    tokio::select! {
                        () = cancel.cancelled() => {
                            let _ = child.kill().await;
                            stderr_task.abort();
                            return Err(PanoptoError::Cancelled);
                        }
                        st = child.wait() => break st?,
                    }
                }
            }
        }
    };
    let stderr_text = stderr_task.await.unwrap_or_default();
    if status.success() {
        on_progress(1.0);
        Ok(())
    } else {
        Err(classify_ffmpeg_failure(&stderr_text, session))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::StoredCookie;

    fn s(a: &[OsString]) -> Vec<String> {
        a.iter().map(|x| x.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn args_scope_cookies_to_the_session_host() {
        let a = s(&ffmpeg_args(
            "https://cdn.example/x.m3u8",
            &session(),
            Path::new("/o/a.wav"),
        )
        .unwrap());
        assert!(!a.contains(&"-headers".to_string()));
        let i = a.iter().position(|x| x == "-cookies").unwrap();
        assert_eq!(a[i + 1], "a=1; path=/; domain=x; secure\n");
        assert!(i < a.iter().position(|x| x == "-i").unwrap());
        assert!(a.contains(&"-vn".to_string()));
        assert_eq!(a.last().unwrap(), "/o/a.wav.tmp");
        let ar = a.iter().position(|x| x == "-ar").unwrap();
        assert_eq!(a[ar + 1], "16000");
    }

    #[test]
    fn plain_http_url_is_rejected() {
        let e = ffmpeg_args("http://h/x.m3u8", &session(), Path::new("/o/a.wav")).unwrap_err();
        assert!(
            matches!(&e, PanoptoError::Api(m) if m == "Insecure audio URL"),
            "{e:?}"
        );
    }

    #[test]
    fn only_https_is_allowed() {
        for u in [
            "hls+http://h/x",
            "crypto+http://h/x",
            "ftp://h/x",
            "file:///x",
            "tcp://h:1",
        ] {
            let e = ffmpeg_args(u, &session(), Path::new("/o/a.wav")).unwrap_err();
            assert!(
                matches!(&e, PanoptoError::Api(m) if m == "Insecure audio URL"),
                "{u}"
            );
        }
        assert!(ffmpeg_args("https://h/x", &session(), Path::new("/o/a.wav")).is_ok());
    }

    #[test]
    fn failure_tail_drops_domain_and_cookie_value_lines() {
        let mut s = session();
        s.cookies[0].value = "TOPSECRETVALUE".into();
        let e = classify_ffmpeg_failure(
            "ok1\nset a=TOPSECRETVALUE; path=/\nx; domain=x; secure\nok2",
            &s,
        );
        let PanoptoError::Api(m) = e else {
            panic!("not api")
        };
        assert_eq!(m, "ok1\nok2");
    }

    #[test]
    fn local_input_has_no_cookies() {
        let a = s(&ffmpeg_args("/tmp/in.wav", &session(), Path::new("/o/a.wav")).unwrap());
        assert!(!a.contains(&"-cookies".to_string()));
        assert!(!a.contains(&"-headers".to_string()));
    }

    #[test]
    fn progress_us_parsed() {
        assert_eq!(parse_progress_line("out_time_us=1500000"), Some(1.5));
        assert_eq!(parse_progress_line("out_time_ms=2000000"), Some(2.0));
    }

    #[test]
    fn progress_na_is_none() {
        assert_eq!(parse_progress_line("out_time_us=N/A"), None);
        assert_eq!(parse_progress_line("progress=continue"), None);
    }

    #[test]
    fn forbidden_stderr_maps_to_not_authorized() {
        let e =
            classify_ffmpeg_failure("Server returned 403 Forbidden (access denied)", &session());
        assert!(matches!(e, PanoptoError::NotAuthorized));
        let e = classify_ffmpeg_failure("HTTP error 401 Unauthorized", &session());
        assert!(matches!(e, PanoptoError::NotAuthorized));
        let e = classify_ffmpeg_failure("size=401kB time=00:00:01\nConversion failed!", &session());
        assert!(matches!(e, PanoptoError::Api(_)));
    }

    #[test]
    fn other_failure_is_api_tail_without_cookies() {
        let e = classify_ffmpeg_failure("l1\nCookie: SECRET\nl3\nl4\nl5\nl6\nl7", &session());
        let PanoptoError::Api(m) = e else {
            panic!("not api")
        };
        assert!(!m.contains("SECRET"));
        assert!(m.ends_with("l7"));
    }

    fn session() -> Session {
        Session {
            host: "https://x".into(),
            cookies: vec![StoredCookie {
                name: "a".into(),
                value: "1".into(),
                domain: "x".into(),
                path: "/".into(),
                secure: true,
                expires: None,
            }],
        }
    }

    fn make_sine(p: &Path) {
        let st = std::process::Command::new("ffmpeg")
            .args([
                "-y",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "sine=d=2:r=44100",
                "-ac",
                "2",
            ])
            .arg(p)
            .status()
            .unwrap();
        assert!(st.success());
    }

    /// A FIFO fed in real time by a producer ffmpeg, so the download runs slowly.
    struct Slow {
        fifo: PathBuf,
        producer: std::process::Child,
    }

    impl Slow {
        fn new(dir: &Path, secs: u32) -> Slow {
            let fifo = dir.join("slow.wav");
            assert!(
                std::process::Command::new("mkfifo")
                    .arg(&fifo)
                    .status()
                    .unwrap()
                    .success()
            );
            let producer = std::process::Command::new("ffmpeg")
                .args(["-y", "-loglevel", "error", "-re", "-f", "lavfi", "-i"])
                .arg(format!("sine=d={secs}:r=16000"))
                .args(["-f", "wav"])
                .arg(&fifo)
                .stdin(Stdio::null())
                .spawn()
                .unwrap();
            Slow { fifo, producer }
        }
    }

    impl Drop for Slow {
        fn drop(&mut self) {
            let _ = self.producer.kill();
            let _ = self.producer.wait();
        }
    }

    async fn collect_progress(secs: u32, duration: f64) -> Vec<f32> {
        let d = tempfile::tempdir().unwrap();
        let slow = Slow::new(d.path(), secs);
        let out = d.path().join("o.wav");
        let got = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let g2 = got.clone();
        download_audio(
            slow.fifo.to_str().unwrap(),
            &session(),
            &out,
            duration,
            move |p| g2.lock().unwrap().push(p),
            CancellationToken::new(),
        )
        .await
        .unwrap();
        std::mem::take(&mut *got.lock().unwrap())
    }

    #[tokio::test]
    async fn progress_is_monotonic_with_intermediate_values() {
        let v = collect_progress(8, 8.0).await;
        assert_eq!(v.last(), Some(&1.0));
        assert!(v.iter().all(|p| (0.0..=1.0).contains(p)));
        assert!(v.windows(2).all(|w| w[0] <= w[1]), "{v:?}");
        assert!(v[..v.len() - 1].iter().any(|p| *p < 1.0), "{v:?}");
    }

    #[tokio::test]
    async fn zero_duration_reports_only_final() {
        assert_eq!(collect_progress(2, 0.0).await, vec![1.0]);
    }

    #[tokio::test]
    async fn local_file_end_to_end_is_16k_mono() {
        let d = tempfile::tempdir().unwrap();
        let input = d.path().join("in.wav");
        make_sine(&input);
        let out = d.path().join("sub/out.wav");
        download_audio(
            input.to_str().unwrap(),
            &session(),
            &out,
            2.0,
            |_| {},
            CancellationToken::new(),
        )
        .await
        .unwrap();
        let spec = hound::WavReader::open(&out).unwrap().spec();
        assert_eq!((spec.sample_rate, spec.channels), (16000, 1));
        assert!(!tmp_path(&out).exists());
    }

    #[tokio::test]
    async fn missing_input_fails_and_leaves_no_files() {
        let d = tempfile::tempdir().unwrap();
        let out = d.path().join("o.wav");
        let r = download_audio(
            "/nonexistent.wav",
            &session(),
            &out,
            1.0,
            |_| {},
            CancellationToken::new(),
        )
        .await;
        assert!(matches!(r, Err(PanoptoError::Api(_))));
        assert!(!tmp_path(&out).exists() && !out.exists());
    }

    #[tokio::test]
    async fn cancel_kills_ffmpeg_promptly() {
        let d = tempfile::tempdir().unwrap();
        let slow = Slow::new(d.path(), 600);
        let out = d.path().join("o.wav");
        let c = CancellationToken::new();
        let c2 = c.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            c2.cancel();
        });
        let start = std::time::Instant::now();
        let r = download_audio(
            slow.fifo.to_str().unwrap(),
            &session(),
            &out,
            600.0,
            |_| {},
            c,
        )
        .await;
        assert!(matches!(r, Err(PanoptoError::Cancelled)), "{r:?}");
        assert!(start.elapsed() < std::time::Duration::from_secs(3));
        assert!(!tmp_path(&out).exists() && !out.exists());
    }
}
