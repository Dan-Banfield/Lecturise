use std::collections::BTreeMap;
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};

use library::{GEN_DIR, write_atomic};
use tokio_util::sync::CancellationToken;

use crate::sections::check_fragment;
use crate::{Coverage, CoverageIssue, GenContext, Outline, Runner, SummariseError, coverage, outline, primers, section};

/// Progress of a generation run. `Section::total` counts the closing as a final step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GenEvent {
    Outline,
    Section { index: usize, total: usize },
    Coverage,
    Fixing { sections: Vec<usize> },
}

pub const OUTLINE_FILE: &str = "outline.json";
pub const PRIMERS_FILE: &str = "primers.lmd";
pub const CLOSING_FILE: &str = "closing.lmd";
pub const COVERAGE_FILE: &str = "coverage.json";
/// Per-section files are named `section-NN.lmd`.
pub const SECTION_PREFIX: &str = "section-";

fn section_file(index: usize) -> String {
    format!("{SECTION_PREFIX}{index:02}.lmd")
}

/// Intermediate outputs of a run, in `<lecture dir>/gen/`. A pass whose file exists is skipped.
#[derive(Debug, Clone)]
pub struct GenStore {
    dir: PathBuf,
}

impl GenStore {
    pub fn new(lecture_dir: impl AsRef<Path>) -> Self {
        Self { dir: lecture_dir.as_ref().join(GEN_DIR) }
    }

    fn read(&self, name: &str) -> io::Result<Option<String>> {
        match std::fs::read_to_string(self.dir.join(name)) {
            Ok(text) => Ok(Some(text)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn write(&self, name: &str, text: &str) -> io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        write_atomic(&self.dir.join(name), text.as_bytes())
    }

    /// Drops everything derived from the outline (sections, primers, closing, coverage).
    fn clear_derived(&self) -> io::Result<()> {
        let Ok(entries) = std::fs::read_dir(&self.dir) else { return Ok(()) };
        for entry in entries {
            let name = entry?.file_name().to_string_lossy().into_owned();
            if name.starts_with(SECTION_PREFIX) || [PRIMERS_FILE, CLOSING_FILE, COVERAGE_FILE].contains(&name.as_str()) {
                self.remove(&name)?;
            }
        }
        Ok(())
    }

    fn remove(&self, name: &str) -> io::Result<()> {
        match std::fs::remove_file(self.dir.join(name)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

/// The `pretest` widget block for the outline's guess-first questions.
pub(crate) fn pretest_block(pretest: &[lmd::Mcq]) -> String {
    let body = serde_json::json!({ "questions": pretest });
    format!("```widget:pretest\n{}\n```\n", serde_json::to_string_pretty(&body).unwrap_or_default())
}

fn toml_string(s: &str) -> String {
    // A JSON string literal is also a valid TOML basic string, except that TOML forbids a raw DEL.
    serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into()).replace('\u{7f}', "\\u007F")
}

/// Front matter, pretest, introduction and primers, the sections in order, then the closing.
pub fn assemble(
    ctx: &GenContext,
    outline: &Outline,
    intro_and_primers: &str,
    sections: &[String],
    closing: &str,
) -> String {
    let mut doc = format!(
        "+++\ntitle = {}\ncourse = {}\ndate = {}\nsource = {}\nduration = {}\n+++\n\n",
        toml_string(&ctx.title),
        toml_string(&ctx.course),
        toml_string(&ctx.date),
        toml_string(&ctx.source),
        toml_string(&ctx.duration),
    );
    if !outline.pretest.is_empty() {
        doc.push_str(&pretest_block(&outline.pretest));
        doc.push('\n');
    }
    for part in std::iter::once(intro_and_primers).chain(sections.iter().map(String::as_str)).chain([closing]) {
        doc.push_str(part.trim());
        doc.push_str("\n\n");
    }
    doc.truncate(doc.trim_end().len());
    doc.push('\n');
    doc
}

/// Fails with `Cancelled` as soon as `cancel` fires; dropping `fut` kills any child process.
async fn guard<T>(
    cancel: &CancellationToken,
    fut: impl Future<Output = Result<T, SummariseError>>,
) -> Result<T, SummariseError> {
    tokio::select! {
        biased;
        () = cancel.cancelled() => Err(SummariseError::Cancelled),
        result = fut => result,
    }
}

/// Returns the stored text for `name`, or produces it and stores it.
async fn cached<F>(
    store: &GenStore,
    name: &str,
    needs_heading: bool,
    cancel: &CancellationToken,
    make: impl FnOnce() -> F,
) -> Result<String, SummariseError>
where
    F: Future<Output = Result<String, SummariseError>>,
{
    if cancel.is_cancelled() {
        return Err(SummariseError::Cancelled);
    }
    if let Some(text) = store.read(name)?
        && check_fragment(&text, needs_heading).is_empty()
    {
        return Ok(text);
    }
    let text = guard(cancel, make()).await?;
    store.write(name, &text)?;
    Ok(text)
}

/// Runs every pass and returns the finished, validated document.
///
/// Order: outline, primers, sections, closing, coverage, one regeneration of flagged sections
/// (only once, and the result is not re-checked), final validation. Resumes from `store`.
pub async fn generate<R: Runner>(
    r: &R,
    ctx: &GenContext,
    store: &GenStore,
    on_event: impl Fn(GenEvent) + Send,
    cancel: CancellationToken,
) -> Result<String, SummariseError> {
    on_event(GenEvent::Outline);
    let stored = store.read(OUTLINE_FILE)?.and_then(|t| serde_json::from_str::<Outline>(&t).ok());
    let outline = match stored {
        Some(o) => o,
        None => {
            let o = guard(&cancel, outline(r, ctx)).await?;
            store.clear_derived()?;
            store.write(OUTLINE_FILE, &serde_json::to_string_pretty(&o).unwrap_or_default())?;
            o
        }
    };
    let n = outline.sections.len();

    let intro = cached(store, PRIMERS_FILE, false, &cancel, || primers(r, ctx, &outline)).await?;

    let mut sections = Vec::with_capacity(n);
    for index in 0..n {
        on_event(GenEvent::Section { index, total: n + 1 });
        let text = cached(store, &section_file(index), true, &cancel, || section(r, ctx, &outline, index, &[])).await?;
        sections.push(text);
    }
    on_event(GenEvent::Section { index: n, total: n + 1 });
    let closing = cached(store, CLOSING_FILE, true, &cancel, || section(r, ctx, &outline, n, &[])).await?;

    let mut document = assemble(ctx, &outline, &intro, &sections, &closing);

    on_event(GenEvent::Coverage);
    if store.read(COVERAGE_FILE)?.is_none() {
        // The document is complete at this point, so a failed check is not worth losing it for.
        let report = match guard(&cancel, coverage(r, ctx, &document)).await {
            Ok(report) => report,
            Err(e @ (SummariseError::Cancelled | SummariseError::Io(_))) => return Err(e),
            Err(_) => return finish(document),
        };
        let flagged = findings_by_section(&report, n);
        if !flagged.is_empty() {
            on_event(GenEvent::Fixing { sections: flagged.keys().copied().collect() });
            for (index, findings) in &flagged {
                regenerate(r, ctx, store, &outline, *index, findings, &mut sections, &cancel).await?;
            }
            document = assemble(ctx, &outline, &intro, &sections, &closing);
        }
        store.write(COVERAGE_FILE, &serde_json::to_string_pretty(&report).unwrap_or_default())?;
    }

    finish(document)
}

fn finish(document: String) -> Result<String, SummariseError> {
    let issues = lmd::validate(&document);
    if issues.is_empty() { Ok(document) } else { Err(SummariseError::InvalidLmd(issues)) }
}

fn findings_by_section(report: &Coverage, sections: usize) -> BTreeMap<usize, Vec<CoverageIssue>> {
    let mut map: BTreeMap<usize, Vec<CoverageIssue>> = BTreeMap::new();
    for issue in report.missed.iter().chain(&report.unsupported).filter(|i| i.section < sections) {
        map.entry(issue.section).or_default().push(issue.clone());
    }
    map
}

/// Rewrites one section with the findings. If the rewrite fails for any reason but a cancel, the
/// earlier (valid) version is kept, since findings are advice and not a reason to fail the run.
#[allow(clippy::too_many_arguments)]
async fn regenerate<R: Runner>(
    r: &R,
    ctx: &GenContext,
    store: &GenStore,
    outline: &Outline,
    index: usize,
    findings: &[CoverageIssue],
    sections: &mut [String],
    cancel: &CancellationToken,
) -> Result<(), SummariseError> {
    let text = match guard(cancel, section(r, ctx, outline, index, findings)).await {
        Ok(text) => text,
        Err(SummariseError::Cancelled) => return Err(SummariseError::Cancelled),
        Err(_) => return Ok(()),
    };
    store.write(&section_file(index), &text)?;
    sections[index] = text;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{CLOSING_LMD, FakeRunner, PRIMERS_LMD, ctx, outline_json, section_lmd};
    use crate::ClaudeRequest;
    use std::sync::Mutex;

    /// Routes by the `TASK:` line each pass puts at the top of its request.
    fn router(coverage_json: &'static str, sections: usize) -> FakeRunner {
        FakeRunner::routed(move |req: &ClaudeRequest| {
            let s = &req.stdin;
            if s.starts_with("TASK: outline") {
                outline_json(sections)
            } else if s.starts_with("TASK: write the introduction") {
                PRIMERS_LMD.to_string()
            } else if s.starts_with("TASK: write the closing") {
                CLOSING_LMD.to_string()
            } else if s.starts_with("TASK: coverage check") {
                coverage_json.to_string()
            } else if let Some(rest) = s.strip_prefix("TASK: write section ") {
                let num: usize = rest.split_whitespace().next().unwrap().parse().unwrap();
                section_lmd(num - 1)
            } else {
                panic!("unexpected request: {}", &s[..s.len().min(60)])
            }
        })
    }

    const CLEAN: &str = r#"{"missed":[],"unsupported":[]}"#;

    fn count(r: &FakeRunner, needle: &str) -> usize {
        r.recorded().iter().filter(|q| q.stdin.contains(needle)).count()
    }

    #[tokio::test]
    async fn assembled_document_validates() {
        let dir = tempfile::tempdir().unwrap();
        let r = router(CLEAN, 2);
        let events = Mutex::new(Vec::new());
        let doc = generate(&r, &ctx(), &GenStore::new(dir.path()), |e| events.lock().unwrap().push(e), CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(lmd::validate(&doc), vec![]);
        let parsed = lmd::parse(&doc).unwrap();
        assert_eq!(parsed.front.title, "Hash \"Tables\"");
        // Pretest first, then intro and primer, sections in order, then mixed and flashcards.
        let order = ["widget:pretest", "Intro text.", "widget:primer", "## Part 0", "## Part 1", "widget:mixed", "widget:flashcards"];
        let positions: Vec<usize> = order.iter().map(|k| doc.find(k).unwrap_or_else(|| panic!("{k} missing"))).collect();
        assert!(positions.windows(2).all(|w| w[0] < w[1]), "{positions:?}");
        assert_eq!(
            *events.lock().unwrap(),
            vec![
                GenEvent::Outline,
                GenEvent::Section { index: 0, total: 3 },
                GenEvent::Section { index: 1, total: 3 },
                GenEvent::Section { index: 2, total: 3 },
                GenEvent::Coverage,
            ]
        );
        for f in ["outline.json", "primers.lmd", "section-00.lmd", "section-01.lmd", "closing.lmd", "coverage.json"] {
            assert!(dir.path().join("gen").join(f).exists(), "{f}");
        }
    }

    #[test]
    fn assemble_omits_empty_pretest_and_escapes_front_matter() {
        let mut o: Outline = serde_json::from_str(&outline_json(1)).unwrap();
        o.pretest.clear();
        let mut c = ctx();
        c.title = "Line\nbreak \\ \"quoted\" \u{7f}".into();
        let doc = assemble(&c, &o, PRIMERS_LMD, &[section_lmd(0)], CLOSING_LMD);
        assert!(!doc.contains("widget:pretest"));
        assert_eq!(lmd::validate(&doc), vec![]);
        assert_eq!(lmd::parse(&doc).unwrap().front.title, c.title);
    }

    #[tokio::test]
    async fn generate_resumes_from_existing_gen_files() {
        let dir = tempfile::tempdir().unwrap();
        let store = GenStore::new(dir.path());
        store.write(OUTLINE_FILE, &outline_json(2)).unwrap();
        store.write("section-00.lmd", &section_lmd(0)).unwrap();
        let r = router(CLEAN, 2);
        let doc = generate(&r, &ctx(), &store, |_| {}, CancellationToken::new()).await.unwrap();
        assert_eq!(lmd::validate(&doc), vec![]);
        assert_eq!(count(&r, "TASK: outline"), 0);
        assert_eq!(count(&r, "write section 1 of 2"), 0);
        assert_eq!(count(&r, "write section 2 of 2"), 1);
        assert_eq!(count(&r, "TASK: write the introduction"), 1);
    }

    #[tokio::test]
    async fn corrupt_cached_section_is_regenerated() {
        let dir = tempfile::tempdir().unwrap();
        let store = GenStore::new(dir.path());
        store.write(OUTLINE_FILE, &outline_json(2)).unwrap();
        store.write("section-00.lmd", "").unwrap();
        store.write("section-01.lmd", &section_lmd(1).replace(r#""answer":1"#, r#""answer":7"#)).unwrap();
        let r = router(CLEAN, 2);
        let doc = generate(&r, &ctx(), &store, |_| {}, CancellationToken::new()).await.unwrap();
        assert_eq!(lmd::validate(&doc), vec![]);
        assert_eq!(count(&r, "write section 1 of 2"), 1);
        assert_eq!(count(&r, "write section 2 of 2"), 1);
    }

    #[tokio::test]
    async fn regenerating_outline_drops_old_derived_files() {
        let dir = tempfile::tempdir().unwrap();
        let store = GenStore::new(dir.path());
        store.write(OUTLINE_FILE, "corrupt").unwrap();
        store.write("section-00.lmd", "## Stale [0:00]\n\nOLD\n").unwrap();
        store.write("section-07.lmd", "## Stale [0:00]\n\nOLD\n").unwrap();
        store.write(PRIMERS_FILE, "OLD primers").unwrap();
        let r = router(CLEAN, 1);
        let doc = generate(&r, &ctx(), &store, |_| {}, CancellationToken::new()).await.unwrap();
        assert!(!doc.contains("OLD"));
        assert!(!dir.path().join("gen/section-07.lmd").exists());
        assert_eq!(count(&r, "write section 1 of 1"), 1);
    }

    #[tokio::test]
    async fn failed_coverage_call_keeps_the_document() {
        let dir = tempfile::tempdir().unwrap();
        let r = router("not json", 1);
        let doc = generate(&r, &ctx(), &GenStore::new(dir.path()), |_| {}, CancellationToken::new()).await.unwrap();
        assert_eq!(lmd::validate(&doc), vec![]);
        assert!(!dir.path().join("gen/coverage.json").exists());
    }

    #[tokio::test]
    async fn second_run_does_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let store = GenStore::new(dir.path());
        let r = router(CLEAN, 1);
        let first = generate(&r, &ctx(), &store, |_| {}, CancellationToken::new()).await.unwrap();
        let before = r.recorded().len();
        let second = generate(&r, &ctx(), &store, |_| {}, CancellationToken::new()).await.unwrap();
        assert_eq!(first, second);
        assert_eq!(r.recorded().len(), before);
    }

    #[tokio::test]
    async fn coverage_findings_trigger_single_regeneration() {
        let dir = tempfile::tempdir().unwrap();
        // The router returns the same findings every time; they must not cause a second round.
        let r = router(
            r#"{"missed":[{"section":1,"detail":"MISSED-LOAD-FACTOR"}],"unsupported":[{"section":1,"detail":"UNSUPPORTED-CLAIM"},{"section":9,"detail":"out of range"}]}"#,
            2,
        );
        let events = Mutex::new(Vec::new());
        let doc = generate(&r, &ctx(), &GenStore::new(dir.path()), |e| events.lock().unwrap().push(e), CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(lmd::validate(&doc), vec![]);
        assert_eq!(count(&r, "TASK: coverage check"), 1);
        assert_eq!(count(&r, "write section 1 of 2"), 1, "section 0 untouched");
        assert_eq!(count(&r, "write section 2 of 2"), 2, "section 1 written then regenerated once");
        let regen: Vec<_> = r.recorded().into_iter().filter(|q| q.stdin.contains("MISSED-LOAD-FACTOR")).collect();
        assert_eq!(regen.len(), 1);
        assert!(regen[0].stdin.contains("UNSUPPORTED-CLAIM") && !regen[0].stdin.contains("out of range"));
        assert!(events.lock().unwrap().contains(&GenEvent::Fixing { sections: vec![1] }));
    }

    #[tokio::test]
    async fn invalid_regeneration_keeps_the_earlier_section() {
        let dir = tempfile::tempdir().unwrap();
        let broken = section_lmd(1).replace(r#""answer":1"#, r#""answer":7"#);
        let calls = Mutex::new(0usize);
        let r = FakeRunner::routed(move |req: &ClaudeRequest| {
            let s = &req.stdin;
            if s.starts_with("TASK: outline") {
                outline_json(2)
            } else if s.starts_with("TASK: write the introduction") {
                PRIMERS_LMD.into()
            } else if s.starts_with("TASK: write the closing") {
                CLOSING_LMD.into()
            } else if s.starts_with("TASK: coverage check") {
                r#"{"missed":[{"section":1,"detail":"x"}],"unsupported":[]}"#.into()
            } else if s.contains("write section 2 of 2") || s.starts_with("TASK: repair") {
                *calls.lock().unwrap() += 1;
                if *calls.lock().unwrap() == 1 { section_lmd(1) } else { broken.clone() }
            } else {
                section_lmd(0)
            }
        });
        let doc = generate(&r, &ctx(), &GenStore::new(dir.path()), |_| {}, CancellationToken::new()).await.unwrap();
        assert_eq!(lmd::validate(&doc), vec![]);
        assert!(doc.contains("Text 1."));
    }

    /// The router, except that every rewrite of section 2 after the first fails with a model error.
    struct FailingRewrite {
        inner: FakeRunner,
        writes: Mutex<usize>,
    }

    impl Runner for FailingRewrite {
        async fn run(&self, req: ClaudeRequest) -> Result<String, SummariseError> {
            let fail = req.stdin.contains("write section 2 of 2") && {
                let mut n = self.writes.lock().unwrap();
                *n += 1;
                *n > 1
            };
            if fail {
                return Err(SummariseError::Claude("rate limited".into()));
            }
            self.inner.run(req).await
        }
    }

    #[tokio::test]
    async fn failed_regeneration_keeps_the_earlier_section() {
        let dir = tempfile::tempdir().unwrap();
        let store = GenStore::new(dir.path());
        let inner = router(r#"{"missed":[{"section":1,"detail":"x"}],"unsupported":[]}"#, 2);
        let r = FailingRewrite { inner, writes: Mutex::new(0) };
        let doc = generate(&r, &ctx(), &store, |_| {}, CancellationToken::new()).await.unwrap();
        assert!(doc.contains("Text 1."));
        assert!(store.read("section-01.lmd").unwrap().is_some_and(|t| t.contains("Text 1.")));
    }

    #[tokio::test]
    async fn cancel_stops_a_hanging_call() {
        struct Hang;
        impl Runner for Hang {
            async fn run(&self, _req: ClaudeRequest) -> Result<String, SummariseError> {
                std::future::pending().await
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let cancel = CancellationToken::new();
        let store = GenStore::new(dir.path());
        let c = ctx();
        let (result, ()) = tokio::join!(generate(&Hang, &c, &store, |_| {}, cancel.clone()), async {
            tokio::task::yield_now().await;
            cancel.cancel();
        });
        assert!(matches!(result, Err(SummariseError::Cancelled)));
    }
}
