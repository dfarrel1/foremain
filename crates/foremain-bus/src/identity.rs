//! Who is writing or reading.

use std::path::Path;
use std::time::Duration;

use foremain_core::bus::Me;

use crate::env::Env;
use crate::location::Config;

/// The identity of a process working in a directory.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Identity {
    /// Session ID.
    pub session_id: String,
    /// Harness (`claude-code`, `codex`, `pi`, ...).
    pub provider: String,
    /// Agent name.
    pub agent: String,
    /// Owner handle.
    pub owner: String,
    /// Party from the machine configuration.
    pub party: String,
    /// This computer's name.
    pub host: String,
    /// Track, from a `track/<name>` branch.
    pub track: String,
    /// Current branch.
    pub branch: String,
    /// Working directory.
    pub cwd: String,
}

/// Variables that carry an explicit session ID, in the order read.
pub const SESSION_VARS: [&str; 2] = ["FOREMAIN_SESSION_ID", "AGENT_SESSION_ID"];

/// `FOREMAIN_SESSION_ID`, `AGENT_SESSION_ID`, `CLAUDE_SESSION_ID`,
/// `CLAUDE_CODE_SESSION_ID`, then `p<parent process id>`.
pub fn session_id(env: &Env) -> String {
    env.first(&[
        SESSION_VARS[0],
        SESSION_VARS[1],
        "CLAUDE_SESSION_ID",
        "CLAUDE_CODE_SESSION_ID",
    ])
    .map_or_else(|| format!("p{}", env.ppid), String::from)
}

/// `FOREMAIN_HARNESS`, `AGENT_PROVIDER`, else `claude-code` when a Claude Code
/// variable is set, else empty.
pub fn provider(env: &Env) -> String {
    if let Some(v) = env.first(&["FOREMAIN_HARNESS", "AGENT_PROVIDER"]) {
        return v.into();
    }
    if env
        .first(&["CLAUDECODE", "CLAUDE_CODE_SESSION_ID", "CLAUDE_SESSION_ID"])
        .is_some()
    {
        return "claude-code".into();
    }
    String::new()
}

fn git_out(dir: &Path, args: &[&str]) -> Option<String> {
    match foremain_git::git(args, Some(dir), Duration::from_secs(10)) {
        foremain_git::Outcome::Success(o) => Some(o.stdout.trim().to_string()),
        _ => None,
    }
}

/// This computer's host name (from the system, no child process), then
/// `$HOSTNAME`, or empty when neither gives one.
pub fn hostname(env: &Env) -> String {
    let h = gethostname::gethostname()
        .to_string_lossy()
        .trim()
        .to_string();
    if h.is_empty() {
        env.get("HOSTNAME").unwrap_or_default().into()
    } else {
        h
    }
}

/// `AGENT_OWNER`, `WORK_OWNER`, the local part of git `user.email`, `$USER`,
/// then the host name.
pub fn owner(env: &Env, dir: &Path) -> String {
    if let Some(v) = env.first(&["FOREMAIN_OWNER", "AGENT_OWNER", "WORK_OWNER"]) {
        return v.into();
    }
    if let Some(e) = git_out(dir, &["config", "user.email"]).filter(|e| !e.is_empty()) {
        return match e.find('@') {
            Some(i) if i > 0 => e[..i].into(),
            _ => e,
        };
    }
    if let Some(u) = env.get("USER") {
        return u.into();
    }
    let h = hostname(env);
    if h.is_empty() { "unknown".into() } else { h }
}

/// The identity a reader needs for addressing: session, agent, party and
/// track, without the owner and host lookups a writer needs.
pub fn reader(env: &Env, dir: &Path, cfg: &Config) -> Identity {
    let mut id = Identity {
        session_id: session_id(env),
        provider: provider(env),
        agent: env.get("AGENT_NAME").unwrap_or_default().into(),
        party: cfg.party.clone(),
        cwd: dir.to_string_lossy().into_owned(),
        ..Identity::default()
    };
    if let Some(b) = git_out(dir, &["symbolic-ref", "--quiet", "--short", "HEAD"]) {
        if let Some(t) = b.strip_prefix("track/") {
            id.track = t.into();
        }
        id.branch = b;
    }
    id
}

/// The identity of a process working in `dir`.
pub fn current(env: &Env, dir: &Path, cfg: &Config) -> Identity {
    let mut id = Identity {
        session_id: session_id(env),
        provider: provider(env),
        agent: env.get("AGENT_NAME").unwrap_or_default().into(),
        owner: owner(env, dir),
        party: cfg.party.clone(),
        host: cfg.machine.clone(),
        cwd: dir.to_string_lossy().into_owned(),
        ..Identity::default()
    };
    if id.host.is_empty() {
        id.host = hostname(env);
    }
    if let Some(b) = git_out(dir, &["symbolic-ref", "--quiet", "--short", "HEAD"]) {
        if let Some(t) = b.strip_prefix("track/") {
            id.track = t.into();
        }
        id.branch = b;
    }
    id
}

impl Identity {
    /// The reader description used for addressing.
    pub fn me(&self) -> Me {
        Me {
            session_id: self.session_id.clone(),
            track: self.track.clone(),
            agent: self.agent.clone(),
            party: self.party.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_order() {
        let mut env = Env::from_pairs([("CLAUDE_CODE_SESSION_ID", "cc")]);
        assert_eq!(
            (session_id(&env), provider(&env)),
            ("cc".into(), "claude-code".into())
        );
        env.set("CLAUDE_SESSION_ID", "c");
        assert_eq!(session_id(&env), "c");
        env.set("AGENT_SESSION_ID", "neutral");
        env.set("AGENT_PROVIDER", "codex");
        assert_eq!(
            (session_id(&env), provider(&env)),
            ("neutral".into(), "codex".into())
        );
        env.set("FOREMAIN_SESSION_ID", "fm");
        env.set("FOREMAIN_HARNESS", "pi");
        assert_eq!(
            (session_id(&env), provider(&env)),
            ("fm".into(), "pi".into())
        );
        let bare = Env::from_pairs([("HOME", "/h")]);
        assert_eq!(
            (session_id(&bare), provider(&bare)),
            ("p1".into(), String::new())
        );
        let d = tempfile::tempdir().unwrap();
        let mut env = Env::from_pairs([("WORK_OWNER", "w")]);
        assert_eq!(owner(&env, d.path()), "w");
        env.set("AGENT_OWNER", "a");
        assert_eq!(owner(&env, d.path()), "a");
    }
}
