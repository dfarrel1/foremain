//! `guard.wait-in-turn` in the hook (design 9 and 13.3): decides whether the
//! guard is on, reads the harness's default time limit, and lets the core
//! decide.
//!
//! Off by default (design 13.1). On, in `${XDG_CONFIG_HOME}/foremain/config.yaml`:
//!
//! ```yaml
//! wait_in_turn:
//!   guard: on
//! ```
//!
//! or `FOREMAIN_WAIT_GUARD=on` in the session's environment. Off again, ahead
//! of the config: `FOREMAIN_WAIT_GUARD=off`, or the earlier guard's
//! `AGENT_WAIT_GUARD=off` or file `${XDG_CONFIG_HOME}/agent-workflow/wait-guard-off`.
//! A call with no time limit of its own gets `BASH_DEFAULT_TIMEOUT_MS`, else
//! Claude Code's 120 s.

use foremain_core::command::ParsedCommand;
use foremain_core::event::ShellCall;
use foremain_core::guard::{Facts, GuardContext, Refusal, wait_in_turn};

use super::{HookEnv, Run};

/// The switch's value: `Some(true)` on, `Some(false)` off, `None` for
/// anything else.
fn switch(v: &str) -> Option<bool> {
    match v.trim().to_ascii_lowercase().as_str() {
        "on" | "1" | "true" | "yes" | "refuse" => Some(true),
        "off" | "0" | "false" | "no" => Some(false),
        _ => None,
    }
}

/// `wait_in_turn.guard` in the person's config.
pub(crate) fn configured(env: &HookEnv) -> bool {
    let Some(dir) = env.config_dir() else {
        return false;
    };
    let Ok(text) = std::fs::read_to_string(dir.join("foremain/config.yaml")) else {
        return false;
    };
    let v: serde_norway::Value = serde_norway::from_str(&text).unwrap_or(serde_norway::Value::Null);
    match v.get("wait_in_turn").and_then(|w| w.get("guard")) {
        Some(serde_norway::Value::Bool(b)) => *b,
        Some(serde_norway::Value::String(s)) => switch(s) == Some(true),
        _ => false,
    }
}

/// The guard is on for this hook run.
pub(super) fn on(env: &HookEnv) -> bool {
    let set = env
        .first(&["FOREMAIN_WAIT_GUARD", "AGENT_WAIT_GUARD"])
        .and_then(switch);
    if set == Some(false) {
        return false;
    }
    if env
        .config_dir()
        .is_some_and(|c| c.join("agent-workflow/wait-guard-off").is_file())
    {
        return false;
    }
    set == Some(true) || configured(env)
}

/// Decide a shell call. `None` allows, including when the guard is off and
/// when `BASH_DEFAULT_TIMEOUT_MS` is not a number.
pub(super) fn check(
    run: &Run,
    command: &str,
    parsed: &ParsedCommand,
    call: ShellCall,
    ctx: &GuardContext,
    facts: &dyn Facts,
) -> Option<Refusal> {
    let env = run.env;
    if !on(env) {
        return None;
    }
    let default_ms = match env.get("BASH_DEFAULT_TIMEOUT_MS") {
        Some(v) => v.trim().parse::<u64>().ok()?,
        None => wait_in_turn::DEFAULT_TIMEOUT_MS,
    };
    wait_in_turn::check(command, parsed, call, default_ms, ctx, facts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switch_words() {
        assert_eq!(switch("On"), Some(true));
        assert_eq!(switch("refuse"), Some(true));
        assert_eq!(switch(" off "), Some(false));
        assert_eq!(switch("0"), Some(false));
        assert_eq!(switch("maybe"), None);
    }
}
