use library::Segment;
use lmd::Issue;
use pulldown_cmark::{Event, Parser, Tag, TagEnd};

use crate::prompts::writer_system;
use crate::{ClaudeRequest, CoverageIssue, GenContext, Outline, Runner, SummariseError};

/// Context either side of a section's range that its transcript slice also includes.
const SLICE_MARGIN_MS: i64 = 30_000;

const WRITER_ROLE: &str = "You write study documents for university students from lecture \
    transcripts, in Lecture Markdown. You reply with the requested Markdown only: no preamble, no \
    closing remarks, and no code fence around the whole reply.";

const FRONT_MATTER: &str =
    "+++\ntitle = \"x\"\ncourse = \"x\"\ndate = \"x\"\nsource = \"x\"\nduration = \"x\"\n+++\n\n";

/// `mm:ss` (minutes may exceed 59) or `h:mm:ss` to milliseconds.
pub(crate) fn parse_mmss(s: &str) -> Option<i64> {
    let parts: Vec<i64> =
        s.trim().split(':').map(|p| p.parse::<i64>().ok().filter(|n| *n >= 0)).collect::<Option<_>>()?;
    let secs = match parts[..] {
        [m, s] if s < 60 => m.checked_mul(60)?.checked_add(s)?,
        [h, m, s] if s < 60 && m < 60 => h.checked_mul(3600)?.checked_add(m * 60 + s)?,
        _ => return None,
    };
    secs.checked_mul(1000)
}

pub(crate) fn format_mmss(ms: i64) -> String {
    let total = ms.max(0) / 1000;
    format!("{:02}:{:02}", total / 60, total % 60)
}

/// Segments overlapping `start_ms..end_ms` widened by 30 s each side, one `[mm:ss] text` per line.
pub(crate) fn transcript_slice(segments: &[Segment], start_ms: i64, end_ms: i64) -> String {
    let (from, to) = (start_ms - SLICE_MARGIN_MS, end_ms + SLICE_MARGIN_MS);
    segments
        .iter()
        .filter(|s| s.end_ms > from && s.start_ms < to)
        .map(|s| format!("[{}] {}", format_mmss(s.start_ms), s.text.trim()))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Removes one fence wrapped around the whole reply (but never a widget fence).
pub(crate) fn strip_wrapping_fence(text: &str) -> String {
    let text = text.trim();
    let Some((first, rest)) = text.split_once('\n') else { return text.to_string() };
    let ticks = first.chars().take_while(|c| *c == '`').count();
    let info = first[ticks..].trim();
    if ticks < 3 || !matches!(info, "" | "lmd" | "markdown" | "md") {
        return text.to_string();
    }
    let rest = rest.trim_end();
    let (body, last) = rest.rsplit_once('\n').unwrap_or(("", rest));
    let closes = last.trim().len() >= ticks && last.trim().chars().all(|c| c == '`');
    if closes { body.trim().to_string() } else { text.to_string() }
}

/// Validates a fragment by wrapping it in dummy front matter; lines refer to the fragment.
pub(crate) fn validate_fragment(fragment: &str) -> Vec<Issue> {
    let offset = FRONT_MATTER.matches('\n').count();
    lmd::validate(&format!("{FRONT_MATTER}{fragment}"))
        .into_iter()
        .map(|i| Issue { line: i.line.saturating_sub(offset).max(1), message: i.message })
        .collect()
}

/// True when the fragment leaves a block open (an unclosed code fence, say) that would swallow the
/// next part of the assembled document. Checked by appending a heading, as the next section adds,
/// and seeing whether it still parses as a heading.
fn leaves_block_open(fragment: &str) -> bool {
    const SENTINEL: &str = "lecturise-fragment-end";
    let src = format!("{fragment}\n\n## {SENTINEL}\n");
    let mut in_heading = false;
    for event in Parser::new(&src) {
        match event {
            Event::Start(Tag::Heading { .. }) => in_heading = true,
            Event::End(TagEnd::Heading(_)) => in_heading = false,
            Event::Text(t) if in_heading && t.as_ref() == SENTINEL => return false,
            _ => {}
        }
    }
    true
}

/// Issues for a fragment: LMD validation, non-empty, no unclosed fence, and (for sections) a
/// leading `## ` heading.
pub(crate) fn check_fragment(fragment: &str, needs_heading: bool) -> Vec<Issue> {
    if fragment.trim().is_empty() {
        return vec![Issue { line: 1, message: "the fragment is empty".into() }];
    }
    let mut issues = Vec::new();
    if needs_heading && !fragment.trim_start().starts_with("## ") {
        issues.push(Issue {
            line: 1,
            message: "the fragment must start with a `## ` section heading".into(),
        });
    }
    issues.extend(validate_fragment(fragment));
    if leaves_block_open(fragment) {
        issues.push(Issue {
            line: fragment.lines().count().max(1),
            message: "the fragment ends inside an unclosed code fence; close every ``` fence".into(),
        });
    }
    issues
}

/// One generation call, with fence stripping, validation, and a single repair call.
async fn produce<R: Runner>(
    r: &R,
    ctx: &GenContext,
    stdin: String,
    needs_heading: bool,
) -> Result<String, SummariseError> {
    let system = writer_system(ctx, WRITER_ROLE);
    let first = r.run(ClaudeRequest { system: system.clone(), stdin, json_schema: None }).await?;
    let fragment = strip_wrapping_fence(&first);
    let issues = check_fragment(&fragment, needs_heading);
    if issues.is_empty() {
        return Ok(fragment);
    }
    let problems: String = issues.iter().map(|i| format!("- line {}: {}\n", i.line, i.message)).collect();
    let stdin = format!(
        "TASK: repair\n\nThe fragment below has widget problems that stop it rendering. Return the \
         whole fragment again with only those problems fixed. Change nothing else.\n\n\
         PROBLEMS:\n{problems}\nFRAGMENT:\n{fragment}"
    );
    let second = r.run(ClaudeRequest { system, stdin, json_schema: None }).await?;
    let repaired = strip_wrapping_fence(&second);
    let issues = check_fragment(&repaired, needs_heading);
    if issues.is_empty() { Ok(repaired) } else { Err(SummariseError::InvalidLmd(issues)) }
}

fn outline_overview(outline: &Outline) -> String {
    outline
        .sections
        .iter()
        .enumerate()
        .map(|(i, s)| format!("{}. {} [{}]\n", i + 1, s.title, s.start))
        .collect()
}

fn glossary_block(outline: &Outline) -> String {
    if outline.glossary.is_empty() {
        return String::new();
    }
    let terms: String = outline.glossary.iter().map(|t| format!("- {}: {}\n", t.term, t.plain)).collect();
    format!("GLOSSARY (explain a term in plain words on first use):\n{terms}\n")
}

fn findings_block(findings: &[CoverageIssue]) -> String {
    if findings.is_empty() {
        return String::new();
    }
    let items: String = findings.iter().map(|f| format!("- {}\n", f.detail)).collect();
    format!(
        "PROBLEMS FOUND IN AN EARLIER DRAFT OF THIS SECTION (each is either a point from the \
         lecture that was missing, or a claim the transcript does not support). Fix all of them:\n{items}\n"
    )
}

/// Writes one section (`index < sections.len()`) or, at `index == sections.len()`, the closing
/// `mixed` and `flashcards` widgets. Returns a validated LMD fragment.
pub async fn section<R: Runner>(
    r: &R,
    ctx: &GenContext,
    outline: &Outline,
    index: usize,
    findings: &[CoverageIssue],
) -> Result<String, SummariseError> {
    let n = outline.sections.len();
    let stdin = match index.cmp(&n) {
        std::cmp::Ordering::Less => section_request(ctx, outline, index, findings),
        std::cmp::Ordering::Equal => closing_request(outline),
        std::cmp::Ordering::Greater => {
            return Err(SummariseError::BadResponse(format!("no section {index} in a {n}-section outline")));
        }
    };
    produce(r, ctx, stdin, true).await
}

fn section_request(ctx: &GenContext, outline: &Outline, index: usize, findings: &[CoverageIssue]) -> String {
    let spec = &outline.sections[index];
    let n = outline.sections.len();
    let slice = match (parse_mmss(&spec.start), parse_mmss(&spec.end)) {
        (Some(a), Some(b)) => transcript_slice(&ctx.segments, a, b),
        _ => String::new(),
    };
    let slice = if slice.trim().is_empty() { ctx.transcript_txt.clone() } else { slice };
    let key_points: String = spec.key_points.iter().map(|p| format!("- {p}\n")).collect();
    let primer_topics: String = outline.primers.iter().map(|p| format!("- {}\n", p.topic)).collect();
    format!(
        "TASK: write section {num} of {n}\n\n\
         Write the study-document section \"{title}\" for transcript range {start} to {end}. Start with \
         the heading `## {title} [{start}]`. Cover every key point below, in lecture order, using only \
         what the transcript says. End the section with the quick-check widgets the style guide \
         requires. Other sections are written separately, so do not summarise the whole lecture or \
         repeat material from them.\n\n\
         ALL SECTIONS OF THE DOCUMENT, IN ORDER:\n{overview}\n\
         KEY POINTS FOR THIS SECTION (cover all):\n{key_points}\n\
         {glossary}\
         PREREQUISITE PRIMERS (written separately at the top of the document; do not repeat them):\n{primers}\n\
         {findings}\
         TRANSCRIPT (this section's range plus 30 seconds either side, for context; stay within the section):\n{slice}",
        num = index + 1,
        title = spec.title,
        start = spec.start,
        end = spec.end,
        overview = outline_overview(outline),
        glossary = glossary_block(outline),
        primers = if primer_topics.is_empty() { "(none)\n".to_string() } else { primer_topics },
        findings = findings_block(findings),
        slice = slice,
    )
}

fn closing_request(outline: &Outline) -> String {
    let points: String = outline
        .sections
        .iter()
        .map(|s| {
            let pts: String = s.key_points.iter().map(|p| format!("  - {p}\n")).collect();
            format!("- {}\n{pts}", s.title)
        })
        .collect();
    format!(
        "TASK: write the closing\n\n\
         Write the end of the document: a level-2 heading `## Check yourself` (with no timestamp), a \
         short one-line lead-in, then exactly two widgets in this order. First a `mixed` widget with 5 \
         to 8 multiple-choice questions that interleave topics from across the whole lecture rather \
         than following section order. Then a `flashcards` widget with one card per key term or fact \
         worth memorising. Base every question and card only on the key points below.\n\n\
         KEY POINTS BY SECTION:\n{points}"
    )
}

/// Writes the introduction and one `primer` widget per planned prerequisite topic.
pub async fn primers<R: Runner>(
    r: &R,
    ctx: &GenContext,
    outline: &Outline,
) -> Result<String, SummariseError> {
    let topics: String = outline
        .primers
        .iter()
        .map(|p| format!("- {}: needed because {}\n", p.topic, p.why_needed))
        .collect();
    let primer_part = if topics.is_empty() {
        "No prerequisite primers are needed: write only the introduction.".to_string()
    } else {
        format!(
            "Then write one `primer` widget for each topic below, in this order, each pitched at the \
             reader's background level, short, and clearly prerequisite material. This is the only part \
             of the document that may use knowledge from outside the lecture.\n\nPRIMER TOPICS:\n{topics}"
        )
    };
    let stdin = format!(
        "TASK: write the introduction and primers\n\n\
         First write a short introduction (two to four sentences, no heading) saying what this lecture \
         covers and what the reader will be able to do after studying it. Base it on the section list \
         below.\n\n{primer_part}\n\nSECTIONS OF THE LECTURE:\n{}",
        outline_overview(outline)
    );
    produce(r, ctx, stdin, false).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{FakeRunner, MCQ, ctx, outline_json, section_lmd};

    fn outline_of(n: usize) -> Outline {
        serde_json::from_str(&outline_json(n)).unwrap()
    }

    #[test]
    fn transcript_slice_respects_range() {
        let c = ctx();
        // Range 100s..200s widens to 70s..230s: keeps the two middle segments only.
        let slice = transcript_slice(&c.segments, 100_000, 200_000);
        assert_eq!(slice, "[01:40] middle one\n[02:30] middle two");
        // The margin pulls in a neighbour that ends 20 s before the range starts.
        let slice = transcript_slice(&c.segments, 80_000, 90_000);
        assert!(slice.contains("early"), "{slice}");
        assert!(!slice.contains("late"));
    }

    #[test]
    fn mmss_round_trip() {
        assert_eq!(parse_mmss("75:30"), Some(4_530_000));
        assert_eq!(parse_mmss("1:15:30"), Some(4_530_000));
        assert_eq!(parse_mmss("nope"), None);
        assert_eq!(format_mmss(4_530_000), "75:30");
    }

    #[tokio::test]
    async fn section_request_uses_slice_key_points_and_findings() {
        let r = FakeRunner::queue(&[&section_lmd(1)]);
        let findings = [CoverageIssue { section: 1, detail: "missed the load factor".into() }];
        section(&r, &ctx(), &outline_of(2), 1, &findings).await.unwrap();
        let req = &r.recorded()[0];
        assert!(req.stdin.contains("write section 2 of 2"));
        assert!(req.stdin.contains("## Part 1 [2:00]"));
        assert!(req.stdin.contains("point 1"));
        assert!(req.stdin.contains("missed the load factor"));
        assert!(req.stdin.contains("bucket: a slot"));
        assert!(req.stdin.contains("middle one") && !req.stdin.contains("outro"));
        assert!(req.system.contains("Second-year Computer Science undergraduate"));
        assert!(req.json_schema.is_none());
    }

    #[tokio::test]
    async fn out_of_range_section_sends_full_transcript() {
        let mut o = outline_of(1);
        o.sections[0].start = "90:00".into();
        o.sections[0].end = "95:00".into();
        let r = FakeRunner::queue(&[&section_lmd(0)]);
        section(&r, &ctx(), &o, 0, &[]).await.unwrap();
        assert!(r.recorded()[0].stdin.contains("Hashing maps keys to buckets"));
    }

    #[tokio::test]
    async fn empty_or_headingless_fragment_goes_to_repair() {
        for bad in ["   \n", "Just text, no heading.\n"] {
            let r = FakeRunner::queue(&[bad, &section_lmd(0)]);
            let out = section(&r, &ctx(), &outline_of(1), 0, &[]).await.unwrap();
            assert!(out.starts_with("## Part 0"));
            assert_eq!(r.recorded().len(), 2);
            assert!(r.recorded()[1].stdin.contains("TASK: repair"));
        }
        let r = FakeRunner::queue(&["", ""]);
        assert!(matches!(
            section(&r, &ctx(), &outline_of(1), 0, &[]).await,
            Err(SummariseError::InvalidLmd(_))
        ));
    }

    #[test]
    fn fragment_ending_inside_a_fence_is_rejected() {
        let open_widget = format!("## Part 0 [0:00]\n\nText.\n\n```widget:quiz\n{MCQ}\n");
        let open_code = "## Part 0 [0:00]\n\n```python\nx = 1\n";
        for f in [open_widget.as_str(), open_code] {
            assert!(check_fragment(f, true).iter().any(|i| i.message.contains("unclosed")), "{f}");
        }
        assert!(check_fragment(&section_lmd(0), true).is_empty());
    }

    #[test]
    fn mmss_rejects_bad_seconds_and_overflow() {
        assert_eq!(parse_mmss("1:75"), None);
        assert_eq!(parse_mmss("99999999999999999:00"), None);
    }

    #[tokio::test]
    async fn section_strips_code_fence() {
        let wrapped = format!("```markdown\n{}```", section_lmd(0));
        let r = FakeRunner::queue(&[&wrapped]);
        let out = section(&r, &ctx(), &outline_of(1), 0, &[]).await.unwrap();
        assert!(out.starts_with("## Part 0"));
        assert!(!out.contains("```markdown") && out.trim_end().ends_with("```"));
        assert_eq!(r.recorded().len(), 1, "a fenced but valid reply needs no repair");
    }

    #[test]
    fn strip_keeps_widget_fences_and_handles_nested_fence() {
        let widget = format!("```widget:quiz\n{MCQ}\n```");
        assert_eq!(strip_wrapping_fence(&widget), widget);
        let nested = format!("````\ntext\n\n{widget}\n````");
        assert_eq!(strip_wrapping_fence(&nested), format!("text\n\n{widget}"));
    }

    fn broken(i: usize) -> String {
        section_lmd(i).replace(r#""answer":1"#, r#""answer":7"#)
    }

    #[tokio::test]
    async fn section_repairs_once_then_succeeds() {
        let r = FakeRunner::queue(&[&broken(0), &section_lmd(0)]);
        let out = section(&r, &ctx(), &outline_of(1), 0, &[]).await.unwrap();
        assert_eq!(out.trim(), section_lmd(0).trim());
        let reqs = r.recorded();
        assert_eq!(reqs.len(), 2);
        assert!(reqs[1].stdin.starts_with("TASK: repair"));
        assert!(reqs[1].stdin.contains("answer 7 out of range"));
        assert!(reqs[1].stdin.contains("## Part 0"));
    }

    #[tokio::test]
    async fn section_fails_after_failed_repair() {
        let r = FakeRunner::queue(&[&broken(0), &broken(0), &section_lmd(0)]);
        let err = section(&r, &ctx(), &outline_of(1), 0, &[]).await.unwrap_err();
        let SummariseError::InvalidLmd(issues) = err else { panic!("wrong error") };
        assert!(issues[0].message.contains("out of range"));
        assert_eq!(r.recorded().len(), 2, "exactly one repair attempt");
    }

    #[tokio::test]
    async fn closing_is_index_len_and_beyond_is_an_error() {
        let o = outline_of(1);
        let closing = format!(
            "## Check yourself\n\n```widget:mixed\n{{\"questions\":[{MCQ}]}}\n```\n"
        );
        let r = FakeRunner::queue(&[&closing]);
        section(&r, &ctx(), &o, 1, &[]).await.unwrap();
        assert!(r.recorded()[0].stdin.contains("TASK: write the closing"));
        assert!(matches!(section(&r, &ctx(), &o, 2, &[]).await, Err(SummariseError::BadResponse(_))));
    }

    #[tokio::test]
    async fn primers_request_lists_topics() {
        let r = FakeRunner::queue(&[crate::testutil::PRIMERS_LMD]);
        primers(&r, &ctx(), &outline_of(1)).await.unwrap();
        let req = &r.recorded()[0];
        assert!(req.stdin.contains("Modular arithmetic") && req.stdin.contains("hash maths"));
    }
}
