//! Test stand-in for the `claude` CLI: prints `FAKE_CLAUDE_OUTPUT`, exits with `FAKE_CLAUDE_EXIT`.

fn main() {
    print!("{}", std::env::var("FAKE_CLAUDE_OUTPUT").unwrap_or_default());
    let code = std::env::var("FAKE_CLAUDE_EXIT").ok().and_then(|c| c.parse().ok()).unwrap_or(0);
    std::process::exit(code);
}
