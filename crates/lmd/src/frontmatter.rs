use serde::{Deserialize, Serialize};

/// Fatal document errors.
#[derive(Debug, thiserror::Error)]
pub enum LmdError {
    #[error("missing front matter: document must start with a `+++` line")]
    MissingFrontMatter,
    #[error("unterminated front matter: no closing `+++` line")]
    UnterminatedFrontMatter,
    #[error("invalid front matter: {0}")]
    InvalidFrontMatter(#[from] toml::de::Error),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FrontMatter {
    pub title: String,
    pub course: String,
    pub date: String,
    pub source: String,
    pub duration: String,
}

/// Splits `src` into front matter and the byte offset where the body starts.
pub(crate) fn split(src: &str) -> Result<(FrontMatter, usize), LmdError> {
    let first = src.lines().next().ok_or(LmdError::MissingFrontMatter)?;
    if first.trim_end() != "+++" {
        return Err(LmdError::MissingFrontMatter);
    }
    let start = src.find('\n').map_or(src.len(), |i| i + 1);
    let mut pos = start;
    for line in src[start..].split_inclusive('\n') {
        if line.trim_end() == "+++" {
            let front = toml::from_str(&src[start..pos])?;
            return Ok((front, pos + line.len()));
        }
        pos += line.len();
    }
    Err(LmdError::UnterminatedFrontMatter)
}
