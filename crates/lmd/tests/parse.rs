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
