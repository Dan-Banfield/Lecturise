use crate::PanoptoError;
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::Path;

pub const AUTH_COOKIE: &str = ".ASPXAUTH";

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredCookie {
    pub name: String,
    pub value: String,
    pub domain: String,
    pub path: String,
    pub secure: bool,
    pub expires: Option<i64>,
}

impl std::fmt::Debug for StoredCookie {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StoredCookie")
            .field("name", &self.name)
            .field("value", &"<redacted>")
            .field("domain", &self.domain)
            .finish_non_exhaustive()
    }
}

/// Cookies captured from the SSO webview. Deliberately not `Debug`-printable
/// with values: never log this.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub host: String,
    pub cookies: Vec<StoredCookie>,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("host", &self.host)
            .field("cookies", &self.cookies.len())
            .finish()
    }
}

impl Session {
    pub fn load(path: &Path) -> Result<Option<Session>, PanoptoError> {
        match fs::read(path) {
            // Parse errors can quote cookie values; never forward them.
            Ok(b) => serde_json::from_slice(&b)
                .map(Some)
                .map_err(|_| PanoptoError::CorruptSession),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// Atomic write; the temp file is created 0600 so it is never world-readable.
    pub fn save(&self, path: &Path) -> Result<(), PanoptoError> {
        let bytes = serde_json::to_vec_pretty(self)?;
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".tmp");
        let tmp = Path::new(&tmp);
        let mut f = create_private(tmp)?;
        f.write_all(&bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(tmp, path)?;
        Ok(())
    }

    pub fn cookie_header(&self) -> String {
        self.cookies
            .iter()
            .map(|c| format!("{}={}", c.name, c.value))
            .collect::<Vec<_>>()
            .join("; ")
    }

    pub fn has_auth_cookie(&self) -> bool {
        self.cookies.iter().any(|c| c.name == AUTH_COOKIE)
    }
}

#[cfg(unix)]
fn create_private(p: &Path) -> std::io::Result<File> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let f = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(p)?;
    // Enforce even if a stale tmp file existed with looser permissions.
    f.set_permissions(fs::Permissions::from_mode(0o600))?;
    Ok(f)
}

#[cfg(not(unix))]
fn create_private(p: &Path) -> std::io::Result<File> {
    File::create(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sess() -> Session {
        let c = |n: &str, v: &str| StoredCookie {
            name: n.into(),
            value: v.into(),
            domain: "x.panopto.eu".into(),
            path: "/".into(),
            secure: true,
            expires: None,
        };
        Session {
            host: "https://x.panopto.eu".into(),
            cookies: vec![c("a", "1"), c("b", "2")],
        }
    }

    #[test]
    fn cookie_header_format() {
        assert_eq!(sess().cookie_header(), "a=1; b=2");
        assert!(!sess().has_auth_cookie());
    }

    #[test]
    fn roundtrip_and_missing() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("session.json");
        assert!(Session::load(&p).unwrap().is_none());
        sess().save(&p).unwrap();
        assert_eq!(Session::load(&p).unwrap().unwrap(), sess());
    }

    #[test]
    fn corrupt_session_error_has_no_secret() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("session.json");
        fs::write(
            &p,
            r#"{"host":"h","cookies":[{"name":"a","value":"SECRETVAL","domain":"d","path":"/","secure":true,"expires":"SECRETVAL"}]}"#,
        )
        .unwrap();
        let e = Session::load(&p).unwrap_err();
        assert!(!e.to_string().contains("SECRETVAL"));
        assert!(!format!("{e:?}").contains("SECRETVAL"));
    }

    #[cfg(unix)]
    #[test]
    fn session_file_is_0600() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("session.json");
        sess().save(&p).unwrap();
        assert_eq!(
            fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}
