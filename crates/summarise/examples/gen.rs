//! Manual check: `cargo run -p summarise --example gen -- <transcript.txt> <out.lmd>`.
//! Runs the real `claude` CLI; not used by tests.

use summarise::{CliRunner, GenContext, GenStore, generate};
use tokio_util::sync::CancellationToken;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let (Some(input), Some(output)) = (args.next(), args.next()) else {
        return Err("usage: gen <transcript.txt> <out.lmd>".into());
    };
    let ctx = GenContext {
        title: "Example lecture".into(),
        course: "Example".into(),
        date: "2026-01-01".into(),
        source: "https://example.invalid/".into(),
        duration: "05:00".into(),
        background: "Second-year Computer Science undergraduate (Newcastle University)".into(),
        language: "English".into(),
        transcript_txt: std::fs::read_to_string(input)?,
        segments: Vec::new(),
    };
    let work = std::env::temp_dir().join("lecturise-gen-example");
    let store = GenStore::new(&work);
    let runner = CliRunner::new("claude", None);
    let doc = generate(&runner, &ctx, &store, |e| eprintln!("{e:?}"), CancellationToken::new()).await?;
    std::fs::write(output, doc)?;
    Ok(())
}
