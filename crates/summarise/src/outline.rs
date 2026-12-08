use serde::{Deserialize, Serialize};

use crate::prompts::analyst_system;
use crate::sections::{format_mmss, parse_mmss, validate_fragment};
use crate::{ClaudeRequest, GenContext, Runner, SummariseError};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Outline {
    pub sections: Vec<OutlineSection>,
    #[serde(default)]
    pub primers: Vec<PrimerPlan>,
    #[serde(default)]
    pub glossary: Vec<Term>,
    /// 2 to 3 guess-first questions for the top of the document.
    #[serde(default)]
    pub pretest: Vec<lmd::Mcq>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutlineSection {
    pub title: String,
    /// Start of the transcript range, `mm:ss`.
    pub start: String,
    pub end: String,
    pub key_points: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PrimerPlan {
    pub topic: String,
    pub why_needed: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Term {
    pub term: String,
    pub plain: String,
}

macro_rules! mcq_schema {
    () => {
        r#"{"type":"object","properties":{"question":{"type":"string"},"options":{"type":"array","items":{"type":"string"},"minItems":2,"maxItems":6},"answer":{"type":"integer","minimum":0},"explanations":{"type":"array","items":{"type":"string"},"minItems":2,"maxItems":6}},"required":["question","options","answer","explanations"],"additionalProperties":false}"#
    };
}

/// JSON Schema for the outline pass (kept in step with [`Outline`] by a test).
pub const OUTLINE_SCHEMA: &str = concat!(
    r#"{"type":"object","properties":{"sections":{"type":"array","minItems":1,"items":{"type":"object","properties":{"title":{"type":"string"},"start":{"type":"string","pattern":"^[0-9]+:[0-5][0-9]$"},"end":{"type":"string","pattern":"^[0-9]+:[0-5][0-9]$"},"key_points":{"type":"array","items":{"type":"string"}}},"required":["title","start","end","key_points"],"additionalProperties":false}},"primers":{"type":"array","items":{"type":"object","properties":{"topic":{"type":"string"},"why_needed":{"type":"string"}},"required":["topic","why_needed"],"additionalProperties":false}},"glossary":{"type":"array","items":{"type":"object","properties":{"term":{"type":"string"},"plain":{"type":"string"}},"required":["term","plain"],"additionalProperties":false}},"pretest":{"type":"array","minItems":2,"maxItems":3,"items":"#,
    mcq_schema!(),
    r#"}},"required":["sections","primers","glossary","pretest"],"additionalProperties":false}"#
);

const ROLE: &str = "You plan study documents. You read a lecture transcript and return only the \
    requested JSON, with no commentary.";

const TASK: &str = "TASK: outline\n\n\
    Read the transcript below and plan the study document.\n\n\
    - sections: the lecture split into consecutive sections in lecture order, covering the whole \
    lecture from the first substantive minute to the last, with no overlaps. Aim for a section per \
    topic, typically one every 5 to 15 minutes. Each has a short title, a start and end as mm:ss \
    taken from the transcript's [mm:ss] markers, and key_points: every substantive point the \
    lecturer made in that range (definitions, claims, results, examples, warnings, exam advice), \
    each one a complete short sentence. Do not add anything the lecturer did not say.\n\
    - primers: topics the reader, at the stated background level, probably lacks but needs to \
    follow the lecture, each with why_needed. Return an empty list if there are none. Do not list \
    things a reader at that level should already know.\n\
    - glossary: the technical terms the lecture uses that deserve a plain-words explanation, with \
    a short plain explanation of each, taken from how the lecturer used them.\n\
    - pretest: 2 or 3 multiple-choice questions that probe the main ideas of the lecture, meant \
    to be attempted before reading. Each has options, a zero-based answer index and one \
    explanation per option.\n\n\
    TRANSCRIPT:\n";

/// Outline pass: sections, primer plan, glossary and pretest questions.
pub async fn outline<R: Runner>(r: &R, ctx: &GenContext) -> Result<Outline, SummariseError> {
    let req = ClaudeRequest {
        system: analyst_system(ctx, ROLE),
        stdin: format!("{TASK}{}", ctx.transcript_txt),
        json_schema: Some(OUTLINE_SCHEMA.to_string()),
    };
    let raw = r.run(req).await?;
    let mut outline: Outline = serde_json::from_str(raw.trim())
        .map_err(|e| SummariseError::BadResponse(format!("outline is not valid JSON: {e}")))?;
    if outline.sections.is_empty() {
        return Err(SummariseError::BadResponse("outline has no sections".into()));
    }
    for s in &mut outline.sections {
        if let (Some(a), Some(b)) = (parse_mmss(&s.start), parse_mmss(&s.end))
            && b <= a
        {
            s.end = format_mmss(a + 60_000);
        }
    }
    if !outline.pretest.is_empty() {
        let issues = validate_fragment(&crate::pipeline::pretest_block(&outline.pretest));
        if !issues.is_empty() {
            return Err(SummariseError::InvalidLmd(issues));
        }
    }
    Ok(outline)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{FakeRunner, ctx, outline_json};

    #[test]
    fn schema_is_valid_json_and_requires_pretest() {
        let v: serde_json::Value = serde_json::from_str(OUTLINE_SCHEMA).unwrap();
        assert_eq!(v["properties"]["pretest"]["items"]["required"][0], "question");
        assert!(v["required"].as_array().unwrap().iter().any(|k| k == "pretest"));
    }

    #[tokio::test]
    async fn outline_parses_and_sends_schema_and_transcript() {
        let r = FakeRunner::queue(&[&outline_json(2)]);
        let o = outline(&r, &ctx()).await.unwrap();
        assert_eq!(o.sections.len(), 2);
        assert_eq!(o.pretest.len(), 1);
        let reqs = r.recorded();
        assert!(reqs[0].stdin.contains("Hashing maps keys"));
        assert!(reqs[0].json_schema.as_deref().unwrap().contains("\"pretest\""));
    }

    #[tokio::test]
    async fn outline_rejects_empty_and_garbage() {
        let r = FakeRunner::queue(&[r#"{"sections":[]}"#, "not json"]);
        assert!(matches!(outline(&r, &ctx()).await, Err(SummariseError::BadResponse(_))));
        assert!(matches!(outline(&r, &ctx()).await, Err(SummariseError::BadResponse(_))));
    }

    #[tokio::test]
    async fn outline_repairs_inverted_range() {
        let bad = outline_json(1).replace(r#""start":"0:00","end":"2:00""#, r#""start":"5:00","end":"5:00""#);
        let r = FakeRunner::queue(&[&bad]);
        let o = outline(&r, &ctx()).await.unwrap();
        assert_eq!((o.sections[0].start.as_str(), o.sections[0].end.as_str()), ("5:00", "06:00"));
    }

    #[tokio::test]
    async fn outline_rejects_invalid_pretest_question() {
        let bad = outline_json(1).replace(r#""answer":1"#, r#""answer":9"#);
        let r = FakeRunner::queue(&[&bad]);
        assert!(matches!(outline(&r, &ctx()).await, Err(SummariseError::InvalidLmd(_))));
    }
}
