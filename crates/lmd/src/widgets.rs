use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mcq {
    pub question: String,
    pub options: Vec<String>,
    pub answer: usize,
    pub explanations: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FadedStep {
    pub text: String,
    pub blank: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SliderVar {
    pub name: String,
    pub min: f64,
    pub max: f64,
    pub step: f64,
    pub value: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlotSpec {
    pub x: String,
    pub from: f64,
    pub to: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Card {
    pub id: String,
    pub front: String,
    pub back: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CalloutStyle {
    Note,
    Warning,
    Misconception,
    Example,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Explain {
    pub prompt: String,
    pub model_answer: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Questions {
    pub questions: Vec<Mcq>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Worked {
    pub title: String,
    pub steps: Vec<String>,
    pub faded: Option<Vec<FadedStep>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Primer {
    pub title: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Slider {
    pub vars: Vec<SliderVar>,
    pub expr: String,
    pub label: String,
    pub plot: Option<PlotSpec>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Diagram {
    pub mermaid: String,
    pub caption: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Flashcards {
    pub cards: Vec<Card>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Callout {
    pub style: CalloutStyle,
    pub title: Option<String>,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sandbox {
    pub html: String,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Widget {
    Pretest { questions: Vec<Mcq> },
    Quiz(Mcq),
    Mixed { questions: Vec<Mcq> },
    Explain(Explain),
    Worked(Worked),
    Primer(Primer),
    Slider(Slider),
    Diagram(Diagram),
    Flashcards(Flashcards),
    Callout(Callout),
    Sandbox(Sandbox),
}

const KINDS: &[&str] = &[
    "pretest",
    "quiz",
    "mixed",
    "explain",
    "worked",
    "primer",
    "slider",
    "diagram",
    "flashcards",
    "callout",
    "sandbox",
];

/// All widget kind names, for prompts.
pub fn widget_kinds() -> &'static [&'static str] {
    KINDS
}

impl Widget {
    /// Builds and semantically checks a widget from its kind and JSON props.
    pub fn from_json(kind: &str, value: Value) -> Result<Widget, String> {
        fn de<T: serde::de::DeserializeOwned>(v: Value) -> Result<T, String> {
            serde_json::from_value(v).map_err(|e| e.to_string())
        }
        let widget = match kind {
            "pretest" => Widget::Pretest { questions: de::<Questions>(value)?.questions },
            "quiz" => Widget::Quiz(de(value)?),
            "mixed" => Widget::Mixed { questions: de::<Questions>(value)?.questions },
            "explain" => Widget::Explain(de(value)?),
            "worked" => Widget::Worked(de(value)?),
            "primer" => Widget::Primer(de(value)?),
            "slider" => Widget::Slider(de(value)?),
            "diagram" => Widget::Diagram(de(value)?),
            "flashcards" => Widget::Flashcards(de(value)?),
            "callout" => Widget::Callout(de(value)?),
            "sandbox" => Widget::Sandbox(de(value)?),
            other => return Err(format!("unknown widget kind \"{other}\"")),
        };
        widget.check()?;
        Ok(widget)
    }

    fn check(&self) -> Result<(), String> {
        match self {
            Widget::Pretest { questions } | Widget::Mixed { questions } => {
                if questions.is_empty() {
                    return Err("questions must not be empty".into());
                }
                questions.iter().try_for_each(check_mcq)
            }
            Widget::Quiz(q) => check_mcq(q),
            Widget::Slider(s) => {
                s.vars.iter().try_for_each(check_var)?;
                match &s.plot {
                    Some(p) if p.from >= p.to => Err("plot from must be less than to".into()),
                    _ => Ok(()),
                }
            }
            Widget::Flashcards(f) => check_cards(&f.cards),
            Widget::Sandbox(s) if !(100..=1200).contains(&s.height) => {
                Err(format!("sandbox height {} outside 100..=1200", s.height))
            }
            Widget::Primer(p) if p.body.contains("```widget:") || p.body.contains("~~~widget:") => {
                Err("primer body must not contain widgets".into())
            }
            _ => Ok(()),
        }
    }
}

fn check_mcq(q: &Mcq) -> Result<(), String> {
    let n = q.options.len();
    if !(2..=6).contains(&n) {
        return Err(format!("expected 2 to 6 options, found {n}"));
    }
    if q.answer >= n {
        return Err(format!("answer {} out of range for {n} options", q.answer));
    }
    if q.explanations.len() != n {
        return Err(format!(
            "expected {n} explanations (one per option), found {}",
            q.explanations.len()
        ));
    }
    Ok(())
}

fn check_var(v: &SliderVar) -> Result<(), String> {
    if v.min >= v.max {
        return Err(format!("slider variable \"{}\": min must be less than max", v.name));
    }
    if v.step <= 0.0 {
        return Err(format!("slider variable \"{}\": step must be greater than 0", v.name));
    }
    if !(v.min..=v.max).contains(&v.value) {
        return Err(format!("slider variable \"{}\": value outside min..=max", v.name));
    }
    Ok(())
}

fn check_cards(cards: &[Card]) -> Result<(), String> {
    let mut seen = std::collections::HashSet::new();
    for c in cards {
        if c.id.is_empty() {
            return Err("flashcard id must not be empty".into());
        }
        if !seen.insert(c.id.as_str()) {
            return Err(format!("duplicate flashcard id \"{}\"", c.id));
        }
    }
    Ok(())
}
