//! `cargo run -p lmd --example render -- tests/fixtures/showcase.lmd out.html`

use std::{env, error::Error, fs};

use lmd::{RenderOptions, parse, render_html};

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = env::args().skip(1);
    let (Some(input), Some(output)) = (args.next(), args.next()) else {
        return Err("usage: render <input.lmd> <output.html>".into());
    };
    let doc = parse(&fs::read_to_string(&input)?)?;
    let opts = RenderOptions { dark: None, lecture_id: "showcase".into() };
    fs::write(&output, render_html(&doc, &opts))?;
    Ok(())
}
