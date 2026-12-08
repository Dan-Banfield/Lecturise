//! Lecture Markdown (`lmd`): CommonMark + TOML front matter + `widget:<kind>` JSON blocks.

mod frontmatter;
mod parse;
mod widgets;

pub use frontmatter::{FrontMatter, LmdError};
pub use parse::{Block, Document, Issue, parse, validate};
pub use widgets::{
    Callout, CalloutStyle, Card, Diagram, FadedStep, Flashcards, Mcq, PlotSpec, Sandbox, Slider,
    SliderVar, Widget, widget_kinds,
};
