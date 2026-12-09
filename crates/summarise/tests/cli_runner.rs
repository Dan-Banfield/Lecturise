use summarise::{AgyRunner, ClaudeRequest, CliRunner, GeminiRunner, Runner, SummariseError};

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

fn gemini_runner(output: &str, exit: i32) -> GeminiRunner {
    let mut r = GeminiRunner::new(env!("CARGO_BIN_EXE_fake-claude"), None);
    r.env = vec![
        ("FAKE_CLAUDE_OUTPUT".into(), output.into()),
        ("FAKE_CLAUDE_EXIT".into(), exit.to_string()),
    ];
    r
}

fn gemini_echo_runner(var: &str, model: Option<&str>) -> GeminiRunner {
    let mut r = GeminiRunner::new(env!("CARGO_BIN_EXE_fake-claude"), model.map(str::to_string));
    r.env = vec![("FAKE_CLAUDE_GEMINI".into(), "1".into()), (var.into(), "1".into())];
    r
}

#[tokio::test]
async fn gemini_runner_parses_response_and_strips_json_fences() {
    let out = r#"{"response":"hello **gemini**"}"#;
    assert_eq!(gemini_runner(out, 0).run(req()).await.unwrap(), "hello **gemini**");

    let fenced = serde_json::json!({
        "response": "```json\n{\"a\":[1,2]}\n```"
    })
    .to_string();
    let schema_req = ClaudeRequest { json_schema: Some(r#"{"type":"object"}"#.into()), ..req() };
    assert_eq!(gemini_runner(&fenced, 0).run(schema_req).await.unwrap(), r#"{"a":[1,2]}"#);

    let prefixed = format!("Warning: some CLI notice\n{out}");
    assert_eq!(gemini_runner(&prefixed, 0).run(req()).await.unwrap(), "hello **gemini**");
}

#[tokio::test]
async fn gemini_runner_errors_and_missing_binary() {
    let err_out = r#"{"status":"error","error":{"code":41,"message":"Not signed in"},"response":null}"#;
    for exit in [0, 1] {
        match gemini_runner(err_out, exit).run(req()).await {
            Err(SummariseError::Gemini(m)) => assert_eq!(m, "Not signed in"),
            other => panic!("unexpected {other:?}"),
        }
    }

    let empty = r#"{"response":"   \n"}"#;
    assert!(matches!(gemini_runner(empty, 0).run(req()).await, Err(SummariseError::BadResponse(_))));

    match gemini_runner("", 2).run(req()).await {
        Err(SummariseError::Gemini(_)) => {}
        other => panic!("unexpected {other:?}"),
    }
    match gemini_runner("garbage", 0).run(req()).await {
        Err(SummariseError::Gemini(m)) => assert!(m.contains("garbage")),
        other => panic!("unexpected {other:?}"),
    }

    let missing = GeminiRunner::new("/nonexistent/gemini-binary", None);
    assert!(matches!(missing.run(req()).await, Err(SummariseError::GeminiMissing)));
    assert_eq!(
        SummariseError::GeminiMissing.to_string(),
        "Gemini CLI not found — install the Gemini CLI and sign in"
    );
}

#[tokio::test]
async fn gemini_call_is_isolated_passes_model_and_system_md() {
    let args = gemini_echo_runner("FAKE_CLAUDE_PRINT_ARGS", Some("gemini-2.5-pro"))
        .run(req())
        .await
        .unwrap();
    let args: Vec<&str> = args.lines().collect();
    assert!(args.contains(&"--output-format"));
    assert!(args.contains(&"json"));
    assert!(args.contains(&"--extensions"));
    assert!(args.contains(&"none"));
    let m = args.iter().position(|a| *a == "--model").unwrap();
    assert_eq!(args[m + 1], "gemini-2.5-pro");

    let cwd = gemini_echo_runner("FAKE_CLAUDE_PRINT_CWD", None).run(req()).await.unwrap();
    assert_ne!(std::path::Path::new(&cwd), std::env::current_dir().unwrap());
    assert!(!std::path::Path::new(&cwd).exists(), "temp dir is removed after the call");

    let schema_req = ClaudeRequest {
        system: "Be concise.".into(),
        stdin: "hi".into(),
        json_schema: Some(r#"{"type":"object"}"#.into()),
    };
    let sys_md = gemini_echo_runner("FAKE_CLAUDE_PRINT_SYSTEM_MD", None)
        .run(schema_req)
        .await
        .unwrap();
    assert!(sys_md.contains("Be concise."));
    assert!(sys_md.contains(r#"{"type":"object"}"#));
}

#[tokio::test]
async fn slow_gemini_is_killed_with_a_clear_error() {
    let mut r = GeminiRunner::new(env!("CARGO_BIN_EXE_fake-claude"), None);
    r.env = vec![("FAKE_CLAUDE_SLEEP_MS".into(), "5000".into())];
    r.timeout = std::time::Duration::from_millis(200);
    let start = std::time::Instant::now();
    match r.run(req()).await {
        Err(SummariseError::Gemini(m)) => {
            assert_eq!(m, "Gemini took too long to respond (15 min) — try again")
        }
        other => panic!("unexpected {other:?}"),
    }
    assert!(start.elapsed() < std::time::Duration::from_secs(3));
}

fn agy_runner(output: &str, exit: i32) -> AgyRunner {
    let mut r = AgyRunner::new(env!("CARGO_BIN_EXE_fake-claude"), None);
    r.env = vec![
        ("FAKE_CLAUDE_OUTPUT".into(), output.into()),
        ("FAKE_CLAUDE_EXIT".into(), exit.to_string()),
    ];
    r
}

fn agy_echo_runner(flag: &str, model: Option<&str>) -> AgyRunner {
    let mut r = AgyRunner::new(env!("CARGO_BIN_EXE_fake-claude"), model.map(str::to_string));
    r.env = vec![("FAKE_CLAUDE_AGY".into(), "1".into()), (flag.into(), "1".into())];
    r
}

#[tokio::test]
async fn agy_runner_parses_stream_json_and_prefers_structured_output() {
    let stream = concat!(
        r#"{"event":"init","conversation_id":"c1","init":{"cwd":"/tmp"}}"#,
        "\n",
        r#"{"event":"step_update","step_update":{"step_type":"agent_response","text_delta":"hi"}}"#,
        "\n",
        r#"{"event":"result","result":{"status":"SUCCESS","response":"hello **world**"}}"#,
        "\n"
    );
    assert_eq!(agy_runner(stream, 0).run(req()).await.unwrap(), "hello **world**");

    let structured = r#"{"event":"result","result":{"status":"SUCCESS","response":"ignored","structured_output":{"sections":[1,2]}}}"#;
    let json_req = ClaudeRequest {
        system: "sys".into(),
        stdin: "hi".into(),
        json_schema: Some(r#"{"type":"object"}"#.into()),
    };
    assert_eq!(agy_runner(structured, 0).run(json_req).await.unwrap(), r#"{"sections":[1,2]}"#);
}

#[tokio::test]
async fn agy_runner_errors_and_missing_binary() {
    let err = r#"{"event":"result","result":{"status":"ERROR","response":"","error":"invalid model"}}"#;
    for exit in [0, 1] {
        match agy_runner(err, exit).run(req()).await {
            Err(SummariseError::Agy(m)) => assert_eq!(m, "invalid model"),
            other => panic!("unexpected {other:?}"),
        }
    }

    let empty = r#"{"event":"result","result":{"status":"SUCCESS","response":"   \n"}}"#;
    assert!(matches!(agy_runner(empty, 0).run(req()).await, Err(SummariseError::BadResponse(_))));

    match agy_runner("", 2).run(req()).await {
        Err(SummariseError::Agy(_)) => {}
        other => panic!("unexpected {other:?}"),
    }
    match agy_runner("garbage", 0).run(req()).await {
        Err(SummariseError::Agy(m)) => assert!(m.contains("garbage")),
        other => panic!("unexpected {other:?}"),
    }

    let missing = AgyRunner::new("/nonexistent/agy-binary", None);
    assert!(matches!(missing.run(req()).await, Err(SummariseError::AgyMissing)));
    assert_eq!(
        SummariseError::AgyMissing.to_string(),
        "Antigravity CLI (agy) not found — install Antigravity CLI and sign in"
    );
}

#[tokio::test]
async fn agy_call_is_isolated_passes_flags_schema_and_stream_stdin() {
    let args = agy_echo_runner("FAKE_CLAUDE_PRINT_ARGS", Some("gemini-4-hydrogen-high"))
        .run(req())
        .await
        .unwrap();
    let args: Vec<&str> = args.lines().collect();
    assert!(args.contains(&"--input-format"));
    assert!(args.contains(&"--output-format"));
    assert!(args.contains(&"stream-json"));
    assert!(args.contains(&"--disable-slash-commands"));
    let m = args.iter().position(|a| *a == "--model").unwrap();
    assert_eq!(args[m + 1], "gemini-4-hydrogen-high");

    let cwd = agy_echo_runner("FAKE_CLAUDE_PRINT_CWD", None).run(req()).await.unwrap();
    assert_ne!(std::path::Path::new(&cwd), std::env::current_dir().unwrap());
    assert!(!std::path::Path::new(&cwd).exists(), "temp dir is removed after the call");

    let schema_req = ClaudeRequest {
        system: "Be concise.".into(),
        stdin: "transcript body".into(),
        json_schema: Some(r#"{"type":"object"}"#.into()),
    };
    let schema = agy_echo_runner("FAKE_CLAUDE_PRINT_SCHEMA", None)
        .run(schema_req.clone())
        .await
        .unwrap();
    assert_eq!(schema, r#"{"type":"object"}"#);

    let stdin_raw = agy_echo_runner("FAKE_CLAUDE_PRINT_STDIN", None)
        .run(schema_req)
        .await
        .unwrap();
    let parsed: serde_json::Value = serde_json::from_str(stdin_raw.trim()).unwrap();
    assert_eq!(parsed["event"], "user");
    let content = parsed["message"]["content"].as_str().unwrap();
    assert!(content.contains("Be concise."));
    assert!(content.contains("transcript body"));
}

#[tokio::test]
async fn slow_agy_is_killed_with_a_clear_error() {
    let mut r = AgyRunner::new(env!("CARGO_BIN_EXE_fake-claude"), None);
    r.env = vec![("FAKE_CLAUDE_SLEEP_MS".into(), "5000".into())];
    r.timeout = std::time::Duration::from_millis(200);
    let start = std::time::Instant::now();
    match r.run(req()).await {
        Err(SummariseError::Agy(m)) => {
            assert_eq!(m, "Antigravity took too long to respond (15 min) — try again")
        }
        other => panic!("unexpected {other:?}"),
    }
    assert!(start.elapsed() < std::time::Duration::from_secs(3));
}
