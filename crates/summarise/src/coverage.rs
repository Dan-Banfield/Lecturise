use serde::{Deserialize, Serialize};

use crate::prompts::analyst_system;
use crate::{ClaudeRequest, GenContext, Runner, SummariseError};

/// Problems found by comparing the assembled document with the transcript.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Coverage {
    /// Substantive lecture points the document leaves out.
    pub missed: Vec<CoverageIssue>,
    /// Claims in the body of the document that the transcript does not support.
    pub unsupported: Vec<CoverageIssue>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CoverageIssue {
    /// Zero-based index into the outline's sections.
    pub section: usize,
    pub detail: String,
}

impl Coverage {
    pub fn is_empty(&self) -> bool {
        self.missed.is_empty() && self.unsupported.is_empty()
    }
}

macro_rules! issue_schema {
    () => {
        r#"{"type":"array","items":{"type":"object","properties":{"section":{"type":"integer","minimum":0},"detail":{"type":"string"}},"required":["section","detail"],"additionalProperties":false}}"#
    };
}

/// JSON Schema for the coverage pass.
pub const COVERAGE_SCHEMA: &str = concat!(
    r#"{"type":"object","properties":{"missed":"#,
    issue_schema!(),
    r#","unsupported":"#,
    issue_schema!(),
    r#"},"required":["missed","unsupported"],"additionalProperties":false}"#
);

const ROLE: &str = "You are a strict fact-checker comparing a study document with the lecture \
    transcript it was written from. You return only the requested JSON.";

const TASK: &str = "TASK: coverage check\n\n\
    Compare the DOCUMENT with the TRANSCRIPT. The document's lecture sections are its level-2 \
    headings that carry a [mm:ss] timestamp, numbered from 0 in order (ignore other headings and \
    the introduction, primers and closing).\n\n\
    - missed: substantive points the lecturer made (definitions, claims, results, examples, \
    warnings, exam advice) that the document leaves out or gets materially wrong. Give the number \
    of the section where each belongs and a one-sentence detail saying exactly what is missing.\n\
    - unsupported: factual claims in the lecture sections that go beyond or contradict what the \
    lecture says: new facts, results, definitions or comparisons presented as lecture content. \
    Illustrative examples, analogies, worked numbers and practice questions that apply the \
    lecture's own facts are allowed and must NOT be flagged, nor should helpful framing. Primers \
    are allowed to go beyond the lecture, so ignore them. Give the section number and quote or \
    describe the claim.\n\n\
    Report only real problems, not style or wording. Return empty lists when there are none.\n\n";

/// Coverage pass: missed points and unsupported claims per section.
pub async fn coverage<R: Runner>(
    r: &R,
    ctx: &GenContext,
    document: &str,
) -> Result<Coverage, SummariseError> {
    let req = ClaudeRequest {
        system: analyst_system(ctx, ROLE),
        stdin: format!("{TASK}TRANSCRIPT:\n{}\n\nDOCUMENT:\n{document}", ctx.transcript_txt),
        json_schema: Some(COVERAGE_SCHEMA.to_string()),
    };
    let raw = r.run(req).await?;
    serde_json::from_str(raw.trim())
        .map_err(|e| SummariseError::BadResponse(format!("coverage report is not valid JSON: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{FakeRunner, ctx};

    #[test]
    fn schemas_are_valid_json() {
        for s in [COVERAGE_SCHEMA, crate::OUTLINE_SCHEMA] {
            serde_json::from_str::<serde_json::Value>(s).unwrap();
        }
    }

    #[tokio::test]
    async fn coverage_parses_and_sends_both_texts() {
        let r = FakeRunner::queue(&[
            r#"{"missed":[{"section":1,"detail":"load factor"}],"unsupported":[]}"#,
        ]);
        let c = coverage(&r, &ctx(), "THE DOC").await.unwrap();
        assert_eq!(c.missed, vec![CoverageIssue { section: 1, detail: "load factor".into() }]);
        let req = &r.recorded()[0];
        assert!(req.stdin.contains("THE DOC") && req.stdin.contains("Hashing maps keys"));
        assert!(req.json_schema.as_deref().unwrap().contains("unsupported"));
    }

    #[tokio::test]
    async fn bad_coverage_json_is_a_bad_response() {
        let r = FakeRunner::queue(&["{}"]);
        assert!(matches!(coverage(&r, &ctx(), "d").await, Err(SummariseError::BadResponse(_))));
    }
}
