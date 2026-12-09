use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::TranscribeError;

#[derive(Debug, Clone, Copy)]
pub struct ModelSpec {
    pub name: &'static str,
    pub file: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
    pub size_bytes: u64,
}

pub const LARGE_V3_TURBO_Q5: ModelSpec = ModelSpec {
    name: "large-v3-turbo-q5_0",
    file: "ggml-large-v3-turbo-q5_0.bin",
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-large-v3-turbo-q5_0.bin",
    sha256: "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2",
    size_bytes: 574_041_195,
};

pub const SMALL_EN_Q5_1: ModelSpec = ModelSpec {
    name: "small.en-q5_1",
    file: "ggml-small.en-q5_1.bin",
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-small.en-q5_1.bin",
    sha256: "bfdff4894dcb76bbf647d56263ea2a96645423f1669176f4844a1bf8e478ad30",
    size_bytes: 190_098_681,
};

pub const TINY: ModelSpec = ModelSpec {
    name: "tiny",
    file: "ggml-tiny.bin",
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-tiny.bin",
    sha256: "be07e048e1e599ad46341c8d2a135645097a538221678b7acdd1b1919c6e1b21",
    size_bytes: 77_691_713,
};

impl ModelSpec {
    /// English-only models (`*.en`) cannot transcribe other languages.
    pub fn english_only(&self) -> bool {
        self.name.contains(".en")
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn hash_file(path: &Path) -> std::io::Result<String> {
    let mut f = File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex(&h.finalize()))
}

/// Ensure `spec` is present in `dir`, downloading and verifying if needed.
/// `on_progress` receives a fraction in `0.0..=1.0` (nothing if the length is unknown
/// until completion, when it receives `1.0`).
pub async fn ensure_model(
    spec: &ModelSpec,
    dir: &Path,
    on_progress: impl Fn(f32) + Send,
) -> Result<PathBuf, TranscribeError> {
    ensure_model_with(spec, dir, on_progress, CONNECT_TIMEOUT, READ_TIMEOUT).await
}

const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const READ_TIMEOUT: Duration = Duration::from_secs(60);

async fn ensure_model_with(
    spec: &ModelSpec,
    dir: &Path,
    on_progress: impl Fn(f32) + Send,
    connect_timeout: Duration,
    read_timeout: Duration,
) -> Result<PathBuf, TranscribeError> {
    fs::create_dir_all(dir)?;
    let path = dir.join(spec.file);
    let marker = dir.join(format!("{}.verified", spec.file));

    if fs::metadata(&path).is_ok_and(|m| m.len() == spec.size_bytes) {
        if marker.exists() {
            return Ok(path);
        }
        let p = path.clone();
        let actual = tokio::task::spawn_blocking(move || hash_file(&p))
            .await
            .map_err(|e| TranscribeError::Task(e.to_string()))??;
        if actual == spec.sha256 {
            fs::write(&marker, b"")?;
            return Ok(path);
        }
    }

    let part = dir.join(format!("{}.part", spec.file));
    let result = download(spec, &part, &on_progress, connect_timeout, read_timeout).await;
    if let Err(e) = result {
        let _ = fs::remove_file(&part);
        return Err(match e {
            TranscribeError::Http(e) if e.is_timeout() => TranscribeError::DownloadTimeout,
            e => e,
        });
    }
    fs::rename(&part, &path)?;
    fs::write(&marker, b"")?;
    Ok(path)
}

async fn download(
    spec: &ModelSpec,
    part: &Path,
    on_progress: &(impl Fn(f32) + Send),
    connect_timeout: Duration,
    read_timeout: Duration,
) -> Result<(), TranscribeError> {
    let client = reqwest::Client::builder()
        .connect_timeout(connect_timeout)
        .read_timeout(read_timeout)
        .build()?;
    let mut resp = client.get(spec.url).send().await?.error_for_status()?;
    let total = resp.content_length().filter(|&n| n > 0);
    let mut file = File::create(part)?;
    let mut hasher = Sha256::new();
    let mut done: u64 = 0;
    while let Some(chunk) = resp.chunk().await? {
        hasher.update(&chunk);
        file.write_all(&chunk)?;
        done += chunk.len() as u64;
        if let Some(total) = total {
            on_progress((done as f32 / total as f32).min(1.0));
        }
    }
    file.sync_all()?;
    let actual = hex(&hasher.finalize());
    if actual != spec.sha256 {
        return Err(TranscribeError::HashMismatch {
            expected: spec.sha256.to_string(),
            actual,
        });
    }
    on_progress(1.0);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn english_only_follows_the_en_suffix() {
        assert!(SMALL_EN_Q5_1.english_only());
        assert!(!LARGE_V3_TURBO_Q5.english_only());
        assert!(!TINY.english_only());
        assert_eq!(SMALL_EN_Q5_1.file, "ggml-small.en-q5_1.bin");
    }

    #[tokio::test]
    async fn hash_mismatch_deletes_part() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = listener.accept() {
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf);
                let body = b"definitely not a whisper model";
                let _ = write!(
                    s,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = s.write_all(body);
            }
        });
        let url: &'static str = Box::leak(format!("http://{addr}/m.bin").into_boxed_str());
        let spec = ModelSpec {
            name: "bad",
            file: "m.bin",
            url,
            sha256: TINY.sha256,
            size_bytes: 30,
        };
        let dir = tempfile::tempdir().unwrap();
        let err = ensure_model(&spec, dir.path(), |_| {}).await.unwrap_err();
        assert!(matches!(err, TranscribeError::HashMismatch { .. }), "{err}");
        assert!(!dir.path().join("m.bin.part").exists());
        assert!(!dir.path().join("m.bin").exists());
    }

    #[tokio::test]
    async fn stalled_download_times_out_and_removes_part() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = listener.accept() {
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf);
                let _ = write!(
                    s,
                    "HTTP/1.1 200 OK\r\nContent-Length: 1000\r\nConnection: close\r\n\r\nabc"
                );
                let _ = s.flush();
                std::thread::sleep(Duration::from_secs(5));
            }
        });
        let url: &'static str = Box::leak(format!("http://{addr}/m.bin").into_boxed_str());
        let spec = ModelSpec {
            name: "stall",
            file: "m.bin",
            url,
            sha256: TINY.sha256,
            size_bytes: 1000,
        };
        let dir = tempfile::tempdir().unwrap();
        let t = std::time::Instant::now();
        let err = ensure_model_with(
            &spec,
            dir.path(),
            |_| {},
            Duration::from_millis(300),
            Duration::from_millis(300),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, TranscribeError::DownloadTimeout), "{err}");
        assert!(t.elapsed() < Duration::from_secs(4));
        assert!(!dir.path().join("m.bin.part").exists());
    }
}
