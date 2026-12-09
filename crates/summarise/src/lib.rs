//! Multi-pass study-document generation with the local `claude` CLI.

mod coverage;
mod outline;
mod pipeline;
mod prompts;
mod runner;
mod sections;

pub use coverage::{COVERAGE_SCHEMA, Coverage, CoverageIssue, coverage};
pub use outline::{OUTLINE_SCHEMA, Outline, OutlineSection, PrimerPlan, Term, outline};
pub use pipeline::{
    CLOSING_FILE, COVERAGE_FILE, GenEvent, GenStore, OUTLINE_FILE, PRIMERS_FILE, SECTION_PREFIX,
    assemble, generate,
};
pub use prompts::STYLE_GUIDE;
pub use runner::{AgyRunner, ClaudeRequest, CliRunner, GeminiRunner, Runner};
pub use sections::{primers, section};

use library::Segment;

/// Everything a generation run needs to know about one lecture.
#[derive(Debug, Clone)]
pub struct GenContext {
    pub title: String,
    pub course: String,
    pub date: String,
    pub source: String,
    pub duration: String,
    /// Reader background level, goes into every prompt.
    pub background: String,
    /// Language the document is written in, e.g. "English".
    pub language: String,
    /// Paragraphed transcript with `[mm:ss]` markers.
    pub transcript_txt: String,
    pub segments: Vec<Segment>,
}

#[derive(Debug, thiserror::Error)]
pub enum SummariseError {
    #[error("Claude CLI not found — install Claude Code and sign in")]
    ClaudeMissing,
    #[error("Claude failed: {0}")]
    Claude(String),
    #[error("Gemini CLI not found — install the Gemini CLI and sign in")]
    GeminiMissing,
    #[error("Gemini failed: {0}")]
    Gemini(String),
    #[error("Antigravity CLI (agy) not found — install Antigravity CLI and sign in")]
    AgyMissing,
    #[error("Antigravity failed: {0}")]
    Agy(String),
    #[error("unusable response from model: {0}")]
    BadResponse(String),
    #[error("generated document is invalid: {}", format_issues(.0))]
    InvalidLmd(Vec<lmd::Issue>),
    #[error("cancelled")]
    Cancelled,
    #[error("storage error: {0}")]
    Io(#[from] std::io::Error),
}

fn format_issues(issues: &[lmd::Issue]) -> String {
    issues.iter().map(|i| format!("line {}: {}", i.line, i.message)).collect::<Vec<_>>().join("; ")
}

#[cfg(test)]
mod testutil {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    type Handler = Box<dyn Fn(&ClaudeRequest) -> String + Send + Sync>;

    /// Canned responses (queue, or a router closure) plus a record of every request.
    pub struct FakeRunner {
        queue: Mutex<VecDeque<String>>,
        handler: Option<Handler>,
        pub requests: Mutex<Vec<ClaudeRequest>>,
    }

    impl FakeRunner {
        pub fn queue(responses: &[&str]) -> Self {
            Self {
                queue: Mutex::new(responses.iter().map(|s| s.to_string()).collect()),
                handler: None,
                requests: Mutex::default(),
            }
        }

        pub fn routed(f: impl Fn(&ClaudeRequest) -> String + Send + Sync + 'static) -> Self {
            Self { queue: Mutex::default(), handler: Some(Box::new(f)), requests: Mutex::default() }
        }

        pub fn recorded(&self) -> Vec<ClaudeRequest> {
            self.requests.lock().unwrap().clone()
        }
    }

    impl Runner for FakeRunner {
        async fn run(&self, req: ClaudeRequest) -> Result<String, SummariseError> {
            let reply = match &self.handler {
                Some(h) => h(&req),
                None => self
                    .queue
                    .lock()
                    .unwrap()
                    .pop_front()
                    .ok_or_else(|| SummariseError::Claude("fake runner queue empty".into()))?,
            };
            self.requests.lock().unwrap().push(req);
            Ok(reply)
        }
    }

    pub fn ctx() -> GenContext {
        GenContext {
            title: "Hash \"Tables\"".into(),
            course: "CSC2000".into(),
            date: "2026-10-01".into(),
            source: "https://example.test/v".into(),
            duration: "50:00".into(),
            background: "Second-year Computer Science undergraduate".into(),
            language: "English".into(),
            transcript_txt: "[00:00] Hello.\n[01:00] Hashing maps keys to buckets.".into(),
            segments: vec![
                seg(0, 20_000, "intro"),
                seg(20_000, 60_000, "early"),
                seg(100_000, 140_000, "middle one"),
                seg(150_000, 200_000, "middle two"),
                seg(250_000, 290_000, "late"),
                seg(400_000, 440_000, "outro"),
            ],
        }
    }

    fn seg(start_ms: i64, end_ms: i64, text: &str) -> Segment {
        Segment { start_ms, end_ms, text: text.into() }
    }

    pub const MCQ: &str = r#"{"question":"Q?","options":["a","b"],"answer":1,"explanations":["no","yes"]}"#;

    pub fn outline_json(sections: usize) -> String {
        let secs: Vec<String> = (0..sections)
            .map(|i| {
                format!(
                    r#"{{"title":"Part {i}","start":"{}:00","end":"{}:00","key_points":["point {i}"]}}"#,
                    i * 2,
                    i * 2 + 2
                )
            })
            .collect();
        format!(
            r#"{{"sections":[{}],"primers":[{{"topic":"Modular arithmetic","why_needed":"hash maths"}}],"glossary":[{{"term":"bucket","plain":"a slot"}}],"pretest":[{MCQ}]}}"#,
            secs.join(",")
        )
    }

    pub fn section_lmd(i: usize) -> String {
        format!("## Part {i} [{}:00]\n\nText {i}.\n\n```widget:quiz\n{MCQ}\n```\n", i * 2)
    }

    pub const PRIMERS_LMD: &str = "Intro text.\n\n```widget:primer\n{\"title\":\"Mod\",\"body\":\"remainder\"}\n```\n";
    pub const CLOSING_LMD: &str = "## Check yourself\n\n```widget:mixed\n{\"questions\":[{\"question\":\"Q?\",\"options\":[\"a\",\"b\"],\"answer\":1,\"explanations\":[\"no\",\"yes\"]}]}\n```\n\n```widget:flashcards\n{\"cards\":[{\"id\":\"c1\",\"front\":\"f\",\"back\":\"b\"}]}\n```\n";
}
