use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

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

pub const TINY: ModelSpec = ModelSpec {
    name: "tiny",
    file: "ggml-tiny.bin",
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-tiny.bin",
    sha256: "be07e048e1e599ad46341c8d2a135645097a538221678b7acdd1b1919c6e1b21",
    size_bytes: 77_691_713,
};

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
    let result = download(spec, &part, &on_progress).await;
    if result.is_err() {
        let _ = fs::remove_file(&part);
        return result.map(|()| path);
    }
    fs::rename(&part, &path)?;
    fs::write(&marker, b"")?;
    Ok(path)
}

async fn download(
    spec: &ModelSpec,
    part: &Path,
    on_progress: &(impl Fn(f32) + Send),
) -> Result<(), TranscribeError> {
    let mut resp = reqwest::get(spec.url).await?.error_for_status()?;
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
}
