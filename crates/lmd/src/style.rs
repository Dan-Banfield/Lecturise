//! Stylesheet inlined into every rendered document.

pub const DOC_CSS: &str = r#"
:root {
  --accent: #5b6cff;
  --accent-soft: #eef0ff;
  --accent-ink: #3b49d6;
  --bg: #fbfbfd;
  --surface: #ffffff;
  --ink: #1d2030;
  --muted: #646a80;
  --line: #e3e5ee;
  --shadow: 0 1px 2px rgba(29, 32, 48, .05), 0 6px 18px rgba(29, 32, 48, .05);
  --good: #17724a;
  --good-bg: #e7f6ee;
  --bad: #b3261e;
  --bad-bg: #fdecea;
  --note: #2f6fd6;
  --note-bg: #eaf2ff;
  --warning: #9a6200;
  --warning-bg: #fff4dc;
  --misconception: #b3261e;
  --misconception-bg: #fdecea;
  --example: #17724a;
  --example-bg: #e7f6ee;
  --code-bg: #f1f2f8;
  color-scheme: light;
}
@media (prefers-color-scheme: dark) {
  :root:not([data-theme="light"]) {
    --accent: #8a96ff;
    --accent-soft: #23274a;
    --accent-ink: #aab3ff;
    --bg: #14161f;
    --surface: #1b1e2b;
    --ink: #e6e8f2;
    --muted: #9aa0b8;
    --line: #2b2f42;
    --shadow: 0 1px 2px rgba(0, 0, 0, .3), 0 6px 18px rgba(0, 0, 0, .25);
    --good: #6fd6a0;
    --good-bg: #16302a;
    --bad: #ff9d94;
    --bad-bg: #3a1e22;
    --note: #8db8ff;
    --note-bg: #1c2a46;
    --warning: #f2c35d;
    --warning-bg: #3a2f17;
    --misconception: #ff9d94;
    --misconception-bg: #3a1e22;
    --example: #6fd6a0;
    --example-bg: #16302a;
    --code-bg: #232637;
    color-scheme: dark;
  }
}
:root[data-theme="dark"] {
  --accent: #8a96ff;
  --accent-soft: #23274a;
  --accent-ink: #aab3ff;
  --bg: #14161f;
  --surface: #1b1e2b;
  --ink: #e6e8f2;
  --muted: #9aa0b8;
  --line: #2b2f42;
  --shadow: 0 1px 2px rgba(0, 0, 0, .3), 0 6px 18px rgba(0, 0, 0, .25);
  --good: #6fd6a0;
  --good-bg: #16302a;
  --bad: #ff9d94;
  --bad-bg: #3a1e22;
  --note: #8db8ff;
  --note-bg: #1c2a46;
  --warning: #f2c35d;
  --warning-bg: #3a2f17;
  --misconception: #ff9d94;
  --misconception-bg: #3a1e22;
  --example: #6fd6a0;
  --example-bg: #16302a;
  --code-bg: #232637;
  color-scheme: dark;
}

* { box-sizing: border-box; }
[hidden] { display: none !important; }
html { scroll-behavior: smooth; scroll-padding-top: 1rem; }
@media (prefers-reduced-motion: reduce) { html { scroll-behavior: auto; } }
body {
  margin: 0;
  background: var(--bg);
  color: var(--ink);
  font: 17px/1.65 system-ui, -apple-system, "Segoe UI", Roboto, "Helvetica Neue", Arial, sans-serif;
  -webkit-font-smoothing: antialiased;
}
.doc { max-width: 72ch; margin: 0 auto; padding: 3rem 1.25rem 5rem; }
.doc-meta { color: var(--muted); font-size: .85rem; letter-spacing: .02em; margin: 0 0 .5rem; }
.doc-meta a { color: inherit; }
h1, h2, h3, h4 { line-height: 1.25; font-weight: 650; letter-spacing: -.01em; }
h1 { font-size: 2.1rem; margin: .2em 0 .6em; }
h2 { font-size: 1.45rem; margin: 2.4em 0 .6em; padding-top: .4em; }
h3 { font-size: 1.15rem; margin: 1.8em 0 .4em; }
p, ul, ol, blockquote, pre, table { margin: 0 0 1.1em; }
a { color: var(--accent-ink); text-underline-offset: 2px; }
:focus-visible { outline: 2px solid var(--accent); outline-offset: 2px; border-radius: 4px; }
code, pre { font-family: ui-monospace, "SF Mono", Menlo, Consolas, "DejaVu Sans Mono", monospace; font-size: .88em; }
code { background: var(--code-bg); padding: .12em .35em; border-radius: 5px; }
pre { background: var(--code-bg); padding: .9rem 1.1rem; border-radius: 10px; overflow-x: auto; line-height: 1.5; }
pre code { background: none; padding: 0; }
code.math-error { color: var(--bad); background: var(--bad-bg); }
blockquote { border-left: 3px solid var(--accent); margin-left: 0; padding: .1em 1.1em; color: var(--muted); }
table { border-collapse: collapse; width: 100%; font-size: .95em; }
th, td { border-bottom: 1px solid var(--line); padding: .45em .7em; text-align: left; }
hr { border: 0; border-top: 1px solid var(--line); margin: 2rem 0; }
img { max-width: 100%; }
math { font-family: "Latin Modern Math", "STIX Two Math", "Cambria Math", "Noto Sans Math", math, serif; }
math[display="block"] { display: block math; margin: 1.1em 0; overflow-x: auto; overflow-y: hidden; }

/* Widgets */
.w, .w-error, .end-card {
  background: var(--surface);
  border: 1px solid var(--line);
  border-radius: 12px;
  box-shadow: var(--shadow);
  padding: 1.1rem 1.3rem;
  margin: 1.8rem 0;
}
.w-error { border-color: var(--bad); background: var(--bad-bg); color: var(--bad); font-size: .92rem; box-shadow: none; }
.w-label {
  display: inline-block;
  font-size: .72rem; font-weight: 650; letter-spacing: .08em; text-transform: uppercase;
  color: var(--accent-ink); background: var(--accent-soft);
  padding: .15em .65em; border-radius: 99px; margin-bottom: .7rem;
}
.w-title { font-weight: 650; margin: 0 0 .6rem; }
.w p:last-child, .w ul:last-child, .w ol:last-child { margin-bottom: 0; }
.w-note { color: var(--muted); font-size: .9rem; margin: .6rem 0 0; }
.w-row { display: flex; flex-wrap: wrap; gap: .5rem; align-items: center; margin-top: .9rem; }

.btn {
  font: inherit; font-size: .92rem; font-weight: 600;
  background: var(--accent); color: #fff; border: 0; border-radius: 99px;
  padding: .45em 1.1em; cursor: pointer;
  transition: filter .15s, transform .15s;
}
:root[data-theme="dark"] .btn { color: #10122a; }
@media (prefers-color-scheme: dark) { :root:not([data-theme="light"]) .btn { color: #10122a; } }
.btn:hover { filter: brightness(1.08); }
.btn:active { transform: translateY(1px); }
.btn[disabled] { opacity: .45; cursor: default; filter: none; transform: none; }
.btn.ghost { background: transparent; color: var(--accent-ink); box-shadow: inset 0 0 0 1px var(--line); }
:root[data-theme="dark"] .btn.ghost { color: var(--accent-ink); }
@media (prefers-color-scheme: dark) { :root:not([data-theme="light"]) .btn.ghost { color: var(--accent-ink); } }

/* Questions */
.q { margin: 0 0 1.4rem; }
.q:last-child { margin-bottom: 0; }
.q-text { font-weight: 600; margin: 0 0 .7rem; }
.opts { display: grid; gap: .5rem; }
.opt {
  display: block; width: 100%; text-align: left; font: inherit; color: inherit;
  background: var(--bg); border: 1px solid var(--line); border-radius: 10px;
  padding: .6rem .9rem; cursor: pointer; transition: border-color .15s, background .15s;
}
.opt:hover:not([disabled]) { border-color: var(--accent); }
.opt[aria-pressed="true"] { border-color: var(--accent); background: var(--accent-soft); }
.opt[disabled] { cursor: default; }
.opt.correct { border-color: var(--good); background: var(--good-bg); }
.opt.wrong { border-color: var(--bad); background: var(--bad-bg); }
.opt .mark { font-weight: 700; margin-right: .35em; }
.opt .why { display: block; margin-top: .35rem; font-size: .92rem; color: var(--muted); }
.conf { margin-top: .8rem; font-size: .92rem; color: var(--muted); }
.conf .btn { margin-left: .35rem; }
.verdict { margin-top: .8rem; font-weight: 600; }
.verdict.ok { color: var(--good); }
.verdict.no { color: var(--bad); }

/* Explain, worked, primer */
textarea, input[type="text"] {
  width: 100%; font: inherit; color: inherit; background: var(--bg);
  border: 1px solid var(--line); border-radius: 10px; padding: .6rem .8rem;
}
textarea { min-height: 6.5rem; resize: vertical; }
textarea:focus, input[type="text"]:focus { outline: 2px solid var(--accent); outline-offset: 0; border-color: transparent; }
.model {
  margin-top: .9rem; padding: .8rem 1rem; border-radius: 10px;
  background: var(--accent-soft); border: 1px solid var(--line);
}
.model > .w-label { margin-bottom: .4rem; background: var(--surface); }
ol.steps { padding-left: 1.3rem; }
ol.steps li { margin-bottom: .6rem; }
ol.steps li.fresh { animation: rise .25s ease-out; }
.faded-step { margin: 0 0 1rem; }
.faded-step .w-row { margin-top: .5rem; }
.faded-step .answer { color: var(--good); font-weight: 600; }
@keyframes rise { from { opacity: 0; transform: translateY(4px); } to { opacity: 1; transform: none; } }
@media (prefers-reduced-motion: reduce) { ol.steps li.fresh { animation: none; } .btn, .opt { transition: none; } }
details.primer { padding: 0; }
details.primer > summary { cursor: pointer; padding: .2rem 0; list-style: none; font-weight: 600; display: flex; gap: .6rem; align-items: center; }
details.primer > summary::-webkit-details-marker { display: none; }
details.primer > summary::after { content: "+"; margin-left: auto; color: var(--muted); font-weight: 400; font-size: 1.3rem; }
details.primer[open] > summary::after { content: "\2212"; }
details.primer > .primer-body { margin-top: .8rem; padding-top: .8rem; border-top: 1px solid var(--line); }
.badge {
  font-size: .7rem; font-weight: 650; letter-spacing: .08em; text-transform: uppercase;
  color: var(--accent-ink); background: var(--accent-soft); padding: .15em .65em; border-radius: 99px;
}

/* Slider */
.var { display: grid; grid-template-columns: 4.5rem 1fr 5rem; gap: .8rem; align-items: center; margin: .45rem 0; }
.var label { font-family: ui-monospace, Menlo, Consolas, monospace; font-size: .92rem; }
.var output { text-align: right; font-variant-numeric: tabular-nums; color: var(--muted); }
input[type="range"] { width: 100%; accent-color: var(--accent); }
.result { margin-top: .9rem; font-size: 1.1rem; display: flex; gap: .6rem; align-items: baseline; flex-wrap: wrap; }
.result output { font-weight: 700; font-variant-numeric: tabular-nums; color: var(--accent-ink); }
svg.plot { width: 100%; height: auto; margin-top: .8rem; background: var(--bg); border: 1px solid var(--line); border-radius: 10px; }
svg.plot .axis { stroke: var(--line); stroke-width: 1; }
svg.plot .curve { fill: none; stroke: var(--accent); stroke-width: 2.2; stroke-linejoin: round; }
svg.plot .dot { fill: var(--accent); stroke: var(--surface); stroke-width: 2; }
svg.plot text { fill: var(--muted); font-size: 11px; font-family: system-ui, sans-serif; }

/* Diagram */
figure.diagram { margin: 0; text-align: center; }
figure.diagram svg { max-width: 100%; height: auto; }
figure.diagram figcaption { color: var(--muted); font-size: .9rem; margin-top: .6rem; }
figure.diagram pre { text-align: left; }

/* Flashcards */
.cards { display: grid; grid-template-columns: repeat(auto-fill, minmax(15rem, 1fr)); gap: .9rem; }
.fc { perspective: 900px; background: none; border: 0; padding: 0; font: inherit; color: inherit; cursor: pointer; text-align: center; }
.fc-inner { display: grid; transition: transform .45s; transform-style: preserve-3d; min-height: 8rem; }
.fc[aria-pressed="true"] .fc-inner { transform: rotateY(180deg); }
.fc-face {
  grid-area: 1 / 1; display: flex; align-items: center; justify-content: center;
  padding: 1rem 1.1rem; border-radius: 12px; border: 1px solid var(--line);
  background: var(--bg); backface-visibility: hidden; -webkit-backface-visibility: hidden;
}
.fc-back { transform: rotateY(180deg); background: var(--accent-soft); }
.fc-face p { margin: 0; }
.fc:hover .fc-face { border-color: var(--accent); }
@media (prefers-reduced-motion: reduce) { .fc-inner { transition: none; } }

/* Callouts */
.w.callout { border-left-width: 4px; box-shadow: none; }
.callout.note { border-left-color: var(--note); background: var(--note-bg); }
.callout.warning { border-left-color: var(--warning); background: var(--warning-bg); }
.callout.misconception { border-left-color: var(--misconception); background: var(--misconception-bg); }
.callout.example { border-left-color: var(--example); background: var(--example-bg); }
.callout .w-title { margin-bottom: .35rem; }
.callout.note .w-title { color: var(--note); }
.callout.warning .w-title { color: var(--warning); }
.callout.misconception .w-title { color: var(--misconception); }
.callout.example .w-title { color: var(--example); }

/* Sandbox */
.w.sandbox { padding: .6rem; }
.w.sandbox iframe { display: block; width: 100%; border: 0; border-radius: 8px; background: #fff; }

/* End of document */
.end-card h2 { margin-top: 0; font-size: 1.15rem; padding-top: 0; }
.cal { display: grid; gap: .6rem; margin: .8rem 0; }
.cal-row { display: grid; grid-template-columns: 8.5rem 1fr 5.5rem; gap: .8rem; align-items: center; font-size: .92rem; }
.cal-bar { height: .6rem; border-radius: 99px; background: var(--line); overflow: hidden; }
.cal-bar > span { display: block; height: 100%; background: var(--accent); border-radius: 99px; transition: width .3s; }
.cal-row .n { text-align: right; color: var(--muted); font-variant-numeric: tabular-nums; }
"#;

#[cfg(test)]
mod tests {
    use super::DOC_CSS;

    #[test]
    fn braces_balance_and_hidden_rule_is_top_level() {
        let mut depth = 0i32;
        let mut hidden_depth = None;
        for (i, c) in DOC_CSS.char_indices() {
            match c {
                '{' => depth += 1,
                '}' => depth -= 1,
                _ => {}
            }
            assert!(depth >= 0, "unbalanced closing brace at byte {i}");
            if hidden_depth.is_none() && DOC_CSS[i..].starts_with("[hidden]") {
                hidden_depth = Some(depth);
            }
        }
        assert_eq!(depth, 0, "unbalanced braces");
        assert_eq!(hidden_depth, Some(0), "[hidden] rule missing or nested");
    }

    #[test]
    fn block_math_keeps_native_display() {
        assert!(DOC_CSS.contains("display: block math;"));
        assert!(!DOC_CSS.contains("math[display=\"block\"] { display: block;"));
    }
}
