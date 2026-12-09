use std::future::Future;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use serde_json::Value;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::SummariseError;

/// One call to Claude: the system prompt, the stdin payload, and an optional output schema.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeRequest {
    pub system: String,
    pub stdin: String,
    pub json_schema: Option<String>,
}

pub trait Runner: Send + Sync {
    fn run(&self, req: ClaudeRequest) -> impl Future<Output = Result<String, SummariseError>> + Send;
}

/// Runs the local `claude` CLI. Dropping the returned future kills the child process.
#[derive(Debug, Clone)]
pub struct CliRunner {
    /// Executable, normally `claude`.
    pub bin: PathBuf,
    pub model: Option<String>,
    /// Extra environment variables for the child process.
    pub env: Vec<(String, String)>,
    /// Longest a single call may take before the child is killed.
    pub timeout: Duration,
}

/// Default per-call limit.
pub const CALL_TIMEOUT: Duration = Duration::from_secs(15 * 60);
const CLAUDE_TIMEOUT_MESSAGE: &str = "Claude took too long to respond (15 min) — try again";
const GEMINI_TIMEOUT_MESSAGE: &str = "Gemini took too long to respond (15 min) — try again";
const AGY_TIMEOUT_MESSAGE: &str = "Antigravity took too long to respond (15 min) — try again";

impl CliRunner {
    pub fn new(bin: impl Into<PathBuf>, model: Option<String>) -> Self {
        Self { bin: bin.into(), model, env: Vec::new(), timeout: CALL_TIMEOUT }
    }

    fn command(&self, req: &ClaudeRequest, cwd: &std::path::Path) -> Command {
        let mut cmd = Command::new(&self.bin);
        // An empty directory, so no project CLAUDE.md or settings are picked up.
        cmd.current_dir(cwd);
        cmd.args(["-p", "--output-format", "json", "--tools", "", "--no-session-persistence"])
            .arg("--system-prompt")
            .arg(&req.system)
            // Ignore the user's own Claude Code user/local settings and MCP servers.
            .args(["--setting-sources", "project", "--strict-mcp-config"]);
        if let Some(schema) = &req.json_schema {
            cmd.arg("--json-schema").arg(schema);
        }
        if let Some(model) = &self.model {
            cmd.arg("--model").arg(model);
        }
        cmd.envs(self.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        cmd
    }
}

impl Runner for CliRunner {
    async fn run(&self, req: ClaudeRequest) -> Result<String, SummariseError> {
        let cwd = tempfile::tempdir()
            .map_err(|e| SummariseError::Claude(format!("could not create a work dir: {e}")))?;
        let mut child = self.command(&req, cwd.path()).spawn().map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => SummariseError::ClaudeMissing,
            _ => SummariseError::Claude(format!("could not start claude: {e}")),
        })?;
        write_stdin(&mut child, req.stdin);
        // Dropping the timed-out future drops the child, which kills it.
        let out = tokio::time::timeout(self.timeout, child.wait_with_output())
            .await
            .map_err(|_| SummariseError::Claude(CLAUDE_TIMEOUT_MESSAGE.to_string()))?
            .map_err(|e| SummariseError::Claude(format!("claude did not finish: {e}")))?;

        match parse_result(&out.stdout) {
            Some(parsed) => parsed,
            None if out.status.success() => Err(SummariseError::Claude(format!(
                "unexpected output from claude: {}",
                String::from_utf8_lossy(&out.stdout).chars().take(200).collect::<String>()
            ))),
            None => Err(SummariseError::Claude(last_lines(
                &String::from_utf8_lossy(&out.stderr),
                5,
                "claude",
            ))),
        }
    }
}

/// Runs the local `gemini` CLI. Dropping the returned future kills the child process.
#[derive(Debug, Clone)]
pub struct GeminiRunner {
    /// Executable, normally `gemini`.
    pub bin: PathBuf,
    pub model: Option<String>,
    /// Extra environment variables for the child process.
    pub env: Vec<(String, String)>,
    /// Longest a single call may take before the child is killed.
    pub timeout: Duration,
}

impl GeminiRunner {
    pub fn new(bin: impl Into<PathBuf>, model: Option<String>) -> Self {
        Self { bin: bin.into(), model, env: Vec::new(), timeout: CALL_TIMEOUT }
    }

    fn command(&self, cwd: &std::path::Path, system_path: &std::path::Path) -> Command {
        let mut cmd = Command::new(&self.bin);
        // An empty directory, so no project GEMINI.md or settings are picked up.
        cmd.current_dir(cwd);
        cmd.args([
            "--output-format",
            "json",
            "--extensions",
            "none",
            "-p",
            "Complete the task provided on stdin.",
        ]);
        if let Some(model) = &self.model {
            cmd.arg("--model").arg(model);
        }
        cmd.env("GEMINI_SYSTEM_MD", system_path)
            .envs(self.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        cmd
    }
}

impl Runner for GeminiRunner {
    async fn run(&self, req: ClaudeRequest) -> Result<String, SummariseError> {
        let cwd = tempfile::tempdir()
            .map_err(|e| SummariseError::Gemini(format!("could not create a work dir: {e}")))?;
        let system_path = cwd.path().join("system.md");
        let system_text = match &req.json_schema {
            Some(schema) => format!(
                "{}\n\nReturn ONLY a single raw JSON value that strictly conforms to the following JSON Schema. Do not wrap it in markdown code fences or add any commentary.\n\nJSON Schema:\n{schema}",
                req.system
            ),
            None => req.system.clone(),
        };
        std::fs::write(&system_path, system_text)
            .map_err(|e| SummariseError::Gemini(format!("could not write system prompt: {e}")))?;

        let mut child = self.command(cwd.path(), &system_path).spawn().map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => SummariseError::GeminiMissing,
            _ => SummariseError::Gemini(format!("could not start gemini: {e}")),
        })?;
        write_stdin(&mut child, req.stdin);
        let out = tokio::time::timeout(self.timeout, child.wait_with_output())
            .await
            .map_err(|_| SummariseError::Gemini(GEMINI_TIMEOUT_MESSAGE.to_string()))?
            .map_err(|e| SummariseError::Gemini(format!("gemini did not finish: {e}")))?;

        match parse_gemini_result(&out.stdout, req.json_schema.is_some()) {
            Some(parsed) => parsed,
            None if out.status.success() => Err(SummariseError::Gemini(format!(
                "unexpected output from gemini: {}",
                String::from_utf8_lossy(&out.stdout).chars().take(200).collect::<String>()
            ))),
            None => Err(SummariseError::Gemini(last_lines(
                &String::from_utf8_lossy(&out.stderr),
                5,
                "gemini",
            ))),
        }
    }
}

/// Runs the local `agy` (Antigravity) CLI. Dropping the returned future kills the child process.
#[derive(Debug, Clone)]
pub struct AgyRunner {
    /// Executable, normally `agy`.
    pub bin: PathBuf,
    pub model: Option<String>,
    /// Extra environment variables for the child process.
    pub env: Vec<(String, String)>,
    /// Longest a single call may take before the child is killed.
    pub timeout: Duration,
}

impl AgyRunner {
    pub fn new(bin: impl Into<PathBuf>, model: Option<String>) -> Self {
        Self { bin: bin.into(), model, env: Vec::new(), timeout: CALL_TIMEOUT }
    }

    fn command(&self, cwd: &std::path::Path, schema_path: Option<&std::path::Path>) -> Command {
        let mut cmd = Command::new(&self.bin);
        // An empty directory, so no project rules or workspace files are picked up.
        cmd.current_dir(cwd);
        cmd.args([
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--disable-slash-commands",
        ]);
        if let Some(schema) = schema_path {
            cmd.arg("--json-schema").arg(schema);
        }
        if let Some(model) = &self.model {
            cmd.arg("--model").arg(model);
        }
        cmd.envs(self.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        cmd
    }
}

impl Runner for AgyRunner {
    async fn run(&self, req: ClaudeRequest) -> Result<String, SummariseError> {
        let cwd = tempfile::tempdir()
            .map_err(|e| SummariseError::Agy(format!("could not create a work dir: {e}")))?;
        let schema_path = match &req.json_schema {
            Some(schema) => {
                let path = cwd.path().join("schema.json");
                std::fs::write(&path, schema)
                    .map_err(|e| SummariseError::Agy(format!("could not write schema: {e}")))?;
                Some(path)
            }
            None => None,
        };

        let mut child = self
            .command(cwd.path(), schema_path.as_deref())
            .spawn()
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::NotFound => SummariseError::AgyMissing,
                _ => SummariseError::Agy(format!("could not start agy: {e}")),
            })?;

        let content = format!(
            "{}\n\nRespond directly in your final answer without using tools or reading/writing files.\n\n{}",
            req.system, req.stdin
        );
        let payload = serde_json::json!({
            "event": "user",
            "message": { "content": content }
        });
        write_stdin(&mut child, format!("{payload}\n"));

        let out = tokio::time::timeout(self.timeout, child.wait_with_output())
            .await
            .map_err(|_| SummariseError::Agy(AGY_TIMEOUT_MESSAGE.to_string()))?
            .map_err(|e| SummariseError::Agy(format!("agy did not finish: {e}")))?;

        match parse_agy_result(&out.stdout, req.json_schema.is_some()) {
            Some(parsed) => parsed,
            None if out.status.success() => Err(SummariseError::Agy(format!(
                "unexpected output from agy: {}",
                String::from_utf8_lossy(&out.stdout).chars().take(200).collect::<String>()
            ))),
            None => Err(SummariseError::Agy(last_lines(
                &String::from_utf8_lossy(&out.stderr),
                5,
                "agy",
            ))),
        }
    }
}

fn write_stdin(child: &mut tokio::process::Child, input: String) {
    if let Some(mut stdin) = child.stdin.take() {
        let bytes = input.into_bytes();
        // Written concurrently so a large transcript cannot deadlock against stdout.
        // A child that exits without reading stdin is not an error here.
        tokio::spawn(async move {
            let _ = stdin.write_all(&bytes).await;
        });
    }
}

/// `None` when stdout holds no result object.
fn parse_result(stdout: &[u8]) -> Option<Result<String, SummariseError>> {
    let value: Value = serde_json::from_slice(stdout).ok()?;
    let obj = match value {
        Value::Array(items) => items.into_iter().rev().find(|v| v["type"] == "result")?,
        v @ Value::Object(_) => v,
        _ => return None,
    };
    let result = obj.get("result").and_then(Value::as_str).unwrap_or_default();
    if obj.get("is_error").and_then(Value::as_bool).unwrap_or(false) {
        let msg = if result.is_empty() { "Claude reported an error" } else { result };
        return Some(Err(SummariseError::Claude(msg.to_string())));
    }
    Some(match obj.get("structured_output") {
        Some(v) if !v.is_null() => Ok(v.to_string()),
        _ if result.trim().is_empty() => Err(SummariseError::BadResponse("Claude returned an empty response".into())),
        _ => Ok(result.to_string()),
    })
}

/// Parses `gemini --output-format json` stdout. `None` when stdout holds no JSON object.
fn parse_gemini_result(stdout: &[u8], expect_json: bool) -> Option<Result<String, SummariseError>> {
    let value: Value = serde_json::from_slice(stdout).ok().or_else(|| {
        // Some Gemini CLI versions print non-JSON warning lines before the JSON object.
        let text = std::str::from_utf8(stdout).ok()?;
        let start = text.find('{')?;
        serde_json::from_str(&text[start..]).ok()
    })?;
    let obj = value.as_object()?;
    if let Some(err) = obj.get("error").filter(|v| !v.is_null()) {
        let msg = err
            .get("message")
            .and_then(Value::as_str)
            .or_else(|| err.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("Gemini reported an error");
        return Some(Err(SummariseError::Gemini(msg.to_string())));
    }
    if obj.get("status").and_then(Value::as_str) == Some("error") {
        return Some(Err(SummariseError::Gemini("Gemini reported an error".to_string())));
    }
    let response = obj.get("response")?.as_str()?;
    if response.trim().is_empty() {
        return Some(Err(SummariseError::BadResponse(
            "Gemini returned an empty response".into(),
        )));
    }
    let cleaned = if expect_json { strip_json_fence(response) } else { response };
    Some(Ok(cleaned.to_string()))
}

/// Parses `agy --output-format stream-json` NDJSON stdout (or a bare JSON result envelope).
/// `None` when stdout holds no `result` object.
fn parse_agy_result(stdout: &[u8], expect_json: bool) -> Option<Result<String, SummariseError>> {
    let text = std::str::from_utf8(stdout).ok()?;
    let res = text
        .lines()
        .rev()
        .filter_map(|line| {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                return None;
            }
            let val: Value = serde_json::from_str(trimmed).ok()?;
            let obj = val.as_object()?;
            if obj.get("event").and_then(Value::as_str) == Some("result") {
                return obj.get("result").and_then(Value::as_object).cloned();
            }
            if obj.contains_key("status") && (obj.contains_key("response") || obj.contains_key("error")) {
                return Some(obj.clone());
            }
            None
        })
        .next()?;

    let err_msg = res
        .get("error")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let status = res.get("status").and_then(Value::as_str);
    if status.is_some_and(|s| s != "SUCCESS") || err_msg.is_some() {
        let msg = err_msg.map(str::to_string).unwrap_or_else(|| match status {
            Some(s) => format!("Antigravity ended with status {s}"),
            None => "Antigravity reported an error".to_string(),
        });
        return Some(Err(SummariseError::Agy(msg)));
    }
    if let Some(structured) = res.get("structured_output").filter(|v| !v.is_null()) {
        return Some(Ok(structured.to_string()));
    }
    let response = res.get("response").and_then(Value::as_str)?;
    if response.trim().is_empty() {
        return Some(Err(SummariseError::BadResponse(
            "Antigravity returned an empty response".into(),
        )));
    }
    let cleaned = if expect_json { strip_json_fence(response) } else { response };
    Some(Ok(cleaned.to_string()))
}

/// Removes an outer ```` ```json ... ``` ```` or ```` ``` ... ``` ```` fence if present.
fn strip_json_fence(text: &str) -> &str {
    let trimmed = text.trim();
    let Some(rest) = trimmed.strip_prefix("```") else {
        return trimmed;
    };
    let Some((_, body)) = rest.split_once('\n') else {
        return trimmed;
    };
    match body.trim_end().strip_suffix("```") {
        Some(inner) => inner.trim(),
        None => trimmed,
    }
}

fn last_lines(text: &str, n: usize, bin_name: &str) -> String {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let tail = lines[lines.len().saturating_sub(n)..].join("\n");
    if tail.is_empty() { format!("{bin_name} exited with an error and no output") } else { tail }
}
