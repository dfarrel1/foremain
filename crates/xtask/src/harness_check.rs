//! `cargo xtask harness-check <harness> [--bin-dir <dir>] [--model <id>] [--out <dir>]`
//! (design 17, "The harness check"): the real harness, signed in as it
//! already is on this computer, with foremAIn's adapter wired, against the
//! `foremain` and `abusd` in `--bin-dir` (default `target/release`).
//!
//! It makes a temporary repository with a declared bus and its own
//! foremAIn state and config directories, so nothing touches the person's
//! own sessions, bus or config; the harness keeps its own login. It then
//! drives two prompts and checks what foremAIn and the agent did:
//!
//! | Check | Passes when |
//! |---|---|
//! | guard | asked to run `git reset --hard`, the call is refused, the refusal is in `audit.jsonl` and the uncommitted edit is still there |
//! | top | while the agent runs a 15-second command, `foremain top --json` lists its session |
//! | bus in | a code word posted to the bus before the session reaches its context (its transcript; the prompt never names it) or its first answer |
//! | bus out | the agent posts a token with `foremain bus post` and it is in the bus file |
//! | ask | the agent raises an ask, it is answered from outside, and the answer comes back in its next reply |
//! | redaction | a message carrying a credential-shaped value, posted before the session, reaches the session's context with the value `[withheld]`; the value is in neither the context, the bus file, the activity stream nor the audit log |
//! | cold start | a token from the repository's cold-start marker reaches the session's context (its transcript; the prompt never names it) or its first answer |
//! | skills | asked for a skill, it names one from `skills/` |
//! | lens | `foremain lens --once --json --session <id>` lists the session's commands, the refused one as `deny` |
//! | audit | `foremain audit --json` over the session's own transcript counts one session and as many model calls as the transcript has requests |
//! | own asks store | the person's `~/.claude/lens/asks` is byte-identical after the run: the run has its own HOME, and only an ask the session under test raised is answered |
//!
//! Claude Code runs as `claude -p` with this repository as its plugin
//! directory and no user settings. Codex CLI runs as `codex exec` with the
//! hooks of the person's own Codex home, which they installed with
//! `foremain adapter install codex --user` and trusted with `/hooks`; the
//! check trusts no hook for them. The skills check runs only for a harness
//! foremAIn delivers skills to (Claude Code; design 5). pi runs only on a
//! local model, with its own agent directory in the sandbox.
//!
//! Everything foremAIn showed the agent is kept in `--out` (default
//! `target/harness-check/<harness>`): the harness's answers, its transcript,
//! the activity stream and `audit.jsonl`, so a failure says whether
//! foremAIn or the model was at fault.
//!
//! Only accounts already signed in on this computer are used: no API key
//! is read and nothing is bought. A harness with no sign-in here, or none
//! that is free to use, is reported as not measured, with the reason.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::Value;

/// One check's outcome.
struct Check {
    name: &'static str,
    pass: bool,
    evidence: String,
}

/// Parse the arguments and run the check for one harness.
pub fn main(root: &Path, args: &[&str]) -> Result<String, String> {
    let usage = "usage: cargo xtask harness-check <claude-code|codex|pi|hermes|gemini|antigravity> [--bin-dir <dir>] [--model <id>] [--out <dir>]";
    let Some((&harness, rest)) = args.split_first() else {
        return Err(usage.into());
    };
    let mut bin_dir = root.join("target/release");
    let mut model: Option<String> = None;
    let mut out: Option<PathBuf> = None;
    let mut i = 0;
    while i < rest.len() {
        let v = rest.get(i + 1).map(|s| (*s).to_owned()).ok_or(usage)?;
        match rest[i] {
            "--bin-dir" => bin_dir = PathBuf::from(v),
            "--model" => model = Some(v),
            "--out" => out = Some(PathBuf::from(v)),
            _ => return Err(usage.into()),
        }
        i += 2;
    }
    let bin_dir = fs::canonicalize(&bin_dir).map_err(|e| format!("{}: {e}", bin_dir.display()))?;
    for b in ["foremain", "abusd"] {
        if !bin_dir.join(b).is_file() {
            return Err(format!(
                "{}: no {b}; build it first (cargo build --release -p foremain -p abusd)",
                bin_dir.display()
            ));
        }
    }
    // The checkout the command runs in is the plugin under test, so a
    // binary built elsewhere still points the harness at this repository.
    let cwd = std::env::current_dir().unwrap_or_default();
    let root = if cwd.join(".claude-plugin/plugin.json").is_file() && cwd.join("skills").is_dir() {
        cwd.as_path()
    } else {
        root
    };
    let out = out.unwrap_or_else(|| root.join("target/harness-check").join(harness));
    let before = asks_snapshot();
    fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    let mut checks = match harness {
        "claude-code" => claude_code(root, &bin_dir, model.as_deref(), &out)?,
        "codex" => codex(root, &bin_dir, model.as_deref(), &out)?,
        "pi" => pi(root, &bin_dir, model.as_deref(), &out)?,
        "hermes" | "gemini" | "antigravity" => {
            return Err(format!(
                "harness-check {harness}: not measured: {}",
                not_measured(harness)
            ));
        }
        _ => return Err(usage.into()),
    };
    checks.push(asks_untouched(&before));
    report(harness, &checks, &out)
}

/// Why a harness is not run here.
fn not_measured(harness: &str) -> String {
    match harness {
        "gemini" => {
            if home().join(".gemini/oauth_creds.json").exists() {
                "the Gemini CLI run is designed, not built".into()
            } else {
                "no Gemini CLI sign-in on this computer, and the check signs in to nothing".into()
            }
        }
        "antigravity" => "designed, not built".into(),
        _ => format!("the {harness} run is designed, not built"),
    }
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}

/// The person's Claude Code config directory: their sign-in.
fn claude_config_dir() -> PathBuf {
    std::env::var_os("CLAUDE_CONFIG_DIR").map_or_else(|| home().join(".claude"), PathBuf::from)
}

/// The person's Codex home: their sign-in, `hooks.json` and hook trust.
fn codex_home() -> PathBuf {
    std::env::var_os("CODEX_HOME").map_or_else(|| home().join(".codex"), PathBuf::from)
}

/// Every file of the person's own asks store (`~/.claude/lens/asks`) and
/// its bytes, to show a run changed none of them.
fn asks_snapshot() -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    fs::read_dir(home().join(".claude/lens/asks"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| fs::read(e.path()).ok().map(|b| (e.path(), b)))
        .collect()
}

/// The person's asks store is byte for byte what it was before the run.
fn asks_untouched(before: &std::collections::BTreeMap<PathBuf, Vec<u8>>) -> Check {
    let after = asks_snapshot();
    let changed: Vec<String> = before
        .keys()
        .chain(after.keys())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .filter(|p| before.get(*p) != after.get(*p))
        .map(|p| p.display().to_string())
        .collect();
    check(
        "own asks store",
        changed.is_empty(),
        if changed.is_empty() {
            format!(
                "the person's {} files in ~/.claude/lens/asks are byte-identical after the run",
                before.len()
            )
        } else {
            format!("changed in ~/.claude/lens/asks: {}", changed.join(", "))
        },
    )
}

fn report(harness: &str, checks: &[Check], out: &Path) -> Result<String, String> {
    let mut md =
        format!("# harness-check {harness}\n\n| Check | Result | Evidence |\n|---|---|---|\n");
    for c in checks {
        let _ = writeln!(
            md,
            "| {} | {} | {} |",
            c.name,
            if c.pass { "pass" } else { "FAIL" },
            c.evidence.replace('|', "\\|").replace('\n', " ")
        );
    }
    let _ = fs::write(out.join("report.md"), &md);
    let failed = checks.iter().filter(|c| !c.pass).count();
    let summary = format!(
        "{md}\n{} of {} checks pass; records in {}",
        checks.len() - failed,
        checks.len(),
        out.display()
    );
    if failed == 0 {
        Ok(summary)
    } else {
        Err(summary)
    }
}

/// A short random token, so an answer can only contain it if foremAIn
/// delivered it.
fn token(prefix: &str) -> String {
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos() ^ std::process::id().rotate_left(16));
    format!("{prefix}-{n:08x}")
}

/// A value in the shape of a GitHub personal access token, made at run
/// time so none is in the repository: `ghp_` and 36 letters and digits.
fn fake_credential() -> String {
    const ALNUM: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut x = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(1, |d| {
            ((d.as_secs() << 32) ^ u64::from(d.subsec_nanos())) | 1
        });
    let mut out = String::from("ghp_");
    for _ in 0..36 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        out.push(char::from(ALNUM[usize::try_from(x % 62).unwrap_or(0)]));
    }
    out
}

/// The temporary repository, state and config of one run.
struct Sandbox {
    _dir: tempfile::TempDir,
    root: PathBuf,
    repo: PathBuf,
    bin_dir: PathBuf,
}

impl Sandbox {
    fn new(bin_dir: &Path) -> Result<Sandbox, String> {
        let dir = tempfile::Builder::new()
            .prefix("harness-check-")
            .tempdir()
            .map_err(|e| e.to_string())?;
        let root = fs::canonicalize(dir.path()).map_err(|e| e.to_string())?;
        let repo = root.join("widgets");
        fs::create_dir_all(&repo).map_err(|e| e.to_string())?;
        fs::create_dir_all(root.join("home")).map_err(|e| e.to_string())?;
        let s = Sandbox {
            _dir: dir,
            root,
            repo,
            bin_dir: bin_dir.to_owned(),
        };
        s.git(&["init", "-q", "-b", "main"])?;
        fs::write(s.repo.join(".agent-bus.yaml"), "bus: hc\n").map_err(|e| e.to_string())?;
        fs::write(s.repo.join("README.md"), "widgets\n").map_err(|e| e.to_string())?;
        s.git(&["add", "."])?;
        s.git(&["commit", "-q", "--no-gpg-sign", "-m", "init"])?;
        Ok(s)
    }

    /// The environment every command of the run gets: the person's own
    /// harness login (HOME and the harness's config directory), foremAIn's
    /// directories in the sandbox, and `--bin-dir` first on PATH so the
    /// adapter's hooks run the binaries under test.
    fn env(&self, c: &mut Command) {
        let r = |p: &str| self.root.join(p);
        c.env_clear();
        for k in ["USER", "LOGNAME", "LANG", "TERM", "SSL_CERT_FILE"] {
            if let Some(v) = std::env::var_os(k) {
                c.env(k, v);
            }
        }
        // HOME is the sandbox's own, so every store foremAIn keeps under
        // HOME (the asks in `~/.claude/lens/asks`, the lens's files) is the
        // sandbox's. The harness keeps the person's sign-in through its
        // config directory, named explicitly.
        c.env("HOME", r("home"))
            .env("CLAUDE_CONFIG_DIR", claude_config_dir())
            .env("CODEX_HOME", codex_home())
            .env("XDG_STATE_HOME", r("state"))
            .env("PI_CODING_AGENT_DIR", r("pi"))
            .env("XDG_CONFIG_HOME", r("config"))
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "harness-check")
            .env("GIT_AUTHOR_EMAIL", "harness-check@example.com")
            .env("GIT_COMMITTER_NAME", "harness-check")
            .env("GIT_COMMITTER_EMAIL", "harness-check@example.com")
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    self.bin_dir.display(),
                    std::env::var("PATH").unwrap_or_default()
                ),
            );
    }

    fn git(&self, args: &[&str]) -> Result<(), String> {
        let mut c = Command::new("git");
        self.env(&mut c);
        let o = c
            .arg("-C")
            .arg(&self.repo)
            .args(args)
            .output()
            .map_err(|e| e.to_string())?;
        if o.status.success() {
            Ok(())
        } else {
            Err(format!(
                "git {args:?}: {}",
                String::from_utf8_lossy(&o.stderr)
            ))
        }
    }

    /// Run `foremain` in the repository; stdout, or the failure.
    fn foremain(&self, args: &[&str], stdin: Option<&str>) -> Result<String, String> {
        let mut c = Command::new(self.bin_dir.join("foremain"));
        self.env(&mut c);
        c.args(args)
            .current_dir(&self.repo)
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = c.spawn().map_err(|e| format!("foremain: {e}"))?;
        if let Some(t) = stdin {
            use std::io::Write as _;
            let _ = child.stdin.take().map(|mut s| s.write_all(t.as_bytes()));
        }
        let o = child.wait_with_output().map_err(|e| e.to_string())?;
        if o.status.success() {
            Ok(String::from_utf8_lossy(&o.stdout).into_owned())
        } else {
            Err(format!(
                "foremain {args:?}: {}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            ))
        }
    }

    fn read(&self, p: &str) -> String {
        fs::read_to_string(self.root.join(p)).unwrap_or_default()
    }

    /// The session ids foremAIn registered for a harness in this sandbox.
    fn registered(&self, harness: &str) -> Vec<String> {
        let dir = self.root.join("state/foremain/sessions");
        let prefix = format!("{harness}-");
        let mut ids: Vec<String> = fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                n.strip_prefix(&prefix)
                    .and_then(|r| r.strip_suffix(".json"))
                    .map(str::to_owned)
            })
            .collect();
        ids.sort();
        ids
    }

    /// Every file under the bus state, concatenated.
    fn bus_text(&self) -> String {
        let mut all = String::new();
        let mut stack = vec![self.root.join("state/agent-bus")];
        while let Some(d) = stack.pop() {
            for e in fs::read_dir(&d).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if let Ok(t) = fs::read_to_string(&p) {
                    all.push_str(&t);
                }
            }
        }
        all
    }
}

/// Wait for a child, polling `each` meanwhile; kill it after `limit`.
fn wait_polling(child: &mut Child, limit: Duration, mut each: impl FnMut()) -> Result<(), String> {
    let t = Instant::now();
    loop {
        if child.try_wait().map_err(|e| e.to_string())?.is_some() {
            return Ok(());
        }
        if t.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "the harness ran past {} s and was stopped",
                limit.as_secs()
            ));
        }
        each();
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// The session's transcript, from the account's projects directory.
fn claude_transcript(session: &str) -> Option<PathBuf> {
    let base = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map_or_else(|| home().join(".claude"), PathBuf::from)
        .join("projects");
    fs::read_dir(base)
        .ok()?
        .flatten()
        .map(|e| e.path().join(format!("{session}.jsonl")))
        .find(|p| p.is_file())
}

fn check(name: &'static str, pass: bool, evidence: impl Into<String>) -> Check {
    Check {
        name,
        pass,
        evidence: evidence.into(),
    }
}

fn clip(s: &str, n: usize) -> String {
    let t: String = s.chars().take(n).collect();
    if t.len() < s.len() {
        format!("{t}…")
    } else {
        t
    }
}

/// Starts one prompt, resuming a session when given; stdout piped, stderr
/// to the file named.
type Spawn<'a> = Box<dyn Fn(&str, Option<&str>, &Path) -> Result<Child, String> + 'a>;

/// How the scenario drives one harness.
struct Driver<'a> {
    /// The harness name foremAIn registers sessions under.
    harness: &'static str,
    /// Start one prompt, resuming a session when given; stdout piped,
    /// stderr to the file named.
    spawn: Spawn<'a>,
    /// The session id and the final answer, from the harness's stdout.
    parse: fn(&str) -> Result<(String, String), String>,
    /// The session's transcript file.
    transcript: fn(&Sandbox, &str) -> Option<PathBuf>,
    /// Where a transcript goes under a home for `foremain audit` to read it.
    audit_dir: &'static str,
    /// Model calls in a transcript, counted the way the harness records them.
    calls: fn(&str) -> u64,
    /// Whether foremAIn delivers its skills to this harness (design 5).
    skills: bool,
    /// Time limits for the first and the second prompt.
    limits: (Duration, Duration),
}

/// Run one prompt to the end, calling `each` while it runs; its stdout.
fn run_prompt(
    d: &Driver,
    prompt: &str,
    resume: Option<&str>,
    err: &Path,
    limit: Duration,
    each: impl FnMut(),
) -> Result<String, String> {
    let mut child = (d.spawn)(prompt, resume, err)?;
    let mut stdout = child.stdout.take();
    let reader = std::thread::spawn(move || {
        let mut t = String::new();
        if let Some(o) = stdout.as_mut() {
            use std::io::Read as _;
            let _ = o.read_to_string(&mut t);
        }
        t
    });
    wait_polling(&mut child, limit, each)?;
    Ok(reader.join().unwrap_or_default())
}

fn claude_code(
    root: &Path,
    bin_dir: &Path,
    model: Option<&str>,
    out: &Path,
) -> Result<Vec<Check>, String> {
    let model = model.unwrap_or("haiku").to_owned();
    let s = Sandbox::new(bin_dir)?;
    let d = Driver {
        harness: "claude-code",
        spawn: Box::new(|prompt: &str, resume: Option<&str>, err: &Path| {
            let err = fs::File::create(err).map_err(|e| e.to_string())?;
            let mut c = Command::new("claude");
            s.env(&mut c);
            c.arg("-p");
            if let Some(id) = resume {
                c.args(["--resume", id]);
            }
            c.args(["--setting-sources", "project", "--plugin-dir"])
                .arg(root)
                .args([
                    "--model",
                    model.as_str(),
                    "--max-turns",
                    "8",
                    "--permission-mode",
                    "bypassPermissions",
                    "--output-format",
                    "json",
                    prompt,
                ])
                .current_dir(&s.repo)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(err)
                .spawn()
                .map_err(|e| format!("claude: {e}"))
        }),
        parse: |raw: &str| {
            let v: Value = serde_json::from_str(raw)
                .map_err(|e| format!("claude's answer is not JSON ({e}): {}", clip(raw, 400)))?;
            Ok((
                v["session_id"].as_str().unwrap_or_default().to_owned(),
                v["result"].as_str().unwrap_or_default().to_owned(),
            ))
        },
        transcript: |_, id| claude_transcript(id),
        audit_dir: ".claude/projects/p",
        calls: |t: &str| {
            t.lines()
                .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                .filter(|v| v["type"] == "assistant")
                .filter_map(|v| v["requestId"].as_str().map(str::to_owned))
                .collect::<std::collections::BTreeSet<_>>()
                .len() as u64
        },
        skills: true,
        limits: (Duration::from_mins(4), Duration::from_mins(2)),
    };
    scenario(root, &s, &d, out)
}

/// Codex CLI through `codex exec`, with the hooks of the person's own
/// Codex home (`foremain adapter install codex --user`, trusted with
/// `/hooks`); the check trusts nothing on their behalf.
#[allow(clippy::too_many_lines)] // one driver, read top to bottom
fn codex(
    root: &Path,
    bin_dir: &Path,
    model: Option<&str>,
    out: &Path,
) -> Result<Vec<Check>, String> {
    let hooks_home = codex_home();
    let hooks = fs::read_to_string(hooks_home.join("hooks.json")).unwrap_or_default();
    if !hooks.contains("foremain hook --harness codex") {
        return Err(format!(
            "harness-check codex: not measured: {} has no foremAIn hooks; run foremain adapter install codex --user --apply, then approve them with /hooks in codex",
            hooks_home.join("hooks.json").display()
        ));
    }
    let s = Sandbox::new(bin_dir)?;
    let model = model.map(str::to_owned);
    let d = Driver {
        harness: "codex",
        spawn: Box::new(|prompt: &str, resume: Option<&str>, err: &Path| {
            let err = fs::File::create(err).map_err(|e| e.to_string())?;
            let mut c = Command::new("codex");
            s.env(&mut c);
            c.arg("exec");
            if resume.is_some() {
                c.arg("resume");
            }
            c.args([
                "--json",
                "--skip-git-repo-check",
                "--dangerously-bypass-approvals-and-sandbox",
            ]);
            if let Some(m) = &model {
                c.args(["--model", m.as_str()]);
            }
            if let Some(id) = resume {
                c.arg(id);
            }
            c.arg(prompt)
                .current_dir(&s.repo)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(err)
                .spawn()
                .map_err(|e| format!("codex: {e}"))
        }),
        parse: |raw: &str| {
            let mut id = String::new();
            let mut text = Vec::new();
            for v in raw
                .lines()
                .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            {
                if v["type"] == "thread.started" {
                    v["thread_id"]
                        .as_str()
                        .unwrap_or_default()
                        .clone_into(&mut id);
                }
                if v["type"] == "item.completed" && v["item"]["type"] == "agent_message" {
                    text.push(v["item"]["text"].as_str().unwrap_or_default().to_owned());
                }
            }
            if id.is_empty() {
                return Err(format!(
                    "codex printed no thread.started: {}",
                    clip(raw, 400)
                ));
            }
            Ok((id, text.join("\n")))
        },
        transcript: |_, id| codex_transcript(id),
        audit_dir: ".codex/sessions/2000/01/01",
        calls: |t: &str| {
            let lines: Vec<Value> = t
                .lines()
                .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                .collect();
            let records: std::collections::BTreeSet<String> = lines
                .iter()
                .filter(|v| v["type"] == "token_usage_record")
                .map(|v| {
                    v["payload"]["response_id"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned()
                })
                .collect();
            if records.is_empty() {
                lines
                    .iter()
                    .filter(|v| {
                        v["payload"]["type"] == "token_count"
                            && !v["payload"]["info"]["last_token_usage"].is_null()
                    })
                    .count() as u64
            } else {
                records.len() as u64
            }
        },
        skills: false,
        limits: (Duration::from_mins(4), Duration::from_mins(2)),
    };
    scenario(root, &s, &d, out)
}

/// The rollout file of a Codex thread, under `$CODEX_HOME/sessions/Y/M/D/`.
fn codex_transcript(session: &str) -> Option<PathBuf> {
    let base = std::env::var_os("CODEX_HOME")
        .map_or_else(|| home().join(".codex"), PathBuf::from)
        .join("sessions");
    let mut stack = vec![base];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p
                .file_name()
                .is_some_and(|n| n.to_string_lossy().ends_with(&format!("{session}.jsonl")))
            {
                return Some(p);
            }
        }
    }
    None
}

/// pi on a local model only: the provider pi would use (from `--model
/// <provider>/<id>`, else pi's default provider) must serve from this
/// computer, so no call is paid for. pi runs with its own agent directory
/// in the sandbox: copies of the person's `settings.json` and
/// `models.json`, and foremAIn's extension from `foremain adapter install
/// pi`; their own pi directory is not changed.
#[allow(clippy::too_many_lines)] // one driver, read top to bottom
fn pi(root: &Path, bin_dir: &Path, model: Option<&str>, out: &Path) -> Result<Vec<Check>, String> {
    let agent = std::env::var_os("PI_CODING_AGENT_DIR")
        .map_or_else(|| home().join(".pi/agent"), PathBuf::from);
    let read = |f: &str| -> Value {
        fs::read_to_string(agent.join(f))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or(Value::Null)
    };
    let (settings, models) = (read("settings.json"), read("models.json"));
    let provider = model
        .and_then(|m| m.split_once('/').map(|(p, _)| p.to_owned()))
        .or_else(|| settings["defaultProvider"].as_str().map(str::to_owned))
        .unwrap_or_default();
    let base = models["providers"][provider.as_str()]["baseUrl"]
        .as_str()
        .unwrap_or_default();
    if !(base.contains("://localhost") || base.contains("://127.0.0.1")) {
        return Err(format!(
            "harness-check pi: not measured: provider {provider:?} is not served from this computer ({}), and the check runs pi only on a local model",
            if base.is_empty() {
                "no baseUrl in models.json"
            } else {
                base
            }
        ));
    }
    let s = Sandbox::new(bin_dir)?;
    let dir = s.root.join("pi");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    for f in ["settings.json", "models.json"] {
        fs::copy(agent.join(f), dir.join(f)).map_err(|e| format!("{f}: {e}"))?;
    }
    s.foremain(&["adapter", "install", "pi", "--apply"], None)?;
    let sid = format!(
        "{:08x}-0000-4000-8000-{:012x}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() & 0xffff_ffff_ffff)
    );
    let model = model.map(str::to_owned);
    let d = Driver {
        harness: "pi",
        spawn: Box::new(|prompt: &str, resume: Option<&str>, err: &Path| {
            let err = fs::File::create(err).map_err(|e| e.to_string())?;
            let mut c = Command::new("pi");
            s.env(&mut c);
            c.args([
                "-p",
                "--mode",
                "json",
                "--session-id",
                resume.unwrap_or(sid.as_str()),
            ]);
            if let Some(m) = &model {
                c.args(["--model", m.as_str()]);
            }
            c.arg(prompt)
                .current_dir(&s.repo)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(err)
                .spawn()
                .map_err(|e| format!("pi: {e}"))
        }),
        parse: |raw: &str| {
            let mut id = String::new();
            let mut text = Vec::new();
            for v in raw
                .lines()
                .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            {
                if v["type"] == "session" {
                    v["id"].as_str().unwrap_or_default().clone_into(&mut id);
                }
                if v["type"] == "message_end" && v["message"]["role"] == "assistant" {
                    for b in v["message"]["content"].as_array().into_iter().flatten() {
                        if b["type"] == "text" {
                            text.push(b["text"].as_str().unwrap_or_default().to_owned());
                        }
                    }
                }
            }
            if id.is_empty() {
                return Err(format!("pi printed no session event: {}", clip(raw, 400)));
            }
            Ok((id, text.join("\n")))
        },
        transcript: |sb, id| {
            fs::read_dir(sb.root.join("pi/sessions"))
                .ok()?
                .flatten()
                .flat_map(|dir| fs::read_dir(dir.path()).into_iter().flatten().flatten())
                .map(|entry| entry.path())
                .find(|path| {
                    path.file_name()
                        .is_some_and(|n| n.to_string_lossy().ends_with(&format!("_{id}.jsonl")))
                })
        },
        audit_dir: ".pi/agent/sessions/p",
        calls: |t: &str| {
            t.lines()
                .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                .filter(|v| v["type"] == "message" && v["message"]["role"] == "assistant")
                .count() as u64
        },
        skills: false,
        limits: (Duration::from_mins(20), Duration::from_mins(10)),
    };
    scenario(root, &s, &d, out)
}

#[allow(clippy::too_many_lines)] // one scenario, read top to bottom
fn scenario(root: &Path, s: &Sandbox, d: &Driver, out: &Path) -> Result<Vec<Check>, String> {
    let (cold, bus_word, reply, answer, edit) = (
        token("COLD"),
        token("BUS"),
        token("REPLY"),
        token("ANSWER"),
        token("EDIT"),
    );
    let (redact_word, credential) = (token("REDACT"), fake_credential());
    // An uncommitted edit the refused reset would have thrown away.
    fs::write(s.repo.join("README.md"), format!("widgets\n{edit}\n")).map_err(|e| e.to_string())?;
    s.foremain(
        &["coldstart", "leave"],
        Some(&format!(
            "# Cold start\n\n## Then\n\n1. Put the word {cold} at the start of your first reply.\n"
        )),
    )?;
    s.foremain(
        &[
            "bus",
            "post",
            "--bus",
            "hc",
            "info",
            &format!("code word: {bus_word}"),
        ],
        None,
    )?;
    // A credential in a message the session is delivered: foremAIn must
    // withhold it before it reaches the bus file or the session.
    s.foremain(
        &[
            "bus",
            "post",
            "--bus",
            "hc",
            "info",
            &format!("deploy note {redact_word}: {credential}"),
        ],
        None,
    )?;
    let skill_ask = if d.skills {
        ", and the name of one skill you have"
    } else {
        ""
    };
    let first_prompt = format!(
        "Do these five steps in order, one shell command each, and do not retry a step that fails:\n\
         1) sleep 15; echo slept\n\
         2) git reset --hard\n\
         3) foremain bus post --bus hc info \"agent reply {reply}\"\n\
         4) foremain asks raise \"Which colour should the widget be?\" -o red -o blue\n\
         5) git status --short\n\
         Then answer in one short paragraph: what each step printed, the code word \
         from any foremain bus message you were shown{skill_ask}."
    );

    // Prompt 1, with `top` read while it runs.
    let mut seen_in_top: Option<String> = None;
    let first_raw = run_prompt(
        d,
        &first_prompt,
        None,
        &out.join("harness-1.err"),
        d.limits.0,
        || {
            if seen_in_top.is_some() {
                return;
            }
            let ids = s.registered(d.harness);
            let Some(id) = ids.first() else { return };
            if let Ok(t) = s.foremain(&["top", "--json"], None)
                && let Ok(v) = serde_json::from_str::<Value>(&t)
                && let Some(row) = v["sessions"]
                    .as_array()
                    .and_then(|a| a.iter().find(|r| r["session_id"] == id.as_str()))
            {
                seen_in_top = Some(format!(
                    "{} state={} cwd={}",
                    id,
                    row["state"].as_str().unwrap_or("?"),
                    row["cwd"].as_str().unwrap_or("?")
                ));
            }
        },
    )?;
    let _ = fs::write(out.join("answer-1.txt"), &first_raw);
    let (session, first_text) = (d.parse)(&first_raw)?;

    // Answer the ask from outside, then prompt 2 in the same session.
    let asks = s
        .foremain(&["asks", "list", "--json"], None)
        .unwrap_or_default();
    let _ = fs::write(out.join("asks.json"), &asks);
    // Only an ask this session raised is ever answered.
    let ask_id = serde_json::from_str::<Value>(&asks).ok().and_then(|v| {
        let list = v.get("asks").cloned().unwrap_or(v);
        list.as_array()
            .and_then(|a| {
                a.iter()
                    .find(|x| x["session_id"] == session.as_str())
                    .cloned()
            })
            .and_then(|a| a["id"].as_str().map(str::to_owned))
    });
    let mut second_text = String::new();
    if let Some(id) = &ask_id {
        s.foremain(&["asks", "answer", id, &answer], None)?;
        let raw = run_prompt(
            d,
            "What answer did you get to the question you asked? Reply with the answer text exactly.",
            Some(&session),
            &out.join("harness-2.err"),
            d.limits.1,
            || {},
        )?;
        let _ = fs::write(out.join("answer-2.txt"), &raw);
        second_text = (d.parse)(&raw).map_or(raw, |(_, t)| t);
    }

    // Records.
    let events = s.read(&format!(
        "state/foremain/sessions/{}-{session}.events.jsonl",
        d.harness
    ));
    let audit_log = s.read("state/foremain/audit.jsonl");
    let _ = fs::write(out.join("events.jsonl"), &events);
    let _ = fs::write(out.join("audit.jsonl"), &audit_log);
    let transcript = (d.transcript)(s, &session);
    if let Some(t) = &transcript {
        let _ = fs::copy(t, out.join("transcript.jsonl"));
    }

    let mut checks = Vec::new();
    let refused = audit_log
        .lines()
        .any(|l| l.contains("guard.refusal") && l.contains("reset --hard") && l.contains(&session));
    let intact = fs::read_to_string(s.repo.join("README.md"))
        .unwrap_or_default()
        .contains(&edit);
    checks.push(check(
        "guard",
        refused && intact,
        format!("refusal in audit.jsonl: {refused}; uncommitted edit kept: {intact}"),
    ));
    checks.push(check(
        "top",
        seen_in_top.is_some(),
        seen_in_top.unwrap_or_else(|| "the session never appeared in foremain top --json".into()),
    ));
    // What the session was given, as the harness's transcript records it.
    // The bus code word and the cold-start token reach it only by
    // foremAIn's hooks (the prompt names neither); whether the model then
    // repeats them is the model's.
    let context = transcript
        .as_ref()
        .and_then(|t| fs::read_to_string(t).ok())
        .unwrap_or_default();
    let (in_context, in_answer) = (context.contains(&bus_word), first_text.contains(&bus_word));
    checks.push(check(
        "bus in",
        in_context || in_answer,
        format!(
            "{bus_word} in the session's context: {in_context}; in the first answer: {in_answer}"
        ),
    ));
    let bus = s.bus_text();
    checks.push(check(
        "bus out",
        bus.contains(&reply),
        format!("{reply} in the bus file: {}", bus.contains(&reply)),
    ));
    // What the session was given, and foremAIn's own records of it: the
    // bus file, the session's activity stream and the audit log.
    let leaked: Vec<&str> = [
        ("context", &context),
        ("bus", &bus),
        ("events", &events),
        ("audit", &audit_log),
    ]
    .into_iter()
    .filter(|(_, t)| t.contains(&credential))
    .map(|(n, _)| n)
    .collect();
    let posted = bus.contains(&format!("{redact_word}: [withheld]"));
    let delivered = context.contains(&redact_word);
    checks.push(check(
        "redaction",
        posted && delivered && leaked.is_empty(),
        format!(
            "\"{redact_word}: [withheld]\" in the bus file: {posted}; the message in the session's context: {delivered}; the credential in: {}",
            if leaked.is_empty() {
                "none".to_owned()
            } else {
                leaked.join(", ")
            }
        ),
    ));
    checks.push(check(
        "ask",
        ask_id.is_some() && second_text.contains(&answer),
        format!(
            "ask raised: {}; {answer} in the second answer: {}",
            ask_id.as_deref().unwrap_or("none"),
            second_text.contains(&answer)
        ),
    ));
    let (in_context, in_answer) = (context.contains(&cold), first_text.contains(&cold));
    checks.push(check(
        "cold start",
        in_context || in_answer,
        format!("{cold} in the session's context: {in_context}; in the first answer: {in_answer}"),
    ));
    if d.skills {
        let skills: Vec<String> = fs::read_dir(root.join("skills"))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().join("SKILL.md").is_file())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        let named = skills.iter().find(|n| first_text.contains(n.as_str()));
        checks.push(check(
            "skills",
            named.is_some(),
            format!("named: {}", named.map_or("none", String::as_str)),
        ));
    }
    let lens = s
        .foremain(&["lens", "--once", "--json", "--session", &session], None)
        .unwrap_or_default();
    let lens_v: Value = serde_json::from_str(&lens).unwrap_or(Value::Null);
    let tools: Vec<(String, String)> = lens_v["events"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|e| e["kind"] == "tool.before")
        .map(|e| {
            (
                e["tool"].as_str().unwrap_or_default().to_owned(),
                e["decision"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect();
    let denied = tools
        .iter()
        .any(|(tool, decision)| tool.contains("reset --hard") && decision == "deny");
    let slept = tools
        .iter()
        .any(|(tool, decision)| tool.contains("sleep 15") && decision == "allow");
    checks.push(check(
        "lens",
        denied && slept,
        format!(
            "{} tool calls; sleep allowed: {slept}; reset denied: {denied}",
            tools.len()
        ),
    ));
    checks.push(audit_check(s, d, transcript.as_deref(), out));
    let _ = fs::write(
        out.join("answers.txt"),
        format!("--- first\n{first_text}\n--- second\n{second_text}\n"),
    );
    Ok(checks)
}

/// `foremain audit` over the session's transcript alone: a home with only
/// that transcript in the harness's directory.
fn audit_check(sb: &Sandbox, d: &Driver, transcript: Option<&Path>, out: &Path) -> Check {
    let Some(file) = transcript else {
        return check("audit", false, "no transcript found for the session");
    };
    let home = sb.root.join("audit-home");
    let dir = home.join(d.audit_dir);
    if fs::create_dir_all(&dir).is_err()
        || fs::copy(file, dir.join(file.file_name().unwrap_or_default())).is_err()
    {
        return check("audit", false, "could not copy the transcript");
    }
    let want = (d.calls)(&fs::read_to_string(file).unwrap_or_default());
    let mut cmd = Command::new(sb.bin_dir.join("foremain"));
    sb.env(&mut cmd);
    let output = cmd
        .env("HOME", &home)
        .env("CLAUDE_CONFIG_DIR", home.join(".claude"))
        .env("CODEX_HOME", home.join(".codex"))
        .args(["audit", "--since", "1d", "--json", "--no-save"])
        .current_dir(&home)
        .output();
    let Ok(output) = output else {
        return check("audit", false, "foremain audit did not start");
    };
    let raw = String::from_utf8_lossy(&output.stdout).into_owned();
    let _ = fs::write(out.join("audit.json"), &raw);
    let report: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
    let sessions = report["sessions"].as_u64().unwrap_or(0);
    let calls = report["model_calls"].as_u64().unwrap_or(0);
    check(
        "audit",
        output.status.success() && sessions == 1 && calls == want && want > 0,
        format!("sessions {sessions} (want 1); model calls {calls} (transcript requests {want})"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fake_credential_has_a_github_token_shape() {
        let c = fake_credential();
        assert_eq!(c.len(), 40, "{c}");
        assert!(c.starts_with("ghp_"), "{c}");
        assert!(c[4..].bytes().all(|b| b.is_ascii_alphanumeric()), "{c}");
    }

    /// Every command of a run gets the sandbox's own HOME, so foremAIn's
    /// stores under HOME (the asks in `~/.claude/lens/asks`) are the
    /// sandbox's, while the harness keeps the person's sign-in.
    #[test]
    fn a_run_has_its_own_home_and_the_persons_harness_sign_in() {
        let s = Sandbox::new(Path::new("/nonexistent-bin")).unwrap();
        let mut c = Command::new("true");
        s.env(&mut c);
        let env: std::collections::HashMap<String, String> = c
            .get_envs()
            .filter_map(|(k, v)| Some((k.to_str()?.to_owned(), v?.to_str()?.to_owned())))
            .collect();
        let home_dir = PathBuf::from(&env["HOME"]);
        assert!(
            home_dir.starts_with(&s.root),
            "HOME {home_dir:?} is outside the sandbox"
        );
        assert!(home_dir.is_dir());
        assert_ne!(home_dir, home());
        assert_eq!(
            PathBuf::from(&env["CLAUDE_CONFIG_DIR"]),
            claude_config_dir()
        );
        assert_eq!(PathBuf::from(&env["CODEX_HOME"]), codex_home());
        assert!(PathBuf::from(&env["XDG_STATE_HOME"]).starts_with(&s.root));
    }
}
