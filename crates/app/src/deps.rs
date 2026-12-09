//! Startup check for external programs the app shells out to.

use std::process::{Command, Stdio};

use crate::settings::{LlmProvider, Settings};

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
    let llm_dep = match settings.llm_provider {
        LlmProvider::Claude => DepStatus {
            name: "claude",
            ok: runs(settings.claude_bin.as_os_str(), "--version"),
            fix: "Install the Claude Code CLI and sign in, or set the correct claude path in Settings.",
        },
        LlmProvider::Gemini => DepStatus {
            name: "gemini",
            ok: runs(settings.gemini_bin.as_os_str(), "--version"),
            fix: "Install the Gemini CLI and sign in, or set the correct gemini path in Settings.",
        },
        LlmProvider::Antigravity => DepStatus {
            name: "agy",
            ok: runs(settings.agy_bin.as_os_str(), "--version"),
            fix: "Install the Antigravity CLI (`agy`) and sign in, or set the correct agy path in Settings.",
        },
    };
    vec![
        DepStatus {
            name: "ffmpeg",
            ok: runs("ffmpeg".as_ref(), "-version"),
            fix: "Install ffmpeg (for example `sudo pacman -S ffmpeg`) and make sure it is on your PATH.",
        },
        llm_dep,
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

    #[test]
    fn gemini_provider_checks_gemini_binary() {
        let settings = Settings {
            llm_provider: LlmProvider::Gemini,
            claude_bin: "/nonexistent-claude".into(),
            gemini_bin: "/nonexistent-gemini".into(),
            ..Settings::default()
        };
        let deps = check_deps(&settings);
        assert!(deps.iter().all(|d| d.name != "claude"));
        let gemini = deps.into_iter().find(|d| d.name == "gemini").unwrap();
        assert!(!gemini.ok);
        assert!(gemini.fix.contains("gemini"));
    }

    #[test]
    fn antigravity_provider_checks_agy_binary() {
        let settings = Settings {
            llm_provider: LlmProvider::Antigravity,
            claude_bin: "/nonexistent-claude".into(),
            agy_bin: "/nonexistent-agy".into(),
            ..Settings::default()
        };
        let deps = check_deps(&settings);
        assert!(deps.iter().all(|d| d.name != "claude"));
        let agy = deps.into_iter().find(|d| d.name == "agy").unwrap();
        assert!(!agy.ok);
        assert!(agy.fix.contains("agy"));
    }
}
