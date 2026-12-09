//! Test stand-in for the `claude`, `gemini`, and `agy` CLIs: prints `FAKE_CLAUDE_OUTPUT`, exits
//! with `FAKE_CLAUDE_EXIT`. `FAKE_CLAUDE_PRINT_CWD=1` makes the result its working directory,
//! `FAKE_CLAUDE_PRINT_ARGS=1` its arguments (one per line), `FAKE_CLAUDE_PRINT_SYSTEM_MD=1` the
//! contents of the file pointed to by `GEMINI_SYSTEM_MD`, `FAKE_CLAUDE_PRINT_STDIN=1` the raw
//! stdin text, `FAKE_CLAUDE_PRINT_SCHEMA=1` the contents of the `--json-schema` file argument;
//! `FAKE_CLAUDE_SLEEP_MS` delays before answering. Set `FAKE_CLAUDE_GEMINI=1` for Gemini's
//! `{"response": ...}` envelope or `FAKE_CLAUDE_AGY=1` for `agy`'s `stream-json` result event.

use std::io::Read;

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
    if std::env::var("FAKE_CLAUDE_PRINT_SYSTEM_MD").is_ok() {
        let path = std::env::var("GEMINI_SYSTEM_MD").unwrap_or_default();
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        print_result(&text);
        return;
    }
    if std::env::var("FAKE_CLAUDE_PRINT_STDIN").is_ok() {
        let mut buf = String::new();
        let _ = std::io::stdin().read_to_string(&mut buf);
        print_result(&buf);
        return;
    }
    if std::env::var("FAKE_CLAUDE_PRINT_SCHEMA").is_ok() {
        let args: Vec<String> = std::env::args().collect();
        let path = args
            .iter()
            .position(|a| a == "--json-schema")
            .and_then(|i| args.get(i + 1))
            .cloned()
            .unwrap_or_default();
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        print_result(&text);
        return;
    }
    print!("{}", std::env::var("FAKE_CLAUDE_OUTPUT").unwrap_or_default());
    let code = std::env::var("FAKE_CLAUDE_EXIT").ok().and_then(|c| c.parse().ok()).unwrap_or(0);
    std::process::exit(code);
}

fn print_result(text: &str) {
    let v = if std::env::var("FAKE_CLAUDE_AGY").is_ok() {
        serde_json::json!({"event": "result", "result": {"status": "SUCCESS", "response": text}})
    } else if std::env::var("FAKE_CLAUDE_GEMINI").is_ok() {
        serde_json::json!({"response": text})
    } else {
        serde_json::json!({"type": "result", "is_error": false, "result": text})
    };
    print!("{v}");
}
