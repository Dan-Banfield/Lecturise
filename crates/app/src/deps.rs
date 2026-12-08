//! Startup check for external programs the app shells out to.

use std::process::{Command, Stdio};

use crate::settings::Settings;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DepStatus {
    pub name: &'static str,
    pub ok: bool,
    pub fix: &'static str,
}

fn runs(program: &std::ffi::OsStr, arg: &str) -> bool {
    Command::new(program)
        .arg(arg)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

pub fn check_deps(settings: &Settings) -> Vec<DepStatus> {
    vec![
        DepStatus {
            name: "ffmpeg",
            ok: runs("ffmpeg".as_ref(), "-version"),
            fix: "Install ffmpeg (for example `sudo pacman -S ffmpeg`) and make sure it is on your PATH.",
        },
        DepStatus {
            name: "claude",
            ok: runs(settings.claude_bin.as_os_str(), "--version"),
            fix: "Install the Claude Code CLI and sign in, or set the correct claude path in Settings.",
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_binary_reported() {
        let settings = Settings {
            claude_bin: "/nonexistent".into(),
            ..Settings::default()
        };
        let claude = check_deps(&settings)
            .into_iter()
            .find(|d| d.name == "claude")
            .unwrap();
        assert!(!claude.ok);
        assert!(claude.fix.contains("claude"));
    }
}
