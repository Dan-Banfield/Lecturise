use lmd::{Block, LmdError, Widget, parse, validate, widget_kinds};

const GOOD: &str = include_str!("fixtures/good.lmd");
const BAD: &str = include_str!("fixtures/bad_widget.lmd");

fn with_widget(kind: &str, json: &str) -> String {
    format!(
        "+++\ntitle=\"t\"\ncourse=\"c\"\ndate=\"d\"\nsource=\"s\"\nduration=\"1\"\n+++\n\n```widget:{kind}\n{json}\n```\n"
    )
}

#[test]
fn parses_front_matter() {
    let doc = parse(GOOD).unwrap();
    assert_eq!(doc.front.title, "Sorting Algorithms");
    assert_eq!(doc.front.course, "CSC2024");
    assert_eq!(doc.front.duration, "50:12");
}

#[test]
fn splits_markdown_and_widgets() {
    let doc = parse(GOOD).unwrap();
    let md = doc.blocks.iter().filter(|b| matches!(b, Block::Markdown(_))).count();
    let kinds: Vec<_> = doc
        .blocks
        .iter()
        .filter_map(|b| match b {
            Block::Widget { kind, result, .. } => {
                assert!(result.is_ok());
                Some(kind.as_str())
            }
            _ => None,
        })
        .collect();
    assert_eq!(md, 3);
    assert_eq!(kinds, ["quiz", "flashcards"]);
    assert!(matches!(&doc.blocks[1], Block::Widget { result: Ok(Widget::Quiz(_)), line: 13, .. }));
}

#[test]
fn unknown_kind_is_issue() {
    let issues = validate(&with_widget("poll", "{}"));
    assert_eq!(issues.len(), 1);
    assert!(issues[0].message.contains("unknown widget kind \"poll\""));
}

#[test]
fn quiz_answer_out_of_range() {
    let issues = validate(BAD);
    let quiz = issues.iter().find(|i| i.message.contains("answer")).unwrap();
    assert_eq!(quiz.line, 11);
}

#[test]
fn explanations_len_mismatch() {
    let issues = validate(&with_widget(
        "quiz",
        r#"{"question":"q","options":["a","b"],"answer":0,"explanations":["x"]}"#,
    ));
    assert_eq!(issues.len(), 1);
    assert!(issues[0].message.contains("explanations"));
}

#[test]
fn duplicate_flashcard_ids() {
    let issues = validate(&with_widget(
        "flashcards",
        r#"{"cards":[{"id":"a","front":"f","back":"b"},{"id":"a","front":"f","back":"b"}]}"#,
    ));
    assert_eq!(issues.len(), 1);
    assert!(issues[0].message.contains("duplicate flashcard id"));
}

#[test]
fn slider_needs_positive_step_and_increasing_plot_range() {
    let zero_step = r#"{"vars":[{"name":"p","min":0,"max":1,"step":0,"value":0.5}],"expr":"p","label":"l"}"#;
    let flat_plot = r#"{"vars":[{"name":"p","min":0,"max":1,"step":0.1,"value":0.5}],"expr":"p","label":"l","plot":{"x":"p","from":2,"to":2}}"#;
    for (json, needle) in [(zero_step, "step must be greater than 0"), (flat_plot, "plot from must be less than to")] {
        let issues = validate(&with_widget("slider", json));
        assert!(issues.iter().any(|i| i.message.contains(needle)), "{issues:?}");
    }
}

#[test]
fn missing_front_matter_is_fatal() {
    assert!(matches!(parse("# Just markdown\n"), Err(LmdError::MissingFrontMatter)));
    assert!(!validate("# Just markdown\n").is_empty());
}

#[test]
fn validate_good_is_empty() {
    assert!(validate(GOOD).is_empty());
}

#[test]
fn bad_json_and_slider_and_sandbox_checks() {
    assert!(validate(&with_widget("quiz", "{nope")).iter().any(|i| i.message.contains("JSON")));
    let s = r#"{"vars":[{"name":"x","min":0,"max":1,"step":0.1,"value":5}],"expr":"x","label":"l"}"#;
    assert_eq!(validate(&with_widget("slider", s)).len(), 1);
    assert_eq!(validate(&with_widget("sandbox", r#"{"html":"","height":50}"#)).len(), 1);
    assert_eq!(widget_kinds().len(), 11);
}

fn doc_with(body: &str) -> String {
    format!("+++\ntitle=\"t\"\ncourse=\"c\"\ndate=\"d\"\nsource=\"s\"\nduration=\"1\"\n+++\n\n{body}")
}

fn widget_count(src: &str) -> usize {
    parse(src).unwrap().blocks.iter().filter(|b| matches!(b, Block::Widget { .. })).count()
}

#[test]
fn fence_in_list_item_stays_markdown() {
    let doc = parse(&doc_with("- item\n\n  ```widget:quiz\n  {}\n  ```\n\nafter\n")).unwrap();
    assert_eq!(widget_count(&doc_with("- item\n\n  ```widget:quiz\n  {}\n  ```\n")), 0);
    assert!(doc.blocks.iter().all(|b| matches!(b, Block::Markdown(_))));
}

#[test]
fn fence_in_blockquote_stays_markdown() {
    let src = doc_with("> quote\n>\n> ```widget:quiz\n> {}\n> ```\n\nafter\n");
    assert_eq!(widget_count(&src), 0);
    assert!(validate(&src).is_empty());
}

#[test]
fn tilde_fence_is_widget() {
    let src = doc_with("~~~widget:diagram\n{\"mermaid\":\"graph TD\"}\n~~~\n");
    assert_eq!(widget_count(&src), 1);
    assert!(validate(&src).is_empty());
}

#[test]
fn crlf_document_has_no_cr_and_correct_line() {
    let src = GOOD.replace('\n', "\r\n");
    let doc = parse(&src).unwrap();
    for b in &doc.blocks {
        if let Block::Markdown(m) = b {
            assert!(!m.contains('\r'));
        }
    }
    assert!(matches!(&doc.blocks[1], Block::Widget { line: 13, result: Ok(_), .. }));
}

#[test]
fn indented_fence_stays_markdown() {
    assert_eq!(widget_count(&doc_with("    ```widget:quiz\n    {}\n    ```\n")), 0);
}

#[test]
fn unknown_kind_wins_over_bad_json() {
    let issues = validate(&with_widget("poll", "{broken"));
    assert!(issues[0].message.contains("unknown widget kind \"poll\""));
}
