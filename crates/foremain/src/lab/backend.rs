//! Model backends for `foremain lab` (`docs/experiments.md` 3.2): a prompt in,
//! a reply and its token use out. `claude-cli` runs headless Claude Code with
//! no tools; `scripted` replays replies from a file, for tests.

use std::collections::BTreeMap;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use foremain_core::lab::metrics::Tokens;
use serde_json::Value;

/// One model call.
#[derive(Debug, Clone)]
pub struct Call<'a> {
    /// The model.
    pub model: &'a str,
    /// The system prompt.
    pub system: &'a str,
    /// The user message.
    pub user: &'a str,
    /// Who is calling: a role name, `grader` or `tact`.
    pub role: &'a str,
    /// The run, for scripted replies keyed by run.
    pub run_id: &'a str,
}

/// A reply.
#[derive(Debug, Clone, Default)]
pub struct Reply {
    /// The text.
    pub text: String,
    /// Token use.
    pub tokens: Tokens,
    /// Reported cost.
    pub cost_usd: f64,
    /// The model the provider reports.
    pub model: String,
}

/// A backend.
pub trait Backend: Send + Sync {
    /// `claude-cli`, `scripted`.
    fn name(&self) -> &'static str;
    /// The backend's version, recorded in the manifest.
    fn version(&self) -> String;
    /// Make one call.
    fn call(&self, c: &Call) -> Result<Reply, String>;
}

/// Headless Claude Code: `claude -p` with no tools, no settings, no MCP, the
/// role's prompt as system prompt and JSON output, run in an empty directory.
#[derive(Debug)]
pub struct ClaudeCli {
    /// The `claude` program.
    pub bin: String,
    /// An empty working directory.
    pub cwd: PathBuf,
    /// Per-call limit.
    pub timeout: Duration,
}

impl Backend for ClaudeCli {
    fn name(&self) -> &'static str {
        "claude-cli"
    }

    fn version(&self) -> String {
        Command::new(&self.bin)
            .arg("--version")
            .output()
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default()
    }

    fn call(&self, c: &Call) -> Result<Reply, String> {
        let mut child = Command::new(&self.bin)
            .args([
                "-p",
                "--model",
                c.model,
                "--tools",
                "",
                "--system-prompt",
                c.system,
            ])
            .args([
                "--setting-sources",
                "",
                "--strict-mcp-config",
                "--no-session-persistence",
            ])
            .args(["--output-format", "json"])
            .current_dir(&self.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("{}: {e}", self.bin))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(c.user.as_bytes())
                .map_err(|e| e.to_string())?;
        }
        let out = wait_with_timeout(child, self.timeout)?;
        parse_cli_json(&out)
    }
}

/// Wait for a child, killing it after `timeout`; returns its standard output.
pub fn wait_with_timeout(
    mut child: std::process::Child,
    timeout: Duration,
) -> Result<String, String> {
    let mut stdout = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(o) = stdout.as_mut() {
            let _ = o.read_to_string(&mut s);
        }
        s
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("timed out after {}s", timeout.as_secs()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return Err(e.to_string()),
        }
    }
    reader.join().map_err(|_| "reader panicked".to_string())
}

/// Parse `claude -p --output-format json`.
pub fn parse_cli_json(out: &str) -> Result<Reply, String> {
    let v: Value = serde_json::from_str(out.trim()).map_err(|e| format!("cli output: {e}"))?;
    if v["is_error"].as_bool() == Some(true) {
        return Err(format!(
            "cli error: {}",
            v["result"]
                .as_str()
                .unwrap_or("unknown")
                .chars()
                .take(200)
                .collect::<String>()
        ));
    }
    let u = &v["usage"];
    let n = |k: &str| u[k].as_u64().unwrap_or(0);
    let model = v["modelUsage"]
        .as_object()
        .and_then(|m| m.keys().next().cloned())
        .unwrap_or_default();
    Ok(Reply {
        text: v["result"].as_str().unwrap_or_default().to_string(),
        tokens: Tokens {
            input: n("input_tokens"),
            cache_write: n("cache_creation_input_tokens"),
            cache_read: n("cache_read_input_tokens"),
            output: n("output_tokens"),
        },
        cost_usd: v["total_cost_usd"].as_f64().unwrap_or(0.0),
        model,
    })
}

/// Replies from a JSON file: `{"<role>": ["reply 1", "reply 2", ...]}`, each
/// role's list consumed in order per run and repeating its last entry.
#[derive(Debug)]
pub struct Scripted {
    replies: BTreeMap<String, Vec<String>>,
    cursor: Mutex<BTreeMap<(String, String), usize>>,
}

impl Scripted {
    /// From the file's text.
    pub fn from_json(text: &str) -> Result<Self, String> {
        let replies: BTreeMap<String, Vec<String>> =
            serde_json::from_str(text).map_err(|e| e.to_string())?;
        Ok(Scripted {
            replies,
            cursor: Mutex::new(BTreeMap::new()),
        })
    }

    /// From a file.
    pub fn load(path: &Path) -> Result<Self, String> {
        Self::from_json(
            &std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?,
        )
    }
}

impl Backend for Scripted {
    fn name(&self) -> &'static str {
        "scripted"
    }

    fn version(&self) -> String {
        "1".into()
    }

    fn call(&self, c: &Call) -> Result<Reply, String> {
        let list = self
            .replies
            .get(c.role)
            .ok_or_else(|| format!("no scripted replies for {}", c.role))?;
        let mut cur = self.cursor.lock().map_err(|_| "poisoned")?;
        let i = cur
            .entry((c.run_id.to_string(), c.role.to_string()))
            .or_insert(0);
        let text = list
            .get(*i)
            .or_else(|| list.last())
            .cloned()
            .unwrap_or_default();
        *i += 1;
        Ok(Reply {
            text,
            tokens: Tokens {
                input: 100,
                cache_write: 0,
                cache_read: 0,
                output: 10,
            },
            cost_usd: 0.001,
            model: c.model.to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cli_json() {
        let out = r#"{"type":"result","is_error":false,"result":"{\"ok\":true}","total_cost_usd":0.0001293,
          "usage":{"input_tokens":2,"cache_creation_input_tokens":623,"cache_read_input_tokens":0,"output_tokens":9},
          "modelUsage":{"claude-haiku-5-5":{"inputTokens":2}}}"#;
        let r = parse_cli_json(out).unwrap();
        assert_eq!(r.text, "{\"ok\":true}");
        assert_eq!(r.tokens.cache_write, 623);
        assert_eq!(r.model, "claude-haiku-5-5");
        assert!(
            parse_cli_json(r#"{"is_error":true,"result":"Not logged in"}"#)
                .unwrap_err()
                .contains("Not logged in")
        );
    }

    #[test]
    fn scripted_replays_per_run_and_repeats_the_last() {
        let s = Scripted::from_json(r#"{"worker":["a","b"]}"#).unwrap();
        let call = |run| Call {
            model: "m",
            system: "",
            user: "",
            role: "worker",
            run_id: run,
        };
        assert_eq!(s.call(&call("r1")).unwrap().text, "a");
        assert_eq!(s.call(&call("r1")).unwrap().text, "b");
        assert_eq!(s.call(&call("r1")).unwrap().text, "b");
        assert_eq!(s.call(&call("r2")).unwrap().text, "a");
        assert!(
            s.call(&Call {
                role: "ghost",
                ..call("r1")
            })
            .is_err()
        );
    }
}
