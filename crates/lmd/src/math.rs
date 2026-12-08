//! LaTeX to MathML via `pulldown-latex`.

use pulldown_latex::{
    Parser, Storage,
    config::{DisplayMode, RenderConfig},
    mathml::push_mathml,
};

/// Escapes text for HTML element content and attribute values.
pub(crate) fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// Converts LaTeX to MathML; on any parse or render failure returns the escaped source in a
/// `<code class="math-error">` element instead.
pub(crate) fn to_mathml(source: &str, display: bool) -> String {
    try_mathml(source, display)
        .unwrap_or_else(|| format!("<code class=\"math-error\">{}</code>", escape(source)))
}

fn try_mathml(source: &str, display: bool) -> Option<String> {
    let storage = Storage::new();
    let events = Parser::new(source, &storage).collect::<Result<Vec<_>, _>>().ok()?;
    let config = RenderConfig {
        display_mode: if display { DisplayMode::Block } else { DisplayMode::Inline },
        ..RenderConfig::default()
    };
    let mut out = String::new();
    push_mathml(&mut out, events.into_iter().map(Ok::<_, std::convert::Infallible>), config)
        .ok()?;
    Some(out)
}
