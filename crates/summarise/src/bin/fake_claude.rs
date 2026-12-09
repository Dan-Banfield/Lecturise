//! Test stand-in for the `claude` CLI: prints `FAKE_CLAUDE_OUTPUT`, exits with `FAKE_CLAUDE_EXIT`.
//! `FAKE_CLAUDE_PRINT_CWD=1` makes the result its working directory, `FAKE_CLAUDE_PRINT_ARGS=1`
//! its arguments (one per line); `FAKE_CLAUDE_SLEEP_MS` delays before answering.

fn main() {
    if let Some(ms) = std::env::var("FAKE_CLAUDE_SLEEP_MS").ok().and_then(|m| m.parse().ok()) {
        std::thread::sleep(std::time::Duration::from_millis(ms));
    }
    if std::env::var("FAKE_CLAUDE_PRINT_CWD").is_ok() {
        let cwd = std::env::current_dir().unwrap_or_default();
        print_result(&cwd.display().to_string());
        return;
    }
    if std::env::var("FAKE_CLAUDE_PRINT_ARGS").is_ok() {
        let args: Vec<String> = std::env::args().skip(1).collect();
        print_result(&args.join("\n"));
        return;
    }
    print!("{}", std::env::var("FAKE_CLAUDE_OUTPUT").unwrap_or_default());
    let code = std::env::var("FAKE_CLAUDE_EXIT").ok().and_then(|c| c.parse().ok()).unwrap_or(0);
    std::process::exit(code);
}

fn print_result(text: &str) {
    let v = serde_json::json!({"type": "result", "is_error": false, "result": text});
    print!("{v}");
}
