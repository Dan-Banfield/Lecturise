use crate::GenContext;

/// Style guide plus widget reference, included in every generation prompt.
pub const STYLE_GUIDE: &str = include_str!("prompts/style_guide.md");

const REFERENCE_MARKER: &str = "\n# Widget reference";

/// The style guide without the widget reference, for passes that write no widgets.
fn principles() -> &'static str {
    STYLE_GUIDE.split_once(REFERENCE_MARKER).map_or(STYLE_GUIDE, |(head, _)| head)
}

fn reader_block(ctx: &GenContext) -> String {
    format!(
        "# This lecture\n\nTitle: {}\nCourse: {}\nDate: {}\nDuration: {}\n\n\
         Reader background level: {}\nWrite in: {}\n",
        ctx.title, ctx.course, ctx.date, ctx.duration, ctx.background, ctx.language
    )
}

/// System prompt for passes that write document text and widgets.
pub fn writer_system(ctx: &GenContext, role: &str) -> String {
    format!("{role}\n\n{}\n{STYLE_GUIDE}", reader_block(ctx))
}

/// System prompt for analysis passes (outline, coverage): principles only, no widget syntax.
pub fn analyst_system(ctx: &GenContext, role: &str) -> String {
    format!("{role}\n\n{}\n{}", reader_block(ctx), principles())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::ctx;
    use lmd::widget_kinds as widget_kinds_for_tests;

    #[test]
    fn prompt_contains_background_and_language() {
        let mut c = ctx();
        c.background = "Final-year maths student".into();
        c.language = "Welsh".into();
        for system in [writer_system(&c, "role"), analyst_system(&c, "role")] {
            assert!(system.contains("Final-year maths student"));
            assert!(system.contains("Welsh"));
            assert!(system.contains("Never invent lecture content"));
            assert!(system.contains("lecture order"));
            assert!(system.contains("prerequisite"));
        }
    }

    #[test]
    fn analyst_prompt_omits_widget_reference() {
        let c = ctx();
        assert!(writer_system(&c, "r").contains("```widget:quiz"));
        assert!(!analyst_system(&c, "r").contains("```widget:quiz"));
    }

    #[test]
    fn style_guide_mentions_every_widget_kind() {
        for kind in widget_kinds_for_tests().iter() {
            assert!(
                STYLE_GUIDE.contains(&format!("```widget:{kind}\n")),
                "style guide has no example for widget kind {kind}"
            );
            assert!(STYLE_GUIDE.contains(&format!("## {kind}\n")), "no section for {kind}");
        }
    }

    #[test]
    fn style_guide_examples_are_valid_lmd() {
        let doc = format!(
            "+++\ntitle = \"t\"\ncourse = \"c\"\ndate = \"d\"\nsource = \"s\"\nduration = \"1\"\n+++\n\n{STYLE_GUIDE}"
        );
        assert_eq!(lmd::validate(&doc), vec![]);
        let parsed = lmd::parse(&doc).unwrap();
        let widgets = parsed.blocks.iter().filter(|b| matches!(b, lmd::Block::Widget { .. })).count();
        assert_eq!(widgets, lmd::widget_kinds().len());
    }
}
