//! Lecture Markdown (`lmd`): CommonMark + TOML front matter + `widget:<kind>` JSON blocks.

mod frontmatter;
mod math;
mod parse;
mod render;
mod style;
mod widgets;

pub use frontmatter::{FrontMatter, LmdError};
pub use render::{RenderOptions, render_html};
pub use style::DOC_CSS;
pub use parse::{Block, Document, Issue, parse, validate};
pub use widgets::{
    Callout, CalloutStyle, Card, Diagram, Explain, FadedStep, Flashcards, Mcq, PlotSpec, Primer,
    Questions, Sandbox, Slider, SliderVar, Widget, Worked, widget_kinds,
};
