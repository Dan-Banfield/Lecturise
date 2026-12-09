//! User settings persisted at `~/.config/lecturise/settings.toml`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const DEFAULT_HOST: &str = "https://newcastle.cloud.panopto.eu";
pub const DEFAULT_BACKGROUND: &str =
    "Second-year Computer Science undergraduate (Newcastle University)";
pub const MODEL_DEFAULT: &str = "small.en-q5_1";
pub const MODEL_TURBO: &str = "large-v3-turbo-q5_0";
pub const MODEL_TINY: &str = "tiny";

#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    #[error("could not read settings: {0}")]
    Io(#[from] std::io::Error),
    #[error("settings file is corrupt: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("could not encode settings: {0}")]
    Encode(#[from] toml::ser::Error),
    #[error("no config directory available on this system")]
    NoConfigDir,
}

/// Which colour scheme the app uses. `System` follows the operating system.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeMode {
    /// Value for the `data-theme` attribute; `None` leaves the choice to the system.
    pub fn attr(self) -> Option<&'static str> {
        match self {
            Self::System => None,
            Self::Light => Some("light"),
            Self::Dark => Some("dark"),
        }
    }

    pub fn value(self) -> &'static str {
        self.attr().unwrap_or("system")
    }

    pub fn from_value(v: &str) -> Self {
        match v {
            "light" => Self::Light,
            "dark" => Self::Dark,
            _ => Self::System,
        }
    }
}

/// Which LLM CLI generates study documents.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LlmProvider {
    #[default]
    Claude,
    Gemini,
    Antigravity,
}

impl LlmProvider {
    pub fn value(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Gemini => "gemini",
            Self::Antigravity => "antigravity",
        }
    }

    pub fn from_value(v: &str) -> Self {
        match v {
            "gemini" => Self::Gemini,
            "antigravity" | "agy" => Self::Antigravity,
            _ => Self::Claude,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: ThemeMode,
    pub host: String,
    pub library_root: PathBuf,
    pub language: Option<String>,
    pub doc_language_english: bool,
    pub keep_audio: bool,
    /// `"small.en-q5_1"` (default), `"large-v3-turbo-q5_0"` or `"tiny"`.
    pub whisper_model: String,
    pub background_default: String,
    pub background_per_course: BTreeMap<String, String>,
    pub llm_provider: LlmProvider,
    pub claude_bin: PathBuf,
    pub claude_model: Option<String>,
    pub gemini_bin: PathBuf,
    pub gemini_model: Option<String>,
    pub agy_bin: PathBuf,
    pub agy_model: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: ThemeMode::System,
            host: DEFAULT_HOST.to_string(),
            library_root: dirs::home_dir().unwrap_or_default().join("Lectures"),
            language: None,
            doc_language_english: true,
            keep_audio: false,
            whisper_model: MODEL_DEFAULT.to_string(),
            background_default: DEFAULT_BACKGROUND.to_string(),
            background_per_course: BTreeMap::new(),
            llm_provider: LlmProvider::Claude,
            claude_bin: PathBuf::from("claude"),
            claude_model: None,
            gemini_bin: PathBuf::from("gemini"),
            gemini_model: None,
            agy_bin: PathBuf::from("agy"),
            agy_model: None,
        }
    }
}

/// Replaces a leading `~` with the home directory (`~` alone or `~/...`).
pub fn expand_tilde(p: &Path) -> PathBuf {
    match (p.strip_prefix("~"), dirs::home_dir()) {
        (Ok(rest), Some(home)) => home.join(rest),
        _ => p.to_path_buf(),
    }
}

impl Settings {
    /// Expands `~` in paths so the in-memory settings match what is saved and loaded.
    pub fn normalize(&mut self) {
        self.library_root = expand_tilde(&self.library_root);
        for bin in [&mut self.claude_bin, &mut self.gemini_bin, &mut self.agy_bin] {
            *bin = expand_tilde(bin);
        }
    }

    pub fn path() -> Result<PathBuf, SettingsError> {
        Ok(dirs::config_dir()
            .ok_or(SettingsError::NoConfigDir)?
            .join("lecturise")
            .join("settings.toml"))
    }

    /// Defaults when the file is missing; an error only when it is unreadable or corrupt.
    pub fn load() -> Result<Self, SettingsError> {
        Self::load_from(&Self::path()?)
    }

    pub fn save(&self) -> Result<(), SettingsError> {
        self.save_to(&Self::path()?)
    }

    pub fn load_from(path: &Path) -> Result<Self, SettingsError> {
        match std::fs::read_to_string(path) {
            Ok(text) => {
                let mut s: Self = toml::from_str(&text)?;
                s.normalize();
                Ok(s)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }

    pub fn save_to(&self, path: &Path) -> Result<(), SettingsError> {
        let mut expanded = self.clone();
        expanded.normalize();
        let text = toml::to_string_pretty(&expanded)?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        library::write_atomic(path, text.as_bytes())?;
        Ok(())
    }

    /// Background level for a course: its override, else the default.
    pub fn background_for(&self, course: &str) -> &str {
        self.background_per_course
            .get(course)
            .map_or(self.background_default.as_str(), String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_default_host_and_background() {
        let s = Settings::default();
        assert_eq!(s.host, "https://newcastle.cloud.panopto.eu");
        assert_eq!(
            s.background_default,
            "Second-year Computer Science undergraduate (Newcastle University)"
        );
        assert_eq!(s.whisper_model, "small.en-q5_1");
        assert!(s.library_root.ends_with("Lectures"));
    }

    #[test]
    fn theme_defaults_to_system_and_roundtrips() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("s.toml");
        std::fs::write(&p, "keep_audio = true\n").unwrap();
        assert_eq!(Settings::load_from(&p).unwrap().theme, ThemeMode::System);
        let s = Settings {
            theme: ThemeMode::Dark,
            ..Settings::default()
        };
        s.save_to(&p).unwrap();
        assert!(
            std::fs::read_to_string(&p)
                .unwrap()
                .contains("theme = \"dark\"")
        );
        assert_eq!(Settings::load_from(&p).unwrap().theme, ThemeMode::Dark);
        assert_eq!(ThemeMode::from_value("light"), ThemeMode::Light);
        assert_eq!(ThemeMode::from_value("bogus"), ThemeMode::System);
    }

    #[test]
    fn settings_roundtrip_toml() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("settings.toml");
        let mut s = Settings {
            keep_audio: true,
            language: Some("en".into()),
            claude_model: Some("sonnet".into()),
            whisper_model: MODEL_TINY.into(),
            ..Settings::default()
        };
        s.background_per_course
            .insert("COMP2".into(), "Final year".into());
        s.save_to(&path).unwrap();
        assert_eq!(Settings::load_from(&path).unwrap(), s);
    }

    #[test]
    fn missing_file_gives_defaults_and_corrupt_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        assert_eq!(Settings::load_from(&path).unwrap(), Settings::default());
        std::fs::write(&path, "host = [not toml").unwrap();
        assert!(matches!(
            Settings::load_from(&path),
            Err(SettingsError::Parse(_))
        ));
    }

    #[test]
    fn background_for_override_and_fallback() {
        let mut s = Settings::default();
        s.background_per_course
            .insert("MATH1".into(), "First-year maths".into());
        assert_eq!(s.background_for("MATH1"), "First-year maths");
        assert_eq!(s.background_for("OTHER"), s.background_default);
    }

    #[test]
    fn leading_tilde_in_library_root_is_expanded() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("s.toml");
        std::fs::write(&p, "library_root = \"~/Notes\"\n").unwrap();
        let s = Settings::load_from(&p).unwrap();
        let home = dirs::home_dir().unwrap();
        assert_eq!(s.library_root, home.join("Notes"));
        let s = Settings {
            library_root: "~/Saved".into(),
            ..Settings::default()
        };
        s.save_to(&p).unwrap();
        assert_eq!(
            Settings::load_from(&p).unwrap().library_root,
            home.join("Saved")
        );
        assert_eq!(expand_tilde(Path::new("/a/~b")), Path::new("/a/~b"));
    }

    #[test]
    fn normalize_expands_in_memory_settings() {
        let mut s = Settings {
            library_root: "~/Mem".into(),
            claude_bin: "~/.local/bin/claude".into(),
            ..Settings::default()
        };
        s.normalize();
        assert_eq!(s.library_root, dirs::home_dir().unwrap().join("Mem"));
        assert_eq!(s.claude_bin, dirs::home_dir().unwrap().join(".local/bin/claude"));
        assert_eq!(s.gemini_bin, Path::new("gemini"));
    }

    #[test]
    fn llm_provider_defaults_to_claude_and_roundtrips() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("s.toml");
        std::fs::write(&p, "keep_audio = true\n").unwrap();
        let loaded = Settings::load_from(&p).unwrap();
        assert_eq!(loaded.llm_provider, LlmProvider::Claude);
        assert_eq!(loaded.gemini_bin, PathBuf::from("gemini"));
        assert_eq!(loaded.gemini_model, None);
        assert_eq!(loaded.agy_bin, PathBuf::from("agy"));
        assert_eq!(loaded.agy_model, None);

        let s = Settings {
            llm_provider: LlmProvider::Gemini,
            gemini_bin: PathBuf::from("/usr/local/bin/gemini"),
            gemini_model: Some("gemini-2.5-pro".into()),
            ..Settings::default()
        };
        s.save_to(&p).unwrap();
        let raw = std::fs::read_to_string(&p).unwrap();
        assert!(raw.contains("llm_provider = \"gemini\""));
        assert_eq!(Settings::load_from(&p).unwrap(), s);

        let agy = Settings {
            llm_provider: LlmProvider::Antigravity,
            agy_bin: PathBuf::from("/usr/bin/agy"),
            agy_model: Some("gemini-4-hydrogen-high".into()),
            ..Settings::default()
        };
        agy.save_to(&p).unwrap();
        let raw = std::fs::read_to_string(&p).unwrap();
        assert!(raw.contains("llm_provider = \"antigravity\""));
        assert_eq!(Settings::load_from(&p).unwrap(), agy);

        assert_eq!(LlmProvider::from_value("gemini"), LlmProvider::Gemini);
        assert_eq!(LlmProvider::from_value("antigravity"), LlmProvider::Antigravity);
        assert_eq!(LlmProvider::from_value("agy"), LlmProvider::Antigravity);
        assert_eq!(LlmProvider::from_value("claude"), LlmProvider::Claude);
        assert_eq!(LlmProvider::from_value("bogus"), LlmProvider::Claude);
    }
}
