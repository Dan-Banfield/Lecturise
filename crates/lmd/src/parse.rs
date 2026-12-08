use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};

use crate::frontmatter::{self, FrontMatter, LmdError};
use crate::widgets::{Widget, widget_kinds};

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Markdown(String),
    Widget {
        kind: String,
        /// 1-based line of the opening fence.
        line: usize,
        result: Result<Widget, String>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Document {
    pub front: FrontMatter,
    pub blocks: Vec<Block>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub line: usize,
    pub message: String,
}

/// Parses a document. Only front matter errors are fatal; widget errors live in the blocks.
pub fn parse(src: &str) -> Result<Document, LmdError> {
    let normalized = src.replace("\r\n", "\n");
    let src = normalized.as_str();
    let (front, body_start) = frontmatter::split(src)?;
    let body = &src[body_start..];
    let line_of = |offset: usize| src[..body_start + offset].matches('\n').count() + 1;

    let mut blocks = Vec::new();
    let mut cursor = 0;
    let mut depth = 0usize;
    let mut open: Option<(usize, usize, String, String)> = None; // (start, end, kind, content)

    for (event, range) in Parser::new_ext(body, Options::empty()).into_offset_iter() {
        match event {
            Event::Start(Tag::BlockQuote(_) | Tag::List(_) | Tag::Item) => depth += 1,
            Event::End(TagEnd::BlockQuote(_) | TagEnd::List(_) | TagEnd::Item) => {
                depth = depth.saturating_sub(1);
            }
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info))) if depth == 0 => {
                if let Some(rest) = info.strip_prefix("widget:") {
                    let kind = rest.split_whitespace().next().unwrap_or("").to_string();
                    open = Some((range.start, range.end, kind, String::new()));
                }
            }
            Event::Text(text) => {
                if let Some((_, _, _, content)) = open.as_mut() {
                    content.push_str(&text);
                }
            }
            Event::End(TagEnd::CodeBlock) => {
                if let Some((start, end, kind, content)) = open.take() {
                    push_markdown(&mut blocks, &body[cursor..start]);
                    cursor = end;
                    let result = if widget_kinds().contains(&kind.as_str()) {
                        serde_json::from_str(&content)
                            .map_err(|e| format!("invalid JSON: {e}"))
                            .and_then(|v| Widget::from_json(&kind, v))
                    } else {
                        Err(format!("unknown widget kind \"{kind}\""))
                    };
                    blocks.push(Block::Widget { kind, line: line_of(start), result });
                }
            }
            _ => {}
        }
    }
    push_markdown(&mut blocks, &body[cursor..]);
    Ok(Document { front, blocks })
}

fn push_markdown(blocks: &mut Vec<Block>, text: &str) {
    if !text.trim().is_empty() {
        blocks.push(Block::Markdown(text.trim_matches('\n').to_string()));
    }
}

/// Collects the front matter error and every widget error as issues.
pub fn validate(src: &str) -> Vec<Issue> {
    match parse(src) {
        Err(e) => vec![Issue { line: 1, message: e.to_string() }],
        Ok(doc) => doc
            .blocks
            .into_iter()
            .filter_map(|b| match b {
                Block::Widget { line, result: Err(message), .. } => Some(Issue { line, message }),
                _ => None,
            })
            .collect(),
    }
}
