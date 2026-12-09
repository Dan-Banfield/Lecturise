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
const TIMEOUT_MESSAGE: &str = "Claude took too long to respond (15 min) — try again";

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
        if let Some(mut stdin) = child.stdin.take() {
            let input = req.stdin.into_bytes();
            // Written concurrently so a large transcript cannot deadlock against stdout.
            // A child that exits without reading stdin is not an error here.
            tokio::spawn(async move {
                let _ = stdin.write_all(&input).await;
            });
        }
        // Dropping the timed-out future drops the child, which kills it.
        let out = tokio::time::timeout(self.timeout, child.wait_with_output())
            .await
            .map_err(|_| SummariseError::Claude(TIMEOUT_MESSAGE.to_string()))?
            .map_err(|e| SummariseError::Claude(format!("claude did not finish: {e}")))?;

        match parse_result(&out.stdout) {
            Some(parsed) => parsed,
            None if out.status.success() => Err(SummariseError::Claude(format!(
                "unexpected output from claude: {}",
                String::from_utf8_lossy(&out.stdout).chars().take(200).collect::<String>()
            ))),
            None => Err(SummariseError::Claude(last_lines(&String::from_utf8_lossy(&out.stderr), 5))),
        }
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

fn last_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let tail = lines[lines.len().saturating_sub(n)..].join("\n");
    if tail.is_empty() { "claude exited with an error and no output".into() } else { tail }
}
