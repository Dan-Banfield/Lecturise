use lmd::{RenderOptions, parse, render_html};

const FRONT: &str = "+++\ntitle = \"T\"\ncourse = \"C\"\ndate = \"2026-12-08\"\nsource = \"https://example.com/v\"\nduration = \"10:00\"\n+++\n\n";

fn opts() -> RenderOptions {
    RenderOptions { dark: None, lecture_id: "lec-1".into() }
}

fn render(body: &str) -> String {
    let doc = parse(&format!("{FRONT}{body}")).expect("parse");
    render_html(&doc, &opts())
}

/// The rendered document body up to the first script (excludes inlined CSS and JS).
fn body_markup(html: &str) -> &str {
    let start = html.find("<body").expect("body");
    let end = html.find("<script").expect("script");
    &html[start..end]
}

#[test]
fn render_good() {
    let src = include_str!("fixtures/good.lmd");
    let html = render_html(&parse(src).expect("parse"), &opts());
    assert!(html.starts_with("<!DOCTYPE html>"));
    insta::assert_snapshot!(body_markup(&html));
}

#[test]
fn invalid_widget_renders_error_box() {
    let src = include_str!("fixtures/bad_widget.lmd");
    let html = render_html(&parse(src).expect("parse"), &opts());
    assert!(html.contains("<div class=\"w-error\">Widget "), "{}", body_markup(&html));
    assert!(html.contains("(line "));
}

#[test]
fn inline_math_becomes_mathml() {
    let html = render("Energy is $x^2$ here.");
    assert!(html.contains("<math"));
    assert!(!html.contains("$x^2$"));
}

#[test]
fn display_math_is_block_mathml() {
    let html = render("$$\\frac{a}{b}$$");
    assert!(html.contains("display=\"block\""), "{}", body_markup(&html));
}

#[test]
fn bad_math_kept_as_code() {
    let html = render("Broken $\\frac$ math.");
    assert!(html.contains("<code class=\"math-error\">\\frac</code>"), "{}", body_markup(&html));
}

#[test]
fn math_in_code_is_untouched() {
    let html = render("Use `$x^2$` literally.");
    assert!(html.contains("<code>$x^2$</code>"));
    assert!(!body_markup(&html).contains("<math"));
}

#[test]
fn raw_html_is_escaped_not_passed_through() {
    let html = render("Hi <img src=x onerror=alert(1)> there\n\n<div>block</div>");
    let body = body_markup(&html);
    assert!(!body.contains("<img"), "{body}");
    assert!(!body.contains("<div>block"), "{body}");
    assert!(body.contains("&lt;img"));
}

#[test]
fn headings_get_slugged_ids() {
    let html = render("## Key terms\n\n## Key terms\n\n## Über: Cost & Time!");
    assert!(html.contains("<h2 id=\"key-terms\">"));
    assert!(html.contains("<h2 id=\"key-terms-2\">"));
    assert!(html.contains("id=\"über-cost-time\""));
}

#[test]
fn mermaid_only_when_diagram() {
    let src = include_str!("fixtures/good.lmd");
    let plain = render_html(&parse(src).expect("parse"), &opts());
    assert!(plain.len() < 200_000, "unexpected size {}", plain.len());
    let with = render("```widget:diagram\n{\"mermaid\":\"graph TD; A-->B\"}\n```\n");
    assert!(with.len() > 1_000_000, "mermaid library missing, size {}", with.len());
}

#[test]
fn props_are_html_escaped() {
    let html = render(
        "```widget:quiz\n{\"question\":\"q\",\"options\":[\"</script><b>\",\"b\"],\"answer\":1,\"explanations\":[\"x\",\"y\"]}\n```\n",
    );
    assert!(!html.contains("</script><b>"));
    assert!(html.contains("&amp;lt;/script&amp;gt;"), "{}", body_markup(&html));
    // Widget markup contract.
    assert!(html.contains("<div class=\"w\" data-kind=\"quiz\" data-id=\"w1\" data-props=\""));
}

#[test]
fn widget_text_fields_render_math() {
    let html = render(
        "```widget:quiz\n{\"question\":\"q\",\"options\":[\"$x^2$\",\"b\"],\"answer\":1,\"explanations\":[\"x\",\"y\"]}\n```\n",
    );
    assert!(html.contains("&lt;math"), "{}", body_markup(&html));
}

#[test]
fn sandbox_has_sandbox_attr_without_same_origin() {
    let html = render("```widget:sandbox\n{\"html\":\"<p>hi</p>\",\"height\":200}\n```\n");
    assert!(html.contains("data-kind=\"sandbox\""));
    let runtime = include_str!("../assets/runtime.js");
    assert!(runtime.contains("sandbox=\"allow-scripts\""));
    assert!(!runtime.contains("allow-same-origin"));
}

#[test]
fn csp_and_theme_options() {
    let html = render("hi");
    assert!(html.contains(
        "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; frame-src 'self' about: data:"
    ));
    assert!(html.contains("data-lecture=\"lec-1\""));
    assert!(html.contains("<html lang=\"en\">"));
    let doc = parse(&format!("{FRONT}hi")).expect("parse");
    let dark = render_html(&doc, &RenderOptions { dark: Some(true), lecture_id: "x".into() });
    assert!(dark.contains("data-theme=\"dark\""));
}

#[test]
fn javascript_links_are_neutralised() {
    let html = render("[x](javascript:alert(1))");
    assert!(html.contains("href=\"#\""));
    assert!(!body_markup(&html).contains("javascript:"));
}

#[test]
fn html_inside_math_text_is_escaped() {
    let html = render("$\\text{<img src=x onerror=alert(1)>}$");
    assert!(!body_markup(&html).contains("<img"), "{}", body_markup(&html));
}
