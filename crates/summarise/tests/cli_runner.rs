use summarise::{ClaudeRequest, CliRunner, Runner, SummariseError};

fn runner(output: &str, exit: i32) -> CliRunner {
    let mut r = CliRunner::new(env!("CARGO_BIN_EXE_fake-claude"), None);
    r.env = vec![
        ("FAKE_CLAUDE_OUTPUT".into(), output.into()),
        ("FAKE_CLAUDE_EXIT".into(), exit.to_string()),
    ];
    r
}

fn req() -> ClaudeRequest {
    ClaudeRequest { system: "sys".into(), stdin: "x".repeat(1_000_000), json_schema: None }
}

#[tokio::test]
async fn cli_runner_parses_result() {
    let out = r#"{"type":"result","is_error":false,"result":"hello **world**"}"#;
    assert_eq!(runner(out, 0).run(req()).await.unwrap(), "hello **world**");
}

#[tokio::test]
async fn cli_runner_prefers_structured_output() {
    let out = r#"{"type":"result","is_error":false,"result":"ignored","structured_output":{"a":[1,2]}}"#;
    assert_eq!(runner(out, 0).run(req()).await.unwrap(), r#"{"a":[1,2]}"#);
}

#[tokio::test]
async fn cli_runner_is_error_maps_to_claude_error() {
    let out = r#"{"type":"result","is_error":true,"result":"Not logged in"}"#;
    for exit in [0, 1] {
        match runner(out, exit).run(req()).await {
            Err(SummariseError::Claude(m)) => assert_eq!(m, "Not logged in"),
            other => panic!("unexpected {other:?}"),
        }
    }
}

#[tokio::test]
async fn empty_result_is_a_bad_response() {
    let out = r#"{"type":"result","is_error":false,"result":"  \n"}"#;
    assert!(matches!(runner(out, 0).run(req()).await, Err(SummariseError::BadResponse(_))));
}

#[tokio::test]
async fn nonzero_exit_without_json_is_claude_error() {
    match runner("", 3).run(req()).await {
        Err(SummariseError::Claude(_)) => {}
        other => panic!("unexpected {other:?}"),
    }
    match runner("garbage", 0).run(req()).await {
        Err(SummariseError::Claude(m)) => assert!(m.contains("garbage")),
        other => panic!("unexpected {other:?}"),
    }
}

#[tokio::test]
async fn missing_binary_is_claude_missing() {
    let r = CliRunner::new("/nonexistent/claude-binary", None);
    assert!(matches!(r.run(req()).await, Err(SummariseError::ClaudeMissing)));
    assert_eq!(
        SummariseError::ClaudeMissing.to_string(),
        "Claude CLI not found — install Claude Code and sign in"
    );
}

fn echo_runner(var: &str) -> CliRunner {
    let mut r = CliRunner::new(env!("CARGO_BIN_EXE_fake-claude"), None);
    r.env = vec![(var.into(), "1".into())];
    r
}

#[tokio::test]
async fn call_is_isolated_from_the_users_claude_setup() {
    let args = echo_runner("FAKE_CLAUDE_PRINT_ARGS").run(req()).await.unwrap();
    let args: Vec<&str> = args.lines().collect();
    let i = args.iter().position(|a| *a == "--setting-sources").unwrap();
    assert_eq!(args[i + 1], "project");
    assert!(args.contains(&"--strict-mcp-config"));
    assert!(!args.contains(&"--bare"));

    let cwd = echo_runner("FAKE_CLAUDE_PRINT_CWD").run(req()).await.unwrap();
    let here = std::env::current_dir().unwrap();
    assert_ne!(std::path::Path::new(&cwd), here);
    assert!(!std::path::Path::new(&cwd).exists(), "temp dir is removed after the call");
}

#[tokio::test]
async fn slow_claude_is_killed_with_a_clear_error() {
    let mut r = CliRunner::new(env!("CARGO_BIN_EXE_fake-claude"), None);
    r.env = vec![("FAKE_CLAUDE_SLEEP_MS".into(), "5000".into())];
    r.timeout = std::time::Duration::from_millis(200);
    let start = std::time::Instant::now();
    match r.run(req()).await {
        Err(SummariseError::Claude(m)) => {
            assert_eq!(m, "Claude took too long to respond (15 min) — try again")
        }
        other => panic!("unexpected {other:?}"),
    }
    assert!(start.elapsed() < std::time::Duration::from_secs(3));
}
