//! `foremain sessions spawn-worker`: start one worker for one item in a
//! fresh tmux window (design 25.1, docs/context-policy.md).
//!
//! The window runs, under the account's config directory,
//!
//! ```text
//! $HOME/.local/bin/claude --permission-mode bypassPermissions --model claude-opus-5-5 "<prompt>"
//! ```
//!
//! with `[1m]` on the model only with `--large` (large code changes, large
//! reading, long reasoning). The ledger records the new session as a
//! worker with its brief, so `sessions context` and the keeper see its role.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use clap::{Arg, ArgAction, ArgMatches, Command};

/// The model a worker runs on.
pub const MODEL: &str = "claude-opus-5-5";
/// The tmux session workers open in.
pub const TMUX_SESSION: &str = "work";

/// The prompt for a worker named `name` started from `brief`, when no
/// prompt is given.
pub fn prompt_for(name: &str, brief: &Path) -> String {
    format!(
        "You are worker {name}. Read {} in full and act on it now. Your worker name is {name}.",
        brief.display()
    )
}

/// The worker's model: [`MODEL`], or `model`, with `[1m]` when `large`.
pub fn model_for(model: Option<&str>, large: bool) -> String {
    let m = model.unwrap_or(MODEL).replace("[1m]", "");
    if large { format!("{m}[1m]") } else { m }
}

/// The worker's command line.
pub fn argv(claude: &str, model: &str, name: &str, sid: &str, prompt: &str) -> Vec<String> {
    [
        claude,
        "--permission-mode",
        "bypassPermissions",
        "--model",
        model,
        "--name",
        name,
        "--session-id",
        sid,
        prompt,
    ]
    .map(str::to_owned)
    .to_vec()
}

/// The tmux commands that open window `name` in session [`TMUX_SESSION`]
/// running `script`: the session first when it does not exist, then the
/// window, kept from renaming itself.
pub fn tmux_commands(
    session_exists: bool,
    name: &str,
    cwd: &str,
    script: &str,
) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    let target = format!("{TMUX_SESSION}:{name}");
    if session_exists {
        out.push(vec![
            "new-window".into(),
            "-d".into(),
            "-t".into(),
            format!("{TMUX_SESSION}:"),
            "-n".into(),
            name.into(),
            "-c".into(),
            cwd.into(),
            "/bin/bash".into(),
            "-l".into(),
            script.into(),
        ]);
    } else {
        out.push(vec![
            "new-session".into(),
            "-d".into(),
            "-s".into(),
            TMUX_SESSION.into(),
            "-n".into(),
            name.into(),
            "-c".into(),
            cwd.into(),
            "/bin/bash".into(),
            "-l".into(),
            script.into(),
        ]);
    }
    out.push(vec![
        "set-option".into(),
        "-w".into(),
        "-t".into(),
        target,
        "automatic-rename".into(),
        "off".into(),
    ]);
    out
}

/// A worker name is a tmux window name: letters, digits, `-`, `_` and `.`.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// `foremain sessions spawn-worker`.
pub fn command() -> Command {
    Command::new("spawn-worker")
        .about("Start one worker for one item: a fresh tmux window in session `work` running Claude Code under an account, recorded in the ledger as a worker (design 25.1)")
        .arg(Arg::new("name").value_name("NAME").required(true).help("The worker's name: its window, its session name and its ledger name"))
        .arg(Arg::new("brief").long("brief").value_name("FILE").required(true).help("The item's brief file"))
        .arg(Arg::new("account").long("account").value_name("ACCT").required(true).help("The account: its config directory is ~/.claude-acct-<ACCT>"))
        .arg(Arg::new("prompt").long("prompt").value_name("TEXT").help("The first prompt [default: read the brief in full and act on it, with the worker's name]"))
        .arg(Arg::new("large").long("large").action(ArgAction::SetTrue).help("The 1M window ([1m]): only for large code changes, large reading or long reasoning"))
        .arg(Arg::new("model").long("model").value_name("MODEL").help("[default: claude-opus-5-5]"))
        .arg(Arg::new("cwd").long("cwd").value_name("DIR").help("The folder it starts in [default: the current folder]"))
        .arg(Arg::new("owner").long("owner").value_name("WHO").help("The session it reports to, for the ledger"))
        .arg(Arg::new("dry-run").long("dry-run").action(ArgAction::SetTrue).help("Print the launcher and the tmux commands, and start nothing"))
}

fn fail(msg: &str) -> ExitCode {
    eprintln!("foremain sessions spawn-worker: {msg}");
    ExitCode::from(1)
}

fn tmux(args: &[String]) -> Result<String, String> {
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    match foremain_git::run("tmux", &a, None, Duration::from_secs(10)) {
        foremain_git::Outcome::Success(o) => Ok(o.stdout),
        _ => Err(format!("tmux {} failed", a.join(" "))),
    }
}

fn abs(ctx: &super::ctx::Ctx, p: &str) -> PathBuf {
    let p = Path::new(p);
    if p.is_absolute() {
        p.to_owned()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| ctx.home.clone())
            .join(p)
    }
}

/// Run `foremain sessions spawn-worker`.
pub fn cmd(ctx: &super::ctx::Ctx, m: &ArgMatches) -> ExitCode {
    let get = |k: &str| m.get_one::<String>(k).map(String::as_str);
    let name = get("name").unwrap_or("");
    if !valid_name(name) {
        return fail(&format!(
            "{name:?}: a name is letters, digits, '-', '_' and '.'"
        ));
    }
    let account = get("account").unwrap_or("");
    if !valid_name(account) {
        return fail(&format!("{account:?}: not an account name"));
    }
    let config_dir = ctx.home.join(format!(".claude-acct-{account}"));
    if !config_dir.is_dir() {
        return fail(&format!(
            "{}: no such account directory",
            config_dir.display()
        ));
    }
    let brief = abs(ctx, get("brief").unwrap_or(""));
    if !brief.is_file() {
        return fail(&format!("{}: no such brief", brief.display()));
    }
    let cwd = get("cwd").map_or_else(
        || std::env::current_dir().unwrap_or_else(|_| ctx.home.clone()),
        |d| abs(ctx, d),
    );
    let windows = tmux(&[
        "list-windows".into(),
        "-t".into(),
        format!("{TMUX_SESSION}:"),
        "-F".into(),
        "#{window_name}".into(),
    ]);
    let exists = windows.is_ok();
    if windows.is_ok_and(|w| w.lines().any(|l| l == name)) {
        return fail(&format!(
            "{TMUX_SESSION}:{name} already runs; one item per worker"
        ));
    }
    let Some(sid) = super::handoff::new_session_id() else {
        return fail("could not make a session id");
    };
    let claude = ctx.home.join(".local/bin/claude").display().to_string();
    let prompt = get("prompt").map_or_else(|| prompt_for(name, &brief), str::to_owned);
    let model = model_for(get("model"), m.get_flag("large"));
    let argv = argv(&claude, &model, name, &sid, &prompt);
    let cwd_s = cwd.display().to_string();
    let config_s = config_dir.display().to_string();
    let script = foremain_core::recover::launcher_script(&cwd_s, &argv, None, Some(&config_s));
    let launch = ctx.launch_dir().join(format!("worker-{name}-{sid}.sh"));
    let launch_s = launch.display().to_string();
    let cmds = tmux_commands(exists, name, &cwd_s, &launch_s);
    if m.get_flag("dry-run") {
        println!("{launch_s}:\n{script}");
        for c in &cmds {
            println!("tmux {}", c.join(" "));
        }
        return ExitCode::SUCCESS;
    }
    if let Err(e) = crate::hook::state::write_private(&launch, script.as_bytes()) {
        return fail(&format!("{launch_s}: {e}"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&launch, std::fs::Permissions::from_mode(0o700));
    }
    for c in &cmds {
        if let Err(e) = tmux(c) {
            return fail(&e);
        }
    }
    let u = foremain_core::continuity::Update {
        config_dir: Some(config_s),
        account: Some(account.to_owned()),
        cwd: Some(cwd_s),
        role: Some(foremain_core::continuity::Role::Worker),
        owner: get("owner").map(str::to_owned),
        brief: Some(brief.display().to_string()),
        name: Some(name.to_owned()),
        terminal: Some(format!("tmux:{TMUX_SESSION}:{name}")),
        ..Default::default()
    };
    if let Err(e) = super::ledger::upsert(ctx, &sid, Some("claude-code"), &u, None) {
        eprintln!("foremain sessions spawn-worker: ledger: {e}");
    }
    println!("{TMUX_SESSION}:{name} session {sid} model {model}");
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_worker_runs_opus_on_the_standard_window_unless_large() {
        assert_eq!(model_for(None, false), "claude-opus-5-5");
        assert_eq!(model_for(None, true), "claude-opus-5-5[1m]");
        assert_eq!(
            model_for(Some("claude-opus-5-5[1m]"), false),
            "claude-opus-5-5"
        );
        assert_eq!(
            model_for(Some("claude-sonnet-5-5"), true),
            "claude-sonnet-5-5[1m]"
        );
    }

    #[test]
    fn the_command_line_is_the_prescribed_one_with_name_and_session_id() {
        let a = argv(
            "/h/.local/bin/claude",
            "claude-opus-5-5",
            "fm-x",
            "id-1",
            "Go.",
        );
        assert_eq!(
            a,
            [
                "/h/.local/bin/claude",
                "--permission-mode",
                "bypassPermissions",
                "--model",
                "claude-opus-5-5",
                "--name",
                "fm-x",
                "--session-id",
                "id-1",
                "Go."
            ]
        );
    }

    #[test]
    fn the_launcher_exports_the_account_and_quotes_the_prompt() {
        let a = argv(
            "claude",
            MODEL,
            "w",
            "id",
            &prompt_for("w", Path::new("/b/it's.md")),
        );
        let s =
            foremain_core::recover::launcher_script("/repo", &a, None, Some("/h/.claude-acct-gov"));
        assert!(
            s.contains("export CLAUDE_CONFIG_DIR=/h/.claude-acct-gov\n"),
            "{s}"
        );
        assert!(s.contains("cd /repo || exit 1\n"), "{s}");
        assert!(
            s.contains("--permission-mode bypassPermissions --model claude-opus-5-5"),
            "{s}"
        );
        assert!(s.contains("Read /b/it'\\''s.md in full"), "{s}");
        assert!(s.ends_with("exec bash -l\n"), "{s}");
    }

    #[test]
    fn tmux_makes_the_work_session_once_then_windows() {
        let first = tmux_commands(false, "w1", "/r", "/l.sh");
        assert_eq!(first[0][..4], ["new-session", "-d", "-s", "work"]);
        assert_eq!(first[0][4..6], ["-n", "w1"]);
        let next = tmux_commands(true, "w2", "/r", "/l.sh");
        assert_eq!(next[0][..4], ["new-window", "-d", "-t", "work:"]);
        assert_eq!(next[0].last().map(String::as_str), Some("/l.sh"));
        assert_eq!(
            next[1],
            [
                "set-option",
                "-w",
                "-t",
                "work:w2",
                "automatic-rename",
                "off"
            ]
        );
    }

    #[test]
    fn names_are_window_names() {
        assert!(valid_name("fm-ctx"));
        assert!(valid_name("gb_lead.12"));
        assert!(!valid_name(""));
        assert!(!valid_name("a b"));
        assert!(!valid_name("a:b"));
        assert!(!valid_name("../x"));
    }
}
