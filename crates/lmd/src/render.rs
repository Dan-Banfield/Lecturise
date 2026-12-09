//! Renders a parsed [`Document`] to one self-contained HTML page.

use std::collections::HashMap;
use std::fmt::Write as _;

use pulldown_cmark::{CowStr, Event, HeadingLevel, Options, Parser, Tag, TagEnd, html};
use serde_json::{Value, json};

use crate::math::{escape, to_mathml};
use crate::parse::{Block, Document};
use crate::style::DOC_CSS;
use crate::widgets::{Mcq, Widget};

const RUNTIME_JS: &str = include_str!("../assets/runtime.js");
const MERMAID_JS: &str = include_str!("../assets/vendor/mermaid.min.js");

const CSP: &str = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; \
                   img-src data:; frame-src 'self' about: data:";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderOptions {
    /// `None` follows the viewer's `prefers-color-scheme`.
    pub dark: Option<bool>,
    pub lecture_id: String,
}

/// Where markdown is being rendered, which decides the wrapping markup.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Whole-document prose: `h2` headings get ids.
    Doc,
    /// A block of prose inside a widget.
    Block,
    /// A short phrase: no wrapping paragraph.
    Inline,
}

/// Hands out unique, URL-safe heading ids.
#[derive(Default)]
struct Slugger(HashMap<String, usize>);

impl Slugger {
    fn slug(&mut self, text: &str) -> String {
        let mut base = String::new();
        for c in text.chars().flat_map(char::to_lowercase) {
            if c.is_alphanumeric() {
                base.push(c);
            } else if (c.is_whitespace() || c == '-' || c == '_') && !base.ends_with('-') {
                base.push('-');
            }
        }
        let base = base.trim_matches('-');
        let base = if base.is_empty() { "section" } else { base };
        let n = self.0.entry(base.to_string()).or_insert(0);
        *n += 1;
        if *n == 1 { base.to_string() } else { format!("{base}-{n}") }
    }
}

fn safe_url(url: CowStr<'_>) -> CowStr<'_> {
    let lower = url.trim_start().to_ascii_lowercase();
    let ok = lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("mailto:")
        || lower.starts_with("data:image/")
        || lower.starts_with('#')
        || !lower.contains(':');
    if ok { url } else { CowStr::Borrowed("#") }
}

fn render_md(src: &str, mode: Mode, slugger: &mut Slugger) -> String {
    let options = Options::ENABLE_MATH | Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH;
    let mut events: Vec<Event<'_>> = Vec::new();
    let mut paragraphs = 0;
    for event in Parser::new_ext(src, options) {
        events.push(match event {
            Event::InlineMath(s) => Event::Html(to_mathml(&s, false).into()),
            Event::DisplayMath(s) => Event::Html(to_mathml(&s, true).into()),
            Event::Html(s) | Event::InlineHtml(s) => Event::Text(s),
            Event::Start(Tag::Link { link_type, dest_url, title, id }) => {
                Event::Start(Tag::Link { link_type, dest_url: safe_url(dest_url), title, id })
            }
            Event::Start(Tag::Image { link_type, dest_url, title, id }) => {
                Event::Start(Tag::Image { link_type, dest_url: safe_url(dest_url), title, id })
            }
            Event::Start(Tag::Paragraph) if mode == Mode::Inline => {
                paragraphs += 1;
                if paragraphs > 1 {
                    events.push(Event::Html("<br>".into()));
                }
                continue;
            }
            Event::End(TagEnd::Paragraph) if mode == Mode::Inline => continue,
            other => other,
        });
    }
    if mode == Mode::Doc {
        assign_heading_ids(&mut events, slugger);
    }
    let mut out = String::new();
    html::push_html(&mut out, events.into_iter());
    out
}

fn assign_heading_ids(events: &mut [Event<'_>], slugger: &mut Slugger) {
    let mut i = 0;
    while i < events.len() {
        if matches!(&events[i], Event::Start(Tag::Heading { level: HeadingLevel::H2, .. })) {
            let mut text = String::new();
            for event in &events[i + 1..] {
                match event {
                    Event::Text(t) | Event::Code(t) => text.push_str(t),
                    Event::End(TagEnd::Heading(_)) => break,
                    _ => {}
                }
            }
            if let Event::Start(Tag::Heading { id, .. }) = &mut events[i] {
                *id = Some(slugger.slug(&text).into());
            }
        }
        i += 1;
    }
}

fn inline(src: &str) -> String {
    render_md(src, Mode::Inline, &mut Slugger::default())
}

fn block(src: &str) -> String {
    render_md(src, Mode::Block, &mut Slugger::default())
}

fn mcq_props(q: &Mcq) -> Value {
    json!({
        "question": inline(&q.question),
        "options": q.options.iter().map(|o| inline(o)).collect::<Vec<_>>(),
        "answer": q.answer,
        "explanations": q.explanations.iter().map(|e| inline(e)).collect::<Vec<_>>(),
    })
}

/// Props handed to `runtime.js`. Prose fields are pre-rendered HTML; everything else is raw.
fn props(widget: &Widget) -> Value {
    match widget {
        Widget::Pretest { questions } | Widget::Mixed { questions } => {
            json!({ "questions": questions.iter().map(mcq_props).collect::<Vec<_>>() })
        }
        Widget::Quiz(q) => mcq_props(q),
        Widget::Explain(e) => {
            json!({ "prompt": inline(&e.prompt), "model_answer": block(&e.model_answer) })
        }
        Widget::Worked(w) => json!({
            "title": inline(&w.title),
            "steps": w.steps.iter().map(|s| inline(s)).collect::<Vec<_>>(),
            "faded": w.faded.as_ref().map(|f| f.iter()
                .map(|s| json!({ "text": inline(&s.text), "blank": s.blank }))
                .collect::<Vec<_>>()),
        }),
        Widget::Primer(p) => json!({ "title": inline(&p.title), "body": block(&p.body) }),
        Widget::Slider(s) => json!({
            "vars": s.vars.iter().map(|v| json!({
                "name": v.name, "min": v.min, "max": v.max, "step": v.step, "value": v.value,
            })).collect::<Vec<_>>(),
            "expr": s.expr,
            "label": inline(&s.label),
            "plot": s.plot.as_ref().map(|p| json!({ "x": p.x, "from": p.from, "to": p.to })),
        }),
        Widget::Diagram(d) => json!({
            "mermaid": d.mermaid,
            "caption": d.caption.as_deref().map(inline),
        }),
        Widget::Flashcards(f) => json!({
            "cards": f.cards.iter().map(|c| json!({
                "id": c.id, "front": inline(&c.front), "back": inline(&c.back),
            })).collect::<Vec<_>>(),
        }),
        Widget::Callout(c) => json!({
            "style": c.style,
            "title": c.title.as_deref().map(inline),
            "body": block(&c.body),
        }),
        Widget::Sandbox(s) => json!({ "html": s.html, "height": s.height }),
    }
}

fn kind_of(widget: &Widget) -> &'static str {
    match widget {
        Widget::Pretest { .. } => "pretest",
        Widget::Quiz(_) => "quiz",
        Widget::Mixed { .. } => "mixed",
        Widget::Explain(_) => "explain",
        Widget::Worked(_) => "worked",
        Widget::Primer(_) => "primer",
        Widget::Slider(_) => "slider",
        Widget::Diagram(_) => "diagram",
        Widget::Flashcards(_) => "flashcards",
        Widget::Callout(_) => "callout",
        Widget::Sandbox(_) => "sandbox",
    }
}

fn meta_line(doc: &Document) -> String {
    let front = &doc.front;
    let mut parts = vec![escape(&front.course), escape(&front.date), escape(&front.duration)];
    parts.retain(|p| !p.is_empty());
    if front.source.starts_with("http://") || front.source.starts_with("https://") {
        parts.push(format!("<a href=\"{}\">Source recording</a>", escape(&front.source)));
    }
    parts.join(" &middot; ")
}

/// Renders a complete, offline, self-contained HTML page.
pub fn render_html(doc: &Document, opts: &RenderOptions) -> String {
    let mut slugger = Slugger::default();
    let mut body = String::new();
    let mut has_diagram = false;
    let mut next_id = 0;

    let has_h1 = matches!(doc.blocks.first(), Some(Block::Markdown(m)) if m.starts_with("# "));
    let _ = writeln!(body, "<p class=\"doc-meta\">{}</p>", meta_line(doc));
    if !has_h1 {
        let _ = writeln!(body, "<h1>{}</h1>", escape(&doc.front.title));
    }

    for item in &doc.blocks {
        match item {
            Block::Markdown(md) => body.push_str(&render_md(md, Mode::Doc, &mut slugger)),
            Block::Widget { kind, line, result: Err(message) } => {
                let _ = writeln!(
                    body,
                    "<div class=\"w-error\">Widget {} (line {line}): {}</div>",
                    escape(kind),
                    escape(message)
                );
            }
            Block::Widget { result: Ok(widget), .. } => {
                next_id += 1;
                has_diagram |= matches!(widget, Widget::Diagram(_));
                let _ = writeln!(
                    body,
                    "<div class=\"w\" data-kind=\"{}\" data-id=\"w{next_id}\" data-props=\"{}\"></div>",
                    kind_of(widget),
                    escape(&props(widget).to_string())
                );
            }
        }
    }

    let theme = match opts.dark {
        Some(true) => " data-theme=\"dark\"",
        Some(false) => " data-theme=\"light\"",
        None => "",
    };
    let mermaid = if has_diagram {
        format!("<script>{MERMAID_JS}</script>\n")
    } else {
        String::new()
    };
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\"{theme}>\n<head>\n<meta charset=\"utf-8\">\n\
         <meta http-equiv=\"Content-Security-Policy\" content=\"{CSP}\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <title>{title}</title>\n<style>{DOC_CSS}</style>\n</head>\n\
         <body data-lecture=\"{lecture}\">\n<main class=\"doc\">\n{body}</main>\n\
         <div id=\"lec-end\"></div>\n{mermaid}<script>{RUNTIME_JS}</script>\n</body>\n</html>\n",
        title = escape(&doc.front.title),
        lecture = escape(&opts.lecture_id),
    )
}
