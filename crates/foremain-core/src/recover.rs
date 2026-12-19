//! Reopening sessions (`foremain sessions open`, design 8.1 and 13.1): the
//! command that resumes a session in its original harness and permission
//! mode, and the launcher script a terminal tab runs.
//!
//! The permission rule (review finding L2): a reopened session gets the mode
//! its transcript last recorded, never a permission-skipping flag unless the
//! person passes `--skip-permissions` on that run.

use regex::Regex;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Claude Code permission modes `claude --permission-mode` accepts.
/// `default` needs no flag.
pub const CLAUDE_MODES: &[&str] = &[
    "acceptEdits",
    "auto",
    "bypassPermissions",
    "manual",
    "dontAsk",
    "plan",
];

/// Codex approval policies `codex resume --ask-for-approval` accepts (Codex
/// 0.172 lists only these). A rollout may record others (`untrusted`,
/// `on-failure`); those are left off the command, so Codex uses its default
/// rather than refusing to reopen the session.
pub const CODEX_APPROVALS: &[&str] = &["on-request", "never"];

/// Codex sandbox modes (`--sandbox`).
pub const CODEX_SANDBOXES: &[&str] = &["read-only", "workspace-write", "danger-full-access"];

/// The restart prompt sent to a session reopened with `kick`.
pub const KICK_PROMPT: &str = "This computer restarted (or the terminal holding this session closed) and killed this session and every teammate or background job it was running. Check what survived: your PRs and their CI, worktrees, background jobs, any message bus or restart notes you use. Restart any workers you still need, and continue the work from where you left off.";

/// Variables cleared before a reopened session starts: a harness started
/// from inside another inherits its child-session and identity variables
/// (Claude Code turns transcript saving off for a child session, which loses
/// the session again on the next crash).
pub const CLEARED_ENV_PREFIXES: &[&str] = &[
    "CLAUDE",
    "VSCODE",
    "TERM_PROGRAM",
    "CODEX_",
    "FOREMAIN_SESSION_ID",
    "FOREMAIN_HARNESS",
];

/// A session's recorded permission mode.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Permission {
    /// Claude Code: the `permissionMode` last recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// Codex: the approval policy last recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<String>,
    /// Codex: the sandbox mode last recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<String>,
}

impl Permission {
    /// Short text for listings.
    pub fn describe(&self) -> String {
        let parts: Vec<String> = [&self.mode, &self.approval, &self.sandbox]
            .iter()
            .filter_map(|x| x.as_deref())
            .map(str::to_owned)
            .collect();
        if parts.is_empty() {
            "default permissions".into()
        } else {
            parts.join(" ")
        }
    }
}

/// Harnesses `sessions open` can resume.
pub const RESUMABLE: &[&str] = &["claude-code", "codex"];

fn sh_quote(s: &str) -> String {
    if !s.is_empty()
        && s.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(c, '-' | '_' | '.' | '/' | ':' | '=' | '@' | '+' | ',')
        })
    {
        return s.to_owned();
    }
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Quote one word for a POSIX shell.
pub fn quote(s: &str) -> String {
    sh_quote(s)
}

/// The argv that resumes `session_id` in `harness`, or why it cannot.
/// `skip` adds the harness's permission-skipping flag instead of the
/// recorded mode; `kick` appends the restart prompt read from `prompt_file`.
pub fn resume_argv(
    harness: &str,
    session_id: &str,
    perm: &Permission,
    skip: bool,
) -> Result<Vec<String>, String> {
    if !valid_session_id(session_id) {
        return Err(format!(
            "session id '{session_id}' has characters a session id never has"
        ));
    }
    match harness {
        "claude-code" => {
            let mut v = vec![
                "claude".to_owned(),
                "--resume".to_owned(),
                session_id.to_owned(),
            ];
            if skip {
                v.push("--dangerously-skip-permissions".into());
            } else if let Some(m) = perm.mode.as_deref().filter(|m| CLAUDE_MODES.contains(m)) {
                v.push("--permission-mode".into());
                v.push(m.to_owned());
            }
            Ok(v)
        }
        "codex" => {
            let mut v = vec![
                "codex".to_owned(),
                "resume".to_owned(),
                session_id.to_owned(),
            ];
            if skip {
                v.push("--dangerously-bypass-approvals-and-sandbox".into());
            } else {
                if let Some(a) = perm
                    .approval
                    .as_deref()
                    .filter(|a| CODEX_APPROVALS.contains(a))
                {
                    v.push("--ask-for-approval".into());
                    v.push(a.to_owned());
                }
                if let Some(s) = perm
                    .sandbox
                    .as_deref()
                    .filter(|s| CODEX_SANDBOXES.contains(s))
                {
                    v.push("--sandbox".into());
                    v.push(s.to_owned());
                }
            }
            Ok(v)
        }
        other => Err(format!(
            "reopening a {other} session is {}: foremAIn resumes {} sessions so far",
            crate::NOT_BUILT,
            RESUMABLE.join(" and ")
        )),
    }
}

/// True for ids made of `A-Z a-z 0-9 - _ .`, at most 128 characters.
pub fn valid_session_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && !s.starts_with('-')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// The launcher script a tab runs: clear inherited identity, change to the
/// session's directory, run the resume command (with the restart prompt when
/// kicked), then leave a login shell open.
/// `config_dir`, when given, is exported as `CLAUDE_CONFIG_DIR` after the
/// clearing, so the session resumes under the account it ran under.
pub fn launcher_script(
    cwd: &str,
    argv: &[String],
    kick_prompt_file: Option<&str>,
    config_dir: Option<&str>,
) -> String {
    let mut cmd = argv
        .iter()
        .map(|a| sh_quote(a))
        .collect::<Vec<_>>()
        .join(" ");
    if let Some(f) = kick_prompt_file {
        cmd.push_str(&format!(" \"$(cat {})\"", sh_quote(f)));
    }
    let pattern = CLEARED_ENV_PREFIXES.join("|");
    let account = config_dir.map_or_else(String::new, |d| {
        format!("export CLAUDE_CONFIG_DIR={}\n", sh_quote(d))
    });
    format!(
        "#!/bin/bash -l\n# Written by foremain sessions open.\nfor v in $(env | grep -E '^({pattern})' | cut -d= -f1); do unset \"$v\"; done\n{account}cd {} || exit 1\n{cmd}\nexec bash -l\n",
        sh_quote(cwd)
    )
}

/// `script` with `FOREMAIN_SESSION=<session_id>` exported before the
/// session starts (design 49.3), after the inherited identity is cleared.
/// Every process the session starts inherits it, also one that forks twice
/// or calls `setsid`, so the zombie hunter can tie it to its session. The
/// login shell left open after the harness exits does not carry it, so
/// neither that shell nor what a person runs in it is tied to the session.
pub fn with_session(script: &str, session_id: &str) -> String {
    let line = format!("export FOREMAIN_SESSION={}\n", sh_quote(session_id));
    let script = match script.rfind("\nexec bash -l\n") {
        Some(i) => format!("{}\nunset FOREMAIN_SESSION{}", &script[..i], &script[i..]),
        None => script.to_owned(),
    };
    match script.find("\ncd ") {
        Some(i) => format!("{}{line}{}", &script[..=i], &script[i + 1..]),
        None => format!("{script}{line}"),
    }
}

/// `script` with the 1Password service-account token read from
/// `token_file` into `OP_SERVICE_ACCOUNT_TOKEN` before the session starts
/// (design 36.5). The token is read when the launcher runs, so it is never
/// written into the script.
pub fn with_op_token(script: &str, token_file: &str) -> String {
    let line = format!(
        "[ -r {f} ] && OP_SERVICE_ACCOUNT_TOKEN=\"$(cat {f})\" && export OP_SERVICE_ACCOUNT_TOKEN\n",
        f = sh_quote(token_file)
    );
    match script.find("\ncd ") {
        Some(i) => format!("{}{line}{}", &script[..=i], &script[i + 1..]),
        None => format!("{script}{line}"),
    }
}

/// `script` recording its terminal device and its process id, as
/// `<tty> <pid>`, in `file` before anything else runs (design 48.5). The
/// launcher ends by becoming a login shell in the same process, so while the
/// process lives its window is open.
pub fn with_window_record(script: &str, file: &str) -> String {
    let line = format!("echo \"$(tty) $$\" > {}\n", sh_quote(file));
    match script.split_once('\n') {
        Some((shebang, rest)) => format!("{shebang}\n{line}{rest}"),
        None => format!("{script}\n{line}"),
    }
}

/// One line of `sessions open` input: `<session-id>|<tab name>|<kick|->`,
/// optionally prefixed with `<harness>:` on the id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spec {
    /// Harness, when the line names one.
    pub harness: Option<String>,
    /// Session id.
    pub session_id: String,
    /// Tab name; the first 8 characters of the id when empty.
    pub name: String,
    /// Send the restart prompt.
    pub kick: bool,
}

/// Parse `sessions open` input; blank lines and `#` comments are skipped.
pub fn parse_specs(text: &str) -> Result<Vec<Spec>, String> {
    let mut out = Vec::new();
    for (n, raw) in text.lines().enumerate() {
        let raw = raw.trim();
        if raw.is_empty() || raw.starts_with('#') {
            continue;
        }
        let mut parts = raw.split('|').map(str::trim);
        let id = parts.next().unwrap_or("");
        let name = parts.next().unwrap_or("");
        let mode = parts.next().unwrap_or("-");
        let (harness, sid) = match id.split_once(':') {
            Some((h, s)) => (Some(h.to_owned()), s),
            None => (None, id),
        };
        if !valid_session_id(sid) {
            return Err(format!(
                "line {}: '{id}' is not a session id (expected <session-id>|<tab name>|<kick|->)",
                n + 1
            ));
        }
        if !matches!(mode, "kick" | "-" | "") {
            return Err(format!(
                "line {}: the third field is 'kick' or '-', not '{mode}'",
                n + 1
            ));
        }
        out.push(Spec {
            harness,
            session_id: sid.to_owned(),
            name: if name.is_empty() {
                super::session_view::clip(sid, 8).to_owned()
            } else {
                name.to_owned()
            },
            kick: mode == "kick",
        });
    }
    Ok(out)
}

fn safe_hints() -> &'static Regex {
    static RE: std::sync::OnceLock<Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)closed out clean|safe to (lose|close)|can be cut off|picked up cold|nothing (is )?lost|session is clean|no loose ends|parked")
            .expect("static regex")
    })
}

/// True when a session's last reply says it was finished.
pub fn looks_finished(last_said: &str) -> bool {
    safe_hints().is_match(last_said)
}

/// One dead session found by `sessions scan`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Dead {
    /// Harness.
    pub harness: String,
    /// Session id.
    pub id: String,
    /// Title, when the harness recorded one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Directory the session is resumed from.
    pub cwd: String,
    /// Transcript path.
    pub path: String,
    /// Transcript modification time (Unix seconds).
    pub mtime: i64,
    /// Number of the person's prompts.
    pub prompts: usize,
    /// The person's last prompt.
    pub last_prompt: String,
    /// The session's last visible reply.
    pub last_said: String,
    /// Recorded permission mode.
    pub permission: Permission,
    /// Its last reply says it was finished.
    pub looks_finished: bool,
}

/// One session's summary as `sessions publish` posts it (`session-summary.v1`,
/// design 12): prompt and reply text only with `sessions.publish_text: true`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Summary {
    /// Always 1.
    pub schema_version: u32,
    /// Harness.
    pub harness: String,
    /// Session id.
    pub session_id: String,
    /// Display name.
    pub name: String,
    /// What it is doing.
    pub state: super::session_view::View,
    /// Computer.
    pub machine: String,
    /// Project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// Last activity (RFC 3339, UTC).
    pub last_activity: String,
    /// Last real exchange (RFC 3339, UTC).
    pub spoke_at: String,
    /// Last prompt, 240 characters, only when publishing text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_prompt: Option<String>,
    /// Last reply, 240 characters, only when publishing text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_said: Option<String>,
}

/// The summary of one row.
pub fn summary_of(row: &super::session_view::Row, publish_text: bool) -> Summary {
    use super::session_view::{clip, one_line};
    Summary {
        schema_version: <Summary as crate::schema::Versioned>::VERSION,
        harness: row.harness.clone(),
        session_id: row.session_id.clone(),
        name: row.label.clone(),
        state: row.state,
        machine: row.machine.clone(),
        repo: Some(super::session_view::project(&row.cwd, row.repo.as_deref())),
        last_activity: crate::session::rfc3339(row.active),
        spoke_at: crate::session::rfc3339(if row.spoke > 0 { row.spoke } else { row.active }),
        last_prompt: publish_text.then(|| clip(&one_line(&row.last_prompt), 240).to_owned()),
        last_said: publish_text.then(|| clip(&one_line(&row.last_said), 240).to_owned()),
    }
}

/// A summary read back as a row for `top` (another computer's session).
pub fn row_of(s: &Summary) -> super::session_view::Row {
    let t = |x: &str| crate::session::parse_rfc3339(x).unwrap_or(0);
    super::session_view::Row {
        machine: s.machine.clone(),
        harness: s.harness.clone(),
        session_id: s.session_id.clone(),
        label: s.name.clone(),
        state: s.state,
        named: false,
        cwd: s.repo.clone().unwrap_or_default(),
        repo: s.repo.clone(),
        active: t(&s.last_activity),
        spoke: t(&s.spoke_at),
        last_prompt: s.last_prompt.clone().unwrap_or_default(),
        last_said: s.last_said.clone().unwrap_or_default(),
        pid: None,
        cpu: 0.0,
        rss: 0,
        waiting_for: None,
        account: None,
        tab: None,
        note: None,
        waits: Vec::new(),
        holds: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(mode: Option<&str>) -> Permission {
        Permission {
            mode: mode.map(str::to_owned),
            ..Permission::default()
        }
    }

    #[test]
    fn claude_mode_reused_skip_only_on_request() {
        let id = "29e659a7-c1e0-41e6-9abe-24f96a7969a4";
        assert_eq!(
            resume_argv("claude-code", id, &p(None), false).unwrap(),
            ["claude", "--resume", id]
        );
        assert_eq!(
            resume_argv("claude-code", id, &p(Some("acceptEdits")), false).unwrap()[3..],
            ["--permission-mode", "acceptEdits"]
        );
        assert_eq!(
            resume_argv("claude-code", id, &p(Some("bypassPermissions")), false).unwrap()[3..],
            ["--permission-mode", "bypassPermissions"],
            "the original mode is reused, whatever it was"
        );
        assert_eq!(
            resume_argv("claude-code", id, &p(Some("default")), false)
                .unwrap()
                .len(),
            3
        );
        assert_eq!(
            resume_argv("claude-code", id, &p(Some("x; rm")), false)
                .unwrap()
                .len(),
            3
        );
        assert_eq!(
            resume_argv("claude-code", id, &p(Some("plan")), true).unwrap()[3..],
            ["--dangerously-skip-permissions"]
        );
    }

    #[test]
    fn codex_keeps_harness_and_policy() {
        let perm = Permission {
            approval: Some("on-request".into()),
            sandbox: Some("workspace-write".into()),
            ..Permission::default()
        };
        assert_eq!(
            resume_argv("codex", "0193", &perm, false).unwrap(),
            [
                "codex",
                "resume",
                "0193",
                "--ask-for-approval",
                "on-request",
                "--sandbox",
                "workspace-write"
            ]
        );
        assert_eq!(
            resume_argv("codex", "0193", &perm, true).unwrap()[3..],
            ["--dangerously-bypass-approvals-and-sandbox"]
        );
        assert!(
            resume_argv("pi", "x", &perm, false)
                .unwrap_err()
                .contains("designed, not built")
        );
        assert!(resume_argv("codex", "--x", &perm, false).is_err());
    }

    #[test]
    fn codex_approvals_resume_does_not_accept_are_left_off() {
        for recorded in ["on-failure", "untrusted"] {
            let perm = Permission {
                approval: Some(recorded.into()),
                sandbox: Some("workspace-write".into()),
                ..Permission::default()
            };
            assert_eq!(
                resume_argv("codex", "0193", &perm, false).unwrap(),
                ["codex", "resume", "0193", "--sandbox", "workspace-write"],
                "{recorded}"
            );
        }
    }

    #[test]
    fn launcher_clears_identity_and_quotes() {
        let s = launcher_script(
            "/w/it's here",
            &["claude".into(), "--resume".into(), "abc".into()],
            Some("/s/kick.txt"),
            None,
        );
        assert!(s.contains("cd '/w/it'\\''s here' || exit 1"));
        assert!(!s.contains("export CLAUDE_CONFIG_DIR"));
        let a = launcher_script("/w", &["claude".into()], None, Some("/h/.claude-acct-b"));
        let (unset, export) = (
            a.find("unset").unwrap(),
            a.find("export CLAUDE_CONFIG_DIR=/h/.claude-acct-b")
                .unwrap(),
        );
        assert!(
            unset < export,
            "the account is set after the clearing:\n{a}"
        );
        assert!(s.contains("claude --resume abc \"$(cat /s/kick.txt)\""));
        assert!(s.contains("FOREMAIN_SESSION_ID") && s.contains("CLAUDE|"));
        assert!(s.ends_with("exec bash -l\n"));
    }

    #[test]
    fn the_session_is_exported_after_the_clearing_and_before_the_harness() {
        let base = launcher_script(
            "/w",
            &["claude".into(), "--resume".into(), "s-1".into()],
            None,
            None,
        );
        let s = with_session(&base, "s-1");
        let (unset, export, cd) = (
            s.find("unset").unwrap(),
            s.find("export FOREMAIN_SESSION=s-1\n").unwrap(),
            s.find("\ncd ").unwrap(),
        );
        assert!(unset < export && export < cd, "{s}");
        assert!(
            !CLEARED_ENV_PREFIXES
                .iter()
                .any(|p| "FOREMAIN_SESSION".starts_with(p)),
            "the clearing never removes it"
        );
    }

    #[test]
    fn the_shell_left_after_the_harness_does_not_carry_the_session() {
        let base = launcher_script("/", &["true".into()], None, None);
        let s = with_session(&base, "s-1");
        let (harness, unset, shell) = (
            s.find("\ntrue\n").unwrap(),
            s.find("\nunset FOREMAIN_SESSION\n").unwrap(),
            s.rfind("exec bash -l\n").unwrap(),
        );
        assert!(harness < unset && unset < shell, "{s}");
        // Run it with `env` in place of the login shell: the shell's
        // environment has no FOREMAIN_SESSION.
        let run = s.replace("exec bash -l\n", "exec env\n");
        let out = std::process::Command::new("bash")
            .args(["-c", &run])
            .env("FOREMAIN_SESSION", "inherited")
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let env = String::from_utf8_lossy(&out.stdout);
        assert!(
            !env.lines().any(|l| l.starts_with("FOREMAIN_SESSION=")),
            "{env}"
        );
    }

    #[test]
    fn the_token_is_read_at_launch_and_never_written_into_the_script() {
        let base = launcher_script("/w", &["claude".into()], None, None);
        let s = with_op_token(&base, "/c/foremain/op-service-account.token");
        let (export, cd) = (
            s.find("OP_SERVICE_ACCOUNT_TOKEN=\"$(cat ").unwrap(),
            s.find("\ncd ").unwrap(),
        );
        assert!(export < cd, "{s}");
        assert!(
            s.contains("[ -r /c/foremain/op-service-account.token ]"),
            "{s}"
        );
        assert!(s.ends_with("exec bash -l\n"));
    }

    #[test]
    fn the_window_is_recorded_right_after_the_shebang() {
        let base = launcher_script("/w", &["claude".into()], None, None);
        let s = with_window_record(&base, "/s/lane l1.tty");
        assert_eq!(
            s.lines().nth(1),
            Some("echo \"$(tty) $$\" > '/s/lane l1.tty'"),
            "{s}"
        );
        assert_eq!(s.lines().count(), base.lines().count() + 1);
        assert!(s.starts_with("#!/bin/bash -l\n") && s.ends_with("exec bash -l\n"));
    }

    #[test]
    fn specs() {
        let s = parse_specs("# c\n\nabc-1|api|kick\ncodex:0193||-\nxyz\n").unwrap();
        assert_eq!(s.len(), 3);
        assert!(s[0].kick && s[0].name == "api");
        assert_eq!(s[1].harness.as_deref(), Some("codex"));
        assert_eq!(s[1].name, "0193");
        assert_eq!(s[2].name, "xyz");
        assert!(parse_specs("a b|x").unwrap_err().contains("line 1"));
        assert!(parse_specs("abc|x|now").unwrap_err().contains("kick"));
    }

    #[test]
    fn finished_hints() {
        assert!(looks_finished("All merged; the session is clean."));
        assert!(!looks_finished("Working on it"));
    }
}
