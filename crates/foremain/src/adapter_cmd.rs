//! `foremain adapter install|uninstall|status <harness>` (design 4.2, 8.1,
//! 13.5): write, remove or show one harness's wiring. Install and uninstall
//! are dry runs that print the change unless `--apply` is given.
//!
//! Rules for another tool's config (13.5): project-level files only, only
//! foremAIn's own entries added, every other entry kept, a diff before
//! `--apply`, a backup of the previous file, and `uninstall` removes exactly
//! foremAIn's entries.
//!
//! | Harness | What install writes |
//! |---|---|
//! | `codex` | `.codex/hooks.json` matcher groups calling `foremain hook --harness codex <event>`; the `AGENTS.md` managed block |
//! | `git` | `${XDG_DATA_HOME}/foremain/shim/git` (a link to this binary), `${XDG_DATA_HOME}/foremain/git-hooks/<name>` files, and the global `core.hooksPath` pointing at them |
//! | `pi` | `<pi agent dir>/extensions/foremain.ts` (the shipped extension; pi's agent dir is `PI_CODING_AGENT_DIR`, else `~/.pi/agent`); the `AGENTS.md` managed block when run in a repository |
//! | `hermes` | Tagged lines in the profile's `config.yaml` (`HERMES_HOME`, else `~/.hermes`): `pre_llm_call`, `pre_tool_call` and `on_session_end` hooks naming `--repo`, `--session` and `--bus`, and a `foremain bus mcp` server when the bus is known; the `AGENTS.md` managed block |
//! | `claude-code` | Nothing: it is the plugin; this prints how to enable it |
//! | `t3code` | A plugin directory in `${XDG_DATA_HOME}/foremain/t3code-plugin/` and `--plugin-dir <it>` in each Claude instance of T3 Code's `userdata/settings.json` ([`t3`]) |
//!
//! For `antigravity`, `codex`, `gemini` and `pi`, install also writes the skills
//! embedded in this binary into the harness's user skills directory, and
//! uninstall removes exactly them ([`crate::skills_install`]).

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Arg, ArgAction, ArgMatches, Command};
use serde_json::Value;

use crate::git_hook;
use crate::hook::facts;
use crate::instructions;
use crate::shim;

mod t3;

/// The harnesses `adapter` takes.
pub const ADAPTERS: &[&str] = &[
    "claude-code",
    "codex",
    "pi",
    "hermes",
    "gemini",
    "antigravity",
    "git",
    "t3code",
];

fn verb(name: &'static str, about: &'static str, apply: bool) -> Command {
    let mut c = Command::new(name)
        .about(about)
        .arg(
            Arg::new("harness")
                .required(true)
                .value_name("HARNESS")
                .value_parser(clap::builder::PossibleValuesParser::new(ADAPTERS))
                .help("claude-code, codex, pi, hermes, gemini, antigravity, git or t3code"),
        )
        .arg(
            Arg::new("repo")
                .long("repo")
                .value_name("DIR")
                .help("The repository for project-level files (default: the current directory's)"),
        )
        .arg(
            Arg::new("bus")
                .long("bus")
                .value_name("NAME")
                .help("hermes: the bus its hooks and MCP server use (default: the bus the repository declares)"),
        )
        .arg(
            Arg::new("hermes-home")
                .long("hermes-home")
                .value_name("DIR")
                .help("hermes: the profile directory (default: $HERMES_HOME, else ~/.hermes); one profile per concurrent session"),
        )
        .arg(
            Arg::new("t3-home")
                .long("t3-home")
                .value_name("DIR")
                .help("t3code: T3 Code's home (default: $T3CODE_HOME, else ~/.t3)"),
        )
        .arg(
            Arg::new("user")
                .long("user")
                .action(ArgAction::SetTrue)
                .help("Wire user-level config instead of project-level files: ~/.codex/hooks.json (codex), ~/.gemini/... (gemini, antigravity)"),
        );
    if name == "install" {
        c = c.arg(
            Arg::new("force-enable")
                .long("force-enable")
                .action(ArgAction::SetTrue)
                .help("antigravity: turn foremAIn's hooks back on when the file has \"enabled\": false (default: keep them off and say so)"),
        );
    }
    if apply {
        c = c.arg(
            Arg::new("apply")
                .long("apply")
                .action(ArgAction::SetTrue)
                .help("Make the change (default: show it and change nothing)"),
        );
    }
    c
}

/// The `adapter` command.
pub fn command() -> Command {
    Command::new("adapter")
        .about("Write, remove or show one harness's wiring; dry run by default")
        .subcommand_required(true)
        .subcommand(verb(
            "install",
            "Write a harness's wiring (dry run unless --apply)",
            true,
        ))
        .subcommand(verb(
            "uninstall",
            "Remove exactly foremAIn's wiring (dry run unless --apply)",
            true,
        ))
        .subcommand(verb(
            "status",
            "Show whether a harness's wiring is in place",
            false,
        ))
}

/// What a step would do to one file.
#[derive(Debug)]
struct FileChange {
    path: PathBuf,
    before: Option<String>,
    after: Option<String>,
}

impl FileChange {
    fn changed(&self) -> bool {
        self.before != self.after
    }
}

fn refuse(cmd: &str, what: &str, why: &str, fix: &str) -> ExitCode {
    eprintln!("foremain adapter {cmd}: {what}\nwhy: {why}\nfix: {fix}");
    ExitCode::from(1)
}

#[allow(clippy::many_single_char_names)]
/// A line diff of `a` to `b` (longest common subsequence), as `-`/`+`/` `
/// lines; unchanged runs longer than six lines are shortened.
pub fn diff(a: &str, b: &str) -> String {
    let (x, y): (Vec<&str>, Vec<&str>) = (a.lines().collect(), b.lines().collect());
    let (n, m) = (x.len(), y.len());
    let mut l = vec![vec![0usize; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            l[i][j] = if x[i] == y[j] {
                l[i + 1][j + 1] + 1
            } else {
                l[i + 1][j].max(l[i][j + 1])
            };
        }
    }
    let mut ops: Vec<(char, &str)> = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < n || j < m {
        if i < n && j < m && x[i] == y[j] {
            ops.push((' ', x[i]));
            i += 1;
            j += 1;
        } else if i < n && (j == m || l[i + 1][j] >= l[i][j + 1]) {
            ops.push(('-', x[i]));
            i += 1;
        } else {
            ops.push(('+', y[j]));
            j += 1;
        }
    }
    let mut out = String::new();
    let mut k = 0;
    while k < ops.len() {
        if ops[k].0 == ' ' {
            let start = k;
            while k < ops.len() && ops[k].0 == ' ' {
                k += 1;
            }
            let run = &ops[start..k];
            if run.len() > 6 {
                for (_, t) in &run[..2] {
                    out.push_str(&format!("  {t}\n"));
                }
                out.push_str(&format!("  ... {} unchanged lines\n", run.len() - 4));
                for (_, t) in &run[run.len() - 2..] {
                    out.push_str(&format!("  {t}\n"));
                }
            } else {
                for (_, t) in run {
                    out.push_str(&format!("  {t}\n"));
                }
            }
        } else {
            out.push_str(&format!("{} {}\n", ops[k].0, ops[k].1));
            k += 1;
        }
    }
    out
}

fn show(c: &FileChange) {
    match (&c.before, &c.after) {
        (None, Some(a)) => {
            println!("create {}:", c.path.display());
            print!("{}", diff("", a));
        }
        (Some(_), None) => println!("remove {}", c.path.display()),
        (Some(b), Some(a)) => {
            println!("change {}:", c.path.display());
            print!("{}", diff(b, a));
        }
        (None, None) => {}
    }
}

/// Write `text` to `path` atomically, keeping an existing file's mode (new
/// files get 0644: these are project files, often committed).
fn write_file(path: &Path, text: &str) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(
        ".{}.foremain-tmp-{}",
        path.file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned()),
        std::process::id()
    ));
    std::fs::write(&tmp, text)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(path).map_or(0o644, |m| m.permissions().mode() & 0o777);
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode))?;
    }
    std::fs::rename(&tmp, path)
}

/// Where the previous copy of `path` is kept: outside the repository, in
/// foremAIn's state directory, so install and uninstall leave nothing in the
/// work tree beyond their own entries.
/// `${XDG_STATE_HOME}/foremain/backups/<12 hex of the file's path>/<name>.<unix time>`.
fn backup_path(path: &Path) -> Option<PathBuf> {
    let dir = crate::hook::state::state_dir().ok()?;
    let key = foremain_core::coldstart::marker_key(&path.display().to_string());
    let name = path.file_name()?.to_string_lossy().into_owned();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    Some(dir.join("backups").join(key).join(format!("{name}.{now}")))
}

/// Apply one change; returns where the previous copy was kept, if any.
fn apply_change(c: &FileChange) -> std::io::Result<Option<PathBuf>> {
    if !c.changed() {
        return Ok(None);
    }
    let mut kept = None;
    if let Some(b) = &c.before {
        let p = backup_path(&c.path).ok_or_else(|| {
            std::io::Error::other(
                "no state directory for the backup (HOME and XDG_STATE_HOME unset)",
            )
        })?;
        crate::hook::state::write_private(&p, b.as_bytes())?;
        kept = Some(p);
    }
    if let Some(a) = &c.after {
        return write_file(&c.path, a).map(|()| kept);
    }
    std::fs::remove_file(&c.path)?;
    // Remove the directory foremAIn may have created, when empty.
    if let Some(d) = c.path.parent() {
        let _ = std::fs::remove_dir(d);
    }
    Ok(kept)
}

fn repo_root(m: &ArgMatches) -> Result<PathBuf, String> {
    let dir = m.get_one::<String>("repo").map_or_else(
        || std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
        PathBuf::from,
    );
    facts::tree_of(&dir)
        .map(|t| t.toplevel)
        .ok_or_else(|| format!("{} is not inside a git work tree", dir.display()))
}

// ---------------------------------------------------------------- codex ---

const CODEX_HOOKS: &str = ".codex/hooks.json";

/// What Codex asks before foremAIn's hooks run. foremAIn never bypasses it.
const CODEX_TRUST_NOTE: &str = "Codex runs these hooks only after you trust them: start codex and approve them with /hooks (a project's hooks also need the project trusted). foremAIn never passes --dangerously-bypass-hook-trust.";
const AGENTS_MD: &str = "AGENTS.md";

fn read_opt(p: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(p) {
        Ok(t) => Ok(Some(t)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot read {}: {e}", p.display())),
    }
}

fn pretty(v: &Value) -> String {
    let mut s = serde_json::to_string_pretty(v).unwrap_or_default();
    s.push('\n');
    s
}

fn parse_hooks(p: &Path, text: &str) -> Result<Value, String> {
    serde_json::from_str(text).map_err(|e| format!("{} is not valid JSON: {e}", p.display()))
}

/// Codex's home: `$CODEX_HOME`, else `~/.codex`. User-level hooks live in
/// its `hooks.json`.
fn codex_home() -> Result<PathBuf, String> {
    match std::env::var_os("CODEX_HOME").filter(|h| !h.is_empty()) {
        Some(h) => Ok(PathBuf::from(h)),
        None => Ok(home_dir()?.join(".codex")),
    }
}

/// The hooks file `codex` install writes: the project's `.codex/hooks.json`,
/// or with `--user` (no `root`) `$CODEX_HOME/hooks.json`.
fn codex_hooks_path(root: Option<&Path>) -> Result<PathBuf, String> {
    match root {
        Some(r) => Ok(r.join(CODEX_HOOKS)),
        None => Ok(codex_home()?.join("hooks.json")),
    }
}

fn codex_changes(root: Option<&Path>, install: bool) -> Result<Vec<FileChange>, String> {
    let hooks_path = codex_hooks_path(root)?;
    let before = read_opt(&hooks_path)?;
    let mut doc = match &before {
        Some(t) => parse_hooks(&hooks_path, t)?,
        None => serde_json::json!({}),
    };
    if install {
        foremain_adapters::codex::merge_ours(&mut doc)
            .map_err(|e| format!("{}: {e}", hooks_path.display()))?;
    } else {
        foremain_adapters::codex::strip_ours(&mut doc);
    }
    let empty = doc.as_object().is_some_and(|o| {
        o.iter()
            .all(|(k, v)| k == "hooks" && v.as_object().is_some_and(serde_json::Map::is_empty))
    });
    let unchanged = before
        .as_deref()
        .and_then(|b| serde_json::from_str::<Value>(b).ok())
        .is_some_and(|b| b == doc);
    let after = match &before {
        // The content is already right: keep the person's formatting.
        Some(b) if unchanged => Some(b.clone()),
        // Uninstall left nothing but an empty hooks object.
        _ if !install && empty => None,
        _ => Some(pretty(&doc)),
    };
    let mut changes = vec![FileChange {
        path: hooks_path,
        before,
        after,
    }];
    // The instruction block belongs to a repository; user-level install
    // writes none (skills reach Codex through ~/.agents/skills).
    if let Some(r) = root {
        changes.push(agents_change(r, "codex", install)?);
    }
    Ok(changes)
}

fn codex_status(root: Option<&Path>) -> ExitCode {
    let hooks_path = match codex_hooks_path(root) {
        Ok(p) => p,
        Err(e) => {
            println!("codex: {e}");
            return ExitCode::from(1);
        }
    };
    let mut ok = true;
    match read_opt(&hooks_path) {
        Ok(Some(t)) => match parse_hooks(&hooks_path, &t) {
            Ok(doc) => {
                let (have, lack) = foremain_adapters::codex::wired_events(&doc);
                println!(
                    "{}: {} of {} events wired{}",
                    hooks_path.display(),
                    have.len(),
                    have.len() + lack.len(),
                    if lack.is_empty() {
                        String::new()
                    } else {
                        format!(" (missing: {})", lack.join(", "))
                    }
                );
                ok &= lack.is_empty();
            }
            Err(e) => {
                println!("{e}");
                ok = false;
            }
        },
        Ok(None) => {
            println!("{}: absent", hooks_path.display());
            ok = false;
        }
        Err(e) => {
            println!("{e}");
            ok = false;
        }
    }
    if let Some(r) = root {
        ok &= agents_status(r, "codex");
    }
    println!(
        "codex: hook format targeted: Codex {}; {}",
        foremain_adapters::codex::TARGET_VERSION,
        CODEX_TRUST_NOTE
    );
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn run_changes(
    cmd: &str,
    harness: &str,
    changes: &[FileChange],
    apply: bool,
    after_note: &str,
) -> ExitCode {
    let todo: Vec<&FileChange> = changes.iter().filter(|c| c.changed()).collect();
    if todo.is_empty() {
        println!("foremain adapter {cmd} {harness}: nothing to change");
        return ExitCode::SUCCESS;
    }
    for c in &todo {
        show(c);
    }
    if !apply {
        println!(
            "\ndry run: nothing was changed. To make this change: foremain adapter {cmd} {harness} --apply"
        );
        return ExitCode::SUCCESS;
    }
    for c in &todo {
        match apply_change(c) {
            Ok(Some(kept)) => println!("previous {} kept at {}", c.path.display(), kept.display()),
            Ok(None) => {}
            Err(e) => {
                return refuse(
                    cmd,
                    &format!("could not write {}", c.path.display()),
                    &e.to_string(),
                    "check the file's permissions and that the state directory is writable, then re-run",
                );
            }
        }
    }
    println!("done.{after_note}");
    ExitCode::SUCCESS
}

// ------------------------------------------------------- AGENTS.md block ---

/// The `AGENTS.md` managed block change for `harness` in `root`.
fn agents_change(root: &Path, harness: &str, install: bool) -> Result<FileChange, String> {
    let agents = root.join(AGENTS_MD);
    let before = read_opt(&agents)?;
    let text = before.clone().unwrap_or_default();
    let after = if install {
        Some(
            instructions::upsert(&text, &instructions::block(harness))
                .map_err(|e| format!("{}: {e}", agents.display()))?,
        )
    } else {
        let r = instructions::remove(&text).map_err(|e| format!("{}: {e}", agents.display()))?;
        match &before {
            None => None,
            Some(_) if r.trim().is_empty() => None,
            Some(_) => Some(r),
        }
    };
    Ok(FileChange {
        path: agents,
        before,
        after,
    })
}

/// One status line for the `AGENTS.md` block; true when current.
fn agents_status(root: &Path, harness: &str) -> bool {
    let agents = root.join(AGENTS_MD);
    let want = instructions::block(harness);
    let text = read_opt(&agents).ok().flatten();
    let up_to_date =
        format!("managed block out of date (re-run: foremain adapter install {harness} --apply)");
    let line = match text.as_deref().map(instructions::current) {
        Some(Some(b)) if b == want => "managed block current",
        Some(Some(_)) => up_to_date.as_str(),
        Some(None) => "no managed block",
        None => "absent",
    };
    println!("{}: {line}", agents.display());
    line == "managed block current"
}

// ------------------------------------------------------------------- pi ---

/// pi's agent directory: `PI_CODING_AGENT_DIR`, else `~/.pi/agent`.
fn pi_agent_dir() -> Option<PathBuf> {
    std::env::var("PI_CODING_AGENT_DIR")
        .ok()
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var("HOME")
                .ok()
                .filter(|h| !h.is_empty())
                .map(|h| Path::new(&h).join(".pi/agent"))
        })
}

fn pi_changes(
    ext_dir: &Path,
    root: Option<&Path>,
    install: bool,
) -> Result<Vec<FileChange>, String> {
    use foremain_adapters::pi;
    let ext = ext_dir.join(pi::EXTENSION_FILE);
    let before = read_opt(&ext)?;
    if let Some(b) = &before
        && !pi::is_ours(b)
    {
        return Err(format!(
            "{} exists and is not foremAIn's extension (its first line is not `{}`)",
            ext.display(),
            pi::EXTENSION_MARKER
        ));
    }
    let after = install.then(|| pi::EXTENSION.to_owned());
    let mut changes = vec![FileChange {
        path: ext,
        before,
        after,
    }];
    if let Some(r) = root {
        changes.push(agents_change(r, "pi", install)?);
    }
    Ok(changes)
}

/// Today's bus extension, which also delivers the bus into pi.
fn pi_legacy_note(ext_dir: &Path) -> String {
    let old = ext_dir.join("agent-bus.ts");
    if old.is_file() {
        format!(
            "\nnote: {} (the agent-bus extension) is also installed; it delivers the same bus events, so each would show twice. Move it out of the extensions directory once foremAIn's is in place.",
            old.display()
        )
    } else {
        String::new()
    }
}

fn pi_status(ext_dir: &Path, root: Option<&Path>) -> ExitCode {
    use foremain_adapters::pi;
    let ext = ext_dir.join(pi::EXTENSION_FILE);
    let mut ok = match read_opt(&ext) {
        Ok(Some(t)) if t == pi::EXTENSION => {
            println!("{}: current", ext.display());
            true
        }
        Ok(Some(t)) if pi::is_ours(&t) => {
            println!(
                "{}: out of date (re-run: foremain adapter install pi --apply)",
                ext.display()
            );
            false
        }
        Ok(Some(_)) => {
            println!("{}: not foremAIn's extension", ext.display());
            false
        }
        Ok(None) => {
            println!("{}: absent", ext.display());
            false
        }
        Err(e) => {
            println!("{e}");
            false
        }
    };
    match root {
        Some(r) => ok &= agents_status(r, "pi"),
        None => println!("AGENTS.md: not in a repository (run inside one, or pass --repo <dir>)"),
    }
    print!("{}", pi_legacy_note(ext_dir).trim_start_matches('\n'));
    if !pi_legacy_note(ext_dir).is_empty() {
        println!();
    }
    println!(
        "pi: extension API targeted: pi {}; the git shim covers git run outside pi's bash tool (foremain adapter install git)",
        pi::TARGET_VERSION
    );
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn pi_run(verb: &str, vm: &ArgMatches, apply: bool) -> ExitCode {
    let Some(agent_dir) = pi_agent_dir() else {
        return refuse(
            verb,
            "no pi agent directory",
            "neither PI_CODING_AGENT_DIR nor HOME is set",
            "set HOME (or PI_CODING_AGENT_DIR), then re-run",
        );
    };
    let ext_dir = agent_dir.join("extensions");
    // The extension is per person; the AGENTS.md block is per repository.
    let root = match repo_root(vm) {
        Ok(r) => Some(r),
        Err(_) if vm.get_one::<String>("repo").is_none() => None,
        Err(e) => {
            return refuse(
                verb,
                &e,
                "AGENTS.md lives at a repository's root",
                "pass --repo <dir> naming a git work tree",
            );
        }
    };
    if verb == "status" {
        return pi_status(&ext_dir, root.as_deref());
    }
    let install = verb == "install";
    match pi_changes(&ext_dir, root.as_deref(), install) {
        Ok(ch) => {
            if root.is_none() {
                println!(
                    "not in a repository: AGENTS.md (the skills index) is left alone; run this inside each repository pi works in, or pass --repo <dir>"
                );
            }
            let note = if install {
                format!(
                    "\npi loads extensions when it starts: restart pi (or /reload) to use it.{}",
                    pi_legacy_note(&ext_dir)
                )
            } else {
                String::new()
            };
            run_changes(verb, "pi", &ch, apply, &note)
        }
        Err(e) => refuse(
            verb,
            &e,
            "foremAIn writes only its own files, and never replaces one",
            "move that file away, then re-run",
        ),
    }
}

// --------------------------------------------------------------- hermes ---

/// Everything `adapter <verb> hermes` works from.
struct HermesPlan {
    config: PathBuf,
    params: foremain_adapters::hermes::Params,
    profile: String,
}

fn hermes_plan(vm: &ArgMatches, root: &Path) -> Result<HermesPlan, (String, String, String)> {
    use foremain_adapters::hermes;
    let profile = vm
        .get_one::<String>("hermes-home")
        .cloned()
        .or_else(|| {
            hermes::profile_dir(
                std::env::var("HERMES_HOME").ok().as_deref(),
                std::env::var("HOME").ok().as_deref(),
            )
        })
        .ok_or_else(|| {
            (
                "no Hermes profile directory".to_owned(),
                "neither --hermes-home, HERMES_HOME nor HOME is set".to_owned(),
                "pass --hermes-home <dir>".to_owned(),
            )
        })?;
    let profile = std::fs::canonicalize(&profile).map_or(profile, |p| p.display().to_string());
    let bus = vm.get_one::<String>("bus").cloned().or_else(|| {
        let env = foremain_bus::env::Env::from_process();
        foremain_bus::location::resolve_bus(&env, root, None)
            .ok()
            .filter(|(_, src)| src.declared())
            .map(|(name, _)| name)
    });
    Ok(HermesPlan {
        config: Path::new(&profile).join("config.yaml"),
        params: hermes::Params {
            repo: root.display().to_string(),
            session: hermes::profile_session_id(&profile),
            bus,
        },
        profile,
    })
}

fn hermes_changes(p: &HermesPlan, root: &Path, install: bool) -> Result<Vec<FileChange>, String> {
    use foremain_adapters::hermes;
    let before = read_opt(&p.config)?;
    let text = before.clone().unwrap_or_default();
    let after = if install {
        Some(
            hermes::merge_ours(&text, &p.params)
                .map_err(|e| format!("{}: {e}", p.config.display()))?,
        )
    } else {
        let s = hermes::strip_ours(&text);
        match &before {
            None => None,
            Some(_) if s.trim().is_empty() => None,
            Some(_) => Some(s),
        }
    };
    Ok(vec![
        FileChange {
            path: p.config.clone(),
            before,
            after,
        },
        agents_change(root, "hermes", install)?,
    ])
}

fn hermes_notes(p: &HermesPlan, text: &str) -> String {
    let mut n = String::new();
    if p.params.bus.is_none() {
        n.push_str("\nnote: no bus is named (--bus) or declared by the repository, so the hooks deliver no bus events and no MCP server is written. Re-run with --bus <name> to add them.");
    }
    if foremain_adapters::hermes::has_legacy_bus_hook(text) {
        n.push_str(&format!("\nnote: {} also runs today's bus hook (abus deliver); with both, each bus event shows twice. Remove that hook entry once foremAIn's is in place.", p.config.display()));
    }
    n
}

fn hermes_status(p: &HermesPlan, root: &Path) -> ExitCode {
    use foremain_adapters::hermes;
    let text = read_opt(&p.config);
    let mut ok = match &text {
        Ok(Some(t)) => match hermes::state(t, &p.params) {
            Some(true) => {
                println!("{}: foremAIn's entries current", p.config.display());
                true
            }
            Some(false) => {
                println!(
                    "{}: foremAIn's entries out of date or for another repo, bus or session (re-run: foremain adapter install hermes --apply)",
                    p.config.display()
                );
                false
            }
            None => {
                println!("{}: no foremAIn entries", p.config.display());
                false
            }
        },
        Ok(None) => {
            println!("{}: absent", p.config.display());
            false
        }
        Err(e) => {
            println!("{e}");
            false
        }
    };
    ok &= agents_status(root, "hermes");
    println!(
        "hermes: profile {} is session {}; bus: {}",
        p.profile,
        p.params.session,
        p.params.bus.as_deref().unwrap_or("none")
    );
    print!(
        "{}",
        hermes_notes(p, text.ok().flatten().as_deref().unwrap_or("")).trim_start_matches('\n')
    );
    println!(
        "\nhermes: hook format targeted: Hermes Agent {}; a version without pre_tool_call skips it, and the git shim and git hooks guard instead (foremain adapter install git)",
        hermes::TARGET_VERSION
    );
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn hermes_run(verb: &str, vm: &ArgMatches, apply: bool) -> ExitCode {
    let root = match repo_root(vm) {
        Ok(r) => r,
        Err(e) => {
            return refuse(
                verb,
                &e,
                "Hermes hooks run outside the project, so each names the repository its sessions work in",
                "run inside the repository, or pass --repo <dir>",
            );
        }
    };
    let p = match hermes_plan(vm, &root) {
        Ok(p) => p,
        Err((what, why, fix)) => return refuse(verb, &what, &why, &fix),
    };
    if verb == "status" {
        return hermes_status(&p, &root);
    }
    let install = verb == "install";
    match hermes_changes(&p, &root, install) {
        Ok(ch) => {
            let text = ch[0].before.clone().unwrap_or_default();
            let note = if install {
                format!(
                    "{}\nHermes asks you to approve new hooks the first time they run; approve them there (foremAIn never sets hooks_auto_accept). Then restart this profile's gateway so it reads them: HERMES_HOME={} hermes gateway stop\nStart this profile's sessions with: HERMES_HOME={} foremain run hermes -- chat (so foremain commands from the terminal tool run as session {}). Give each concurrent session its own profile. If this Hermes version has no pre_tool_call hook, the git fallback guards instead: foremain adapter install git --apply",
                    hermes_notes(&p, &text),
                    shell_quote(&p.profile),
                    shell_quote(&p.profile),
                    p.params.session
                )
            } else {
                String::new()
            };
            run_changes(verb, "hermes", &ch, apply, &note)
        }
        Err(e) => refuse(
            verb,
            &e,
            "foremAIn changes only files it can extend line by line, and never replaces one",
            "fix or move the file, then re-run",
        ),
    }
}

fn shell_quote(s: &str) -> String {
    foremain_adapters::codex::shell_quote(s)
}

// ------------------------------------------------------------------ git ---

/// The paths `adapter install git` manages.
#[derive(Debug)]
struct GitPaths {
    shim_dir: PathBuf,
    shim: PathBuf,
    hooks_dir: PathBuf,
}

fn git_paths() -> Option<GitPaths> {
    let data = shim::data_dir(
        std::env::var("XDG_DATA_HOME").ok().as_deref(),
        std::env::var("HOME").ok().as_deref(),
    )?;
    let shim_dir = data.join("shim");
    Some(GitPaths {
        shim: shim_dir.join("git"),
        shim_dir,
        hooks_dir: data.join("git-hooks"),
    })
}

fn global_hooks_path() -> Option<String> {
    match foremain_git::git(
        ["config", "--global", "--get", "core.hooksPath"],
        None,
        std::time::Duration::from_secs(10),
    ) {
        foremain_git::Outcome::Success(o) => {
            Some(o.stdout.trim().to_owned()).filter(|s| !s.is_empty())
        }
        _ => None,
    }
}

fn shim_on_path_first(shim_dir: &Path) -> (bool, bool) {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
    let c = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let want = c(shim_dir);
    let pos = dirs.iter().position(|d| c(d) == want);
    // First among the directories that hold a git.
    let first_git = dirs.iter().position(|d| d.join("git").is_file());
    (pos.is_some(), pos.is_some() && pos == first_git)
}

fn link_target_is_foremain(link: &Path) -> bool {
    std::fs::canonicalize(link).is_ok_and(|t| t.file_stem().is_some_and(|s| s == "foremain"))
}

/// The hook files that need writing; `Err` names a file in the way that
/// foremAIn did not write.
fn plan_hook_files(p: &GitPaths, exe: &Path) -> Result<Vec<(PathBuf, String)>, PathBuf> {
    let mut out = Vec::new();
    for name in git_hook::HOOK_NAMES {
        let f = p.hooks_dir.join(name);
        let want = git_hook::hook_file(name, exe);
        match std::fs::read_to_string(&f) {
            Ok(t) if t == want => {}
            Ok(t) if !t.contains(git_hook::HOOK_FILE_MARKER) => return Err(f),
            _ => out.push((f, want)),
        }
    }
    Ok(out)
}

/// Write the shim link and the hook files `git_install` planned.
fn write_git_files(
    p: &GitPaths,
    exe: &Path,
    link_ok: bool,
    hook_writes: &[(PathBuf, String)],
) -> std::io::Result<()> {
    std::fs::create_dir_all(&p.shim_dir)?;
    if !link_ok {
        if p.shim.symlink_metadata().is_ok() {
            std::fs::remove_file(&p.shim)?;
        }
        symlink(exe, &p.shim)?;
    }
    std::fs::create_dir_all(&p.hooks_dir)?;
    for (f, t) in hook_writes {
        std::fs::write(f, t)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(f, std::fs::Permissions::from_mode(0o755))?;
        }
    }
    Ok(())
}

// One linear plan-then-apply sequence; each refusal is spelled out in full.
#[allow(clippy::too_many_lines)]
fn git_install(apply: bool) -> ExitCode {
    let Some(p) = git_paths() else {
        return refuse(
            "install git",
            "no data directory",
            "neither XDG_DATA_HOME nor HOME is set",
            "set HOME, then re-run",
        );
    };
    let exe = match std::env::current_exe().and_then(std::fs::canonicalize) {
        Ok(e) => e,
        Err(e) => {
            return refuse(
                "install git",
                "cannot find this binary's path",
                &e.to_string(),
                "run foremain by its full path",
            );
        }
    };
    let hooks_dir = p.hooks_dir.display().to_string();
    let cur = global_hooks_path();
    if let Some(c) = &cur
        && *c != hooks_dir
    {
        return refuse(
            "install git",
            &format!("the global core.hooksPath is already {c}"),
            "foremAIn never replaces another hook manager's setting",
            "unset it first if that is intended (git config --global --unset core.hooksPath), then re-run; or chain foremAIn from that manager with: foremain git-hook <name> \"$@\"",
        );
    }
    let mut plan: Vec<String> = Vec::new();
    let link_ok = std::fs::read_link(&p.shim).is_ok_and(|t| t == exe);
    if !link_ok {
        if p.shim.symlink_metadata().is_ok() && !link_target_is_foremain(&p.shim) {
            return refuse(
                "install git",
                &format!("{} exists and is not foremAIn's link", p.shim.display()),
                "foremAIn writes only its own files",
                "move that file away, then re-run",
            );
        }
        plan.push(format!("link {} -> {}", p.shim.display(), exe.display()));
    }
    let hook_writes = match plan_hook_files(&p, &exe) {
        Ok(w) => w,
        Err(f) => {
            return refuse(
                "install git",
                &format!("{} exists and is not foremAIn's", f.display()),
                "foremAIn writes only its own files",
                "move that file away, then re-run",
            );
        }
    };
    if !hook_writes.is_empty() {
        plan.push(format!("write {} hook files in {} (each runs: foremain git-hook <name>, then the repo's own hook)", hook_writes.len(), p.hooks_dir.display()));
    }
    if cur.is_none() {
        plan.push(format!("git config --global core.hooksPath {hooks_dir}"));
    }
    let (on_path, first) = shim_on_path_first(&p.shim_dir);
    let path_line = format!("export PATH=\"{}:$PATH\"", p.shim_dir.display());
    if plan.is_empty() {
        println!("foremain adapter install git: nothing to change");
    } else {
        for l in &plan {
            println!("{l}");
        }
        if !apply {
            println!(
                "\ndry run: nothing was changed. To make this change: foremain adapter install git --apply"
            );
        }
    }
    if apply && !plan.is_empty() {
        let res = write_git_files(&p, &exe, link_ok, &hook_writes);
        if let Err(e) = res {
            return refuse(
                "install git",
                "could not write the shim or hook files",
                &e.to_string(),
                "check the data directory's permissions and re-run",
            );
        }
        if cur.is_none() {
            match foremain_git::git(
                ["config", "--global", "core.hooksPath", &hooks_dir],
                None,
                std::time::Duration::from_secs(10),
            ) {
                foremain_git::Outcome::Success(_) => {}
                o => {
                    return refuse(
                        "install git",
                        "could not set the global core.hooksPath",
                        &format!("{o:?}"),
                        "check that your global git config is writable and re-run",
                    );
                }
            }
        }
        println!("done.");
    }
    if !first {
        println!(
            "\nthe git shim is active only where its directory comes first on PATH{}; add this line to your shell profile:\n  {path_line}",
            if on_path {
                " (it is on PATH, but after another git)"
            } else {
                ""
            }
        );
    }
    ExitCode::SUCCESS
}

#[cfg(unix)]
fn symlink(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

#[cfg(not(unix))]
fn symlink(target: &Path, link: &Path) -> std::io::Result<()> {
    std::fs::copy(target, link).map(|_| ())
}

fn git_uninstall(apply: bool) -> ExitCode {
    let Some(p) = git_paths() else {
        return refuse(
            "uninstall git",
            "no data directory",
            "neither XDG_DATA_HOME nor HOME is set",
            "set HOME, then re-run",
        );
    };
    let hooks_dir = p.hooks_dir.display().to_string();
    let mut plan = Vec::new();
    let cur = global_hooks_path();
    let unset = cur.as_deref() == Some(hooks_dir.as_str());
    if unset {
        plan.push("git config --global --unset core.hooksPath".to_owned());
    } else if let Some(c) = &cur {
        println!("core.hooksPath is {c}, not foremAIn's; left alone");
    }
    let ours: Vec<PathBuf> = git_hook::HOOK_NAMES
        .iter()
        .map(|n| p.hooks_dir.join(n))
        .filter(|f| {
            std::fs::read_to_string(f).is_ok_and(|t| t.contains(git_hook::HOOK_FILE_MARKER))
        })
        .collect();
    if !ours.is_empty() {
        plan.push(format!(
            "remove {} hook files from {}",
            ours.len(),
            p.hooks_dir.display()
        ));
    }
    let link = p.shim.symlink_metadata().is_ok() && link_target_is_foremain(&p.shim);
    if link {
        plan.push(format!("remove {}", p.shim.display()));
    }
    if plan.is_empty() {
        println!("foremain adapter uninstall git: nothing to change");
        return ExitCode::SUCCESS;
    }
    for l in &plan {
        println!("{l}");
    }
    if !apply {
        println!(
            "\ndry run: nothing was changed. To make this change: foremain adapter uninstall git --apply"
        );
        return ExitCode::SUCCESS;
    }
    if unset
        && !matches!(
            foremain_git::git(
                ["config", "--global", "--unset", "core.hooksPath"],
                None,
                std::time::Duration::from_secs(10)
            ),
            foremain_git::Outcome::Success(_)
        )
    {
        return refuse(
            "uninstall git",
            "could not unset the global core.hooksPath",
            "git config failed",
            "run: git config --global --unset core.hooksPath",
        );
    }
    for f in &ours {
        let _ = std::fs::remove_file(f);
    }
    let _ = std::fs::remove_dir(&p.hooks_dir);
    if link {
        let _ = std::fs::remove_file(&p.shim);
        let _ = std::fs::remove_dir(&p.shim_dir);
    }
    println!("done. Remove the shim directory from PATH in your shell profile if you added it.");
    ExitCode::SUCCESS
}

fn git_status() -> ExitCode {
    let Some(p) = git_paths() else {
        println!("git: no data directory (HOME unset)");
        return ExitCode::from(1);
    };
    let hooks_dir = p.hooks_dir.display().to_string();
    let cur = global_hooks_path();
    let hooks_ok = cur.as_deref() == Some(hooks_dir.as_str());
    println!(
        "core.hooksPath: {}",
        match &cur {
            Some(c) if hooks_ok => format!("{c} (foremAIn's)"),
            Some(c) => format!("{c} (not foremAIn's)"),
            None => "unset".to_owned(),
        }
    );
    let n = git_hook::HOOK_NAMES
        .iter()
        .filter(|h| {
            std::fs::read_to_string(p.hooks_dir.join(h))
                .is_ok_and(|t| t.contains(git_hook::HOOK_FILE_MARKER))
        })
        .count();
    println!(
        "hook files: {n} of {} in {}",
        git_hook::HOOK_NAMES.len(),
        p.hooks_dir.display()
    );
    let link = link_target_is_foremain(&p.shim);
    let (on_path, first) = shim_on_path_first(&p.shim_dir);
    println!(
        "git shim: {} ({})",
        if link {
            p.shim.display().to_string()
        } else {
            "absent".to_owned()
        },
        if first {
            "first git on PATH"
        } else if on_path {
            "on PATH after another git"
        } else {
            "not on PATH"
        }
    );
    if hooks_ok && n == git_hook::HOOK_NAMES.len() && link && first {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

// ---------------------------------------------------- gemini + antigravity ---

const GEMINI_SETTINGS: &str = ".gemini/settings.json";
const GEMINI_MD: &str = "GEMINI.md";
const ANTIGRAVITY_HOOKS: &str = ".agents/hooks.json";

fn parse_json_or_empty(p: &Path, text: &str) -> Result<Value, String> {
    if text.trim().is_empty() {
        return Ok(serde_json::json!({}));
    }
    parse_hooks(p, text)
}

fn home_dir() -> Result<PathBuf, String> {
    std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| "HOME is not set".to_owned())
}

fn json_after(before: Option<&str>, doc: &Value, install: bool, empty: bool) -> Option<String> {
    let unchanged = before
        .and_then(|b| serde_json::from_str::<Value>(b).ok())
        .is_some_and(|b| b == *doc);
    match before {
        Some(b) if unchanged => Some(b.to_owned()),
        _ if !install && empty => None,
        _ => Some(pretty(doc)),
    }
}

fn managed_md_change(path: PathBuf, harness: &str, install: bool) -> Result<FileChange, String> {
    let before = read_opt(&path)?;
    let text = before.clone().unwrap_or_default();
    let after = if install {
        Some(
            instructions::upsert(&text, &instructions::block(harness))
                .map_err(|e| format!("{}: {e}", path.display()))?,
        )
    } else {
        let r = instructions::remove(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        match &before {
            None => None,
            Some(_) if r.trim().is_empty() => None,
            Some(_) => Some(r),
        }
    };
    Ok(FileChange {
        path,
        before,
        after,
    })
}

fn gemini_changes(root: Option<&Path>, install: bool) -> Result<Vec<FileChange>, String> {
    let settings_path = match root {
        Some(r) => r.join(GEMINI_SETTINGS),
        None => home_dir()?.join(GEMINI_SETTINGS),
    };
    let before = read_opt(&settings_path)?;
    let mut doc = match &before {
        Some(t) => parse_json_or_empty(&settings_path, t)?,
        None => serde_json::json!({}),
    };
    if install {
        foremain_adapters::gemini::merge_ours(&mut doc)
            .map_err(|e| format!("{}: {e}", settings_path.display()))?;
    } else {
        foremain_adapters::gemini::strip_ours(&mut doc);
    }
    let empty = doc.as_object().is_some_and(serde_json::Map::is_empty);
    let after = json_after(before.as_deref(), &doc, install, empty);
    let mut changes = vec![FileChange {
        path: settings_path,
        before,
        after,
    }];
    if let Some(r) = root {
        changes.push(managed_md_change(r.join(GEMINI_MD), "gemini", install)?);
    }
    Ok(changes)
}

fn gemini_status(root: Option<&Path>) -> ExitCode {
    let settings_path = match root {
        Some(r) => r.join(GEMINI_SETTINGS),
        None => match home_dir() {
            Ok(h) => h.join(GEMINI_SETTINGS),
            Err(e) => {
                println!("gemini: {e}");
                return ExitCode::from(1);
            }
        },
    };
    let mut ok = true;
    match read_opt(&settings_path) {
        Ok(Some(t)) => match parse_json_or_empty(&settings_path, &t) {
            Ok(doc) => {
                let (have, lack) = foremain_adapters::gemini::wired_events(&doc);
                println!(
                    "{}: {} of {} events wired{}",
                    settings_path.display(),
                    have.len(),
                    have.len() + lack.len(),
                    if lack.is_empty() {
                        String::new()
                    } else {
                        format!(" (missing: {})", lack.join(", "))
                    }
                );
                ok &= lack.is_empty();
            }
            Err(e) => {
                println!("{e}");
                ok = false;
            }
        },
        Ok(None) => {
            println!("{}: absent", settings_path.display());
            ok = false;
        }
        Err(e) => {
            println!("{e}");
            ok = false;
        }
    }
    if let Some(r) = root {
        let md = r.join(GEMINI_MD);
        let want = instructions::block("gemini");
        let text = read_opt(&md).ok().flatten();
        let line = match text.as_deref().map(instructions::current) {
            Some(Some(b)) if b == want => "managed block current",
            Some(Some(_)) => {
                "managed block out of date (re-run: foremain adapter install gemini --apply)"
            }
            Some(None) => "no managed block",
            None => "absent",
        };
        ok &= line == "managed block current";
        println!("{}: {line}", md.display());
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

/// The text `install` prints about a person's `"enabled": false`.
fn antigravity_disabled_note(d: foremain_adapters::antigravity::Disabled, user: bool) -> String {
    use foremain_adapters::antigravity::Disabled;
    let scope = if user { " --user" } else { "" };
    match d {
        Disabled::No => String::new(),
        Disabled::Kept => format!(
            "\nwarning: foremAIn's hooks in this file are turned off (\"enabled\": false) and stay off: agy runs none of them, so no guard, bus delivery or cold start reaches agy sessions.\nfix: foremain adapter install antigravity{scope} --force-enable --apply"
        ),
        Disabled::Cleared => {
            "\nnote: foremAIn's hooks were turned off (\"enabled\": false); --force-enable turns them back on.".into()
        }
    }
}

fn antigravity_changes(
    root: Option<&Path>,
    install: bool,
    force_enable: bool,
) -> Result<(Vec<FileChange>, String), String> {
    let hooks_path = match root {
        Some(r) => r.join(ANTIGRAVITY_HOOKS),
        None => home_dir()?.join(".gemini/config/hooks.json"),
    };
    let before = read_opt(&hooks_path)?;
    let mut doc = match &before {
        Some(t) => parse_json_or_empty(&hooks_path, t)?,
        None => serde_json::json!({}),
    };
    let mut note = String::new();
    if install {
        let d = foremain_adapters::antigravity::merge_hooks(&mut doc, force_enable)
            .map_err(|e| format!("{}: {e}", hooks_path.display()))?;
        note = antigravity_disabled_note(d, root.is_none());
    } else {
        foremain_adapters::antigravity::strip_hooks(&mut doc);
    }
    let empty = doc.as_object().is_some_and(serde_json::Map::is_empty);
    let after = json_after(before.as_deref(), &doc, install, empty);
    let mut changes = vec![FileChange {
        path: hooks_path,
        before,
        after,
    }];
    if let Some(r) = root {
        changes.push(managed_md_change(
            r.join(AGENTS_MD),
            "antigravity",
            install,
        )?);
    } else {
        let mcp_path = home_dir()?.join(".gemini/config/mcp_config.json");
        let before = read_opt(&mcp_path)?;
        let mut mcp = match &before {
            Some(t) => parse_json_or_empty(&mcp_path, t)?,
            None => serde_json::json!({}),
        };
        if install {
            foremain_adapters::antigravity::merge_mcp(&mut mcp, "foremain")
                .map_err(|e| format!("{}: {e}", mcp_path.display()))?;
        } else {
            foremain_adapters::antigravity::strip_mcp(&mut mcp);
        }
        let empty = mcp.as_object().is_some_and(serde_json::Map::is_empty);
        let after = json_after(before.as_deref(), &mcp, install, empty);
        changes.push(FileChange {
            path: mcp_path,
            before,
            after,
        });
    }
    Ok((changes, note))
}

fn antigravity_status(root: Option<&Path>) -> ExitCode {
    let hooks_path = match root {
        Some(r) => r.join(ANTIGRAVITY_HOOKS),
        None => match home_dir() {
            Ok(h) => h.join(".gemini/config/hooks.json"),
            Err(e) => {
                println!("antigravity: {e}");
                return ExitCode::from(1);
            }
        },
    };
    let mut ok = true;
    match read_opt(&hooks_path) {
        Ok(Some(t)) => match parse_json_or_empty(&hooks_path, &t) {
            Ok(doc) => {
                let (have, lack) = foremain_adapters::antigravity::wired_events(&doc);
                println!(
                    "{}: {} of {} events wired{}",
                    hooks_path.display(),
                    have.len(),
                    have.len() + lack.len(),
                    if lack.is_empty() {
                        String::new()
                    } else {
                        format!(" (missing: {})", lack.join(", "))
                    }
                );
                ok &= lack.is_empty();
                if foremain_adapters::antigravity::enabled(&doc) == Some(false) {
                    let scope = if root.is_none() { " --user" } else { "" };
                    println!(
                        "{}: turned off (\"enabled\": false): agy runs none of foremAIn's hooks\nfix: foremain adapter install antigravity{scope} --force-enable --apply",
                        hooks_path.display()
                    );
                    ok = false;
                }
            }
            Err(e) => {
                println!("{e}");
                ok = false;
            }
        },
        Ok(None) => {
            println!("{}: absent", hooks_path.display());
            ok = false;
        }
        Err(e) => {
            println!("{e}");
            ok = false;
        }
    }
    if let Some(r) = root {
        let md = r.join(AGENTS_MD);
        let want = instructions::block("antigravity");
        let text = read_opt(&md).ok().flatten();
        let line = match text.as_deref().map(instructions::current) {
            Some(Some(b)) if b == want => "managed block current",
            Some(Some(_)) => {
                "managed block out of date (re-run: foremain adapter install antigravity --apply)"
            }
            Some(None) => "no managed block",
            None => "absent",
        };
        ok &= line == "managed block current";
        println!("{}: {line}", md.display());
    } else if let Ok(h) = home_dir() {
        let mcp_path = h.join(".gemini/config/mcp_config.json");
        let wired = read_opt(&mcp_path)
            .ok()
            .flatten()
            .and_then(|t| parse_json_or_empty(&mcp_path, &t).ok())
            .is_some_and(|d| foremain_adapters::antigravity::mcp_wired(&d));
        println!(
            "{}: {}",
            mcp_path.display(),
            if wired {
                "foremain-bus MCP server wired"
            } else {
                "foremain-bus MCP server absent"
            }
        );
        ok &= wired;
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

// --------------------------------------------------------------- doctor ---

/// Whether a hooks document at `path` has at least one of foremAIn's events
/// wired, read with the same parser and event list `adapter status` uses.
fn hooks_wired(path: &Path, wired: fn(&Value) -> (Vec<&'static str>, Vec<&'static str>)) -> bool {
    read_opt(path)
        .ok()
        .flatten()
        .and_then(|t| parse_json_or_empty(path, &t).ok())
        .is_some_and(|d| !wired(&d).0.is_empty())
}

/// Whether a Claude Code `settings.json` enables the foremain plugin.
fn claude_plugin_enabled(path: &Path) -> bool {
    read_opt(path)
        .ok()
        .flatten()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|d| d.get("enabledPlugins").cloned())
        .and_then(|p| p.as_object().cloned())
        .is_some_and(|m| {
            m.iter()
                .any(|(k, v)| k.split('@').next() == Some("foremain") && v == &Value::Bool(true))
        })
}

/// The harnesses wired to foremAIn at user level, or in the repository at
/// `root`: any of foremAIn's hooks present in the files `adapter status`
/// reads, the pi extension, the Hermes profile's managed entries, or the
/// Claude Code plugin enabled. For `foremain doctor`.
pub(crate) fn wired_harnesses(root: Option<&Path>) -> Vec<&'static str> {
    use foremain_adapters::{antigravity, codex, gemini, hermes, pi};
    let home = home_dir().ok();
    let mut out = Vec::new();
    let claude_dir = std::env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|h| h.join(".claude")));
    let mut claude = claude_dir
        .map(|d| d.join("settings.json"))
        .into_iter()
        .collect::<Vec<_>>();
    if let Some(r) = root {
        claude.push(r.join(".claude/settings.json"));
    }
    if claude.iter().any(|p| claude_plugin_enabled(p)) {
        out.push("claude-code");
    }
    let mut codex_files: Vec<PathBuf> = codex_hooks_path(None).ok().into_iter().collect();
    codex_files.extend(root.map(|r| r.join(CODEX_HOOKS)));
    if codex_files
        .iter()
        .any(|p| hooks_wired(p, codex::wired_events))
    {
        out.push("codex");
    }
    let mut gemini_files: Vec<PathBuf> = home.iter().map(|h| h.join(GEMINI_SETTINGS)).collect();
    gemini_files.extend(root.map(|r| r.join(GEMINI_SETTINGS)));
    if gemini_files
        .iter()
        .any(|p| hooks_wired(p, gemini::wired_events))
    {
        out.push("gemini");
    }
    let mut agy_files: Vec<PathBuf> = home
        .iter()
        .map(|h| h.join(".gemini/config/hooks.json"))
        .collect();
    agy_files.extend(root.map(|r| r.join(ANTIGRAVITY_HOOKS)));
    if agy_files
        .iter()
        .any(|p| hooks_wired(p, antigravity::wired_events))
    {
        out.push("antigravity");
    }
    if pi_agent_dir().is_some_and(|d| {
        read_opt(&d.join(pi::EXTENSION_FILE))
            .ok()
            .flatten()
            .is_some_and(|t| pi::is_ours(&t))
    }) {
        out.push("pi");
    }
    let profile = hermes::profile_dir(
        std::env::var("HERMES_HOME").ok().as_deref(),
        std::env::var("HOME").ok().as_deref(),
    );
    if profile.is_some_and(|p| {
        read_opt(&Path::new(&p).join("config.yaml"))
            .ok()
            .flatten()
            .is_some_and(|t| t.contains(hermes::TAG))
    }) {
        out.push("hermes");
    }
    out
}

// ------------------------------------------------------------- dispatch ---

fn run_gemini_like(
    harness: &str,
    verb: &str,
    vm: &ArgMatches,
    apply: bool,
    user: bool,
) -> ExitCode {
    let root = if user {
        None
    } else {
        match repo_root(vm) {
            Ok(r) => Some(r),
            Err(e) => {
                let why = if harness == "gemini" {
                    "Gemini CLI project hooks and GEMINI.md live at a repository's root"
                } else {
                    "Antigravity project hooks and AGENTS.md live at a repository's root"
                };
                return refuse(
                    verb,
                    &e,
                    why,
                    "run inside the repository, pass --repo <dir>, or pass --user",
                );
            }
        }
    };
    if verb == "status" {
        return if harness == "gemini" {
            gemini_status(root.as_deref())
        } else {
            antigravity_status(root.as_deref())
        };
    }
    let install = verb == "install";
    let force_enable = vm
        .try_get_one::<bool>("force-enable")
        .ok()
        .flatten()
        .copied()
        .unwrap_or(false);
    let res = if harness == "gemini" {
        gemini_changes(root.as_deref(), install).map(|ch| (ch, String::new()))
    } else {
        antigravity_changes(root.as_deref(), install, force_enable)
    };
    match res {
        Ok((ch, note)) => {
            // Said on every install, dry run or not, changed or not, so a
            // person whose hooks are off hears it each time.
            if !note.is_empty() {
                println!("{}", note.trim_start());
            }
            run_changes(verb, harness, &ch, apply, "")
        }
        Err(e) => refuse(
            verb,
            &e,
            "foremAIn changes only files it can parse, and never replaces one",
            "fix or move the file, then re-run",
        ),
    }
}

/// Run `foremain adapter <verb> <harness>`: the harness's wiring, then, for
/// harnesses that read a user skills directory, the skills
/// ([`crate::skills_install`]).
pub fn run(m: &ArgMatches) -> ExitCode {
    let code = run_wiring(m);
    let Some((verb, vm)) = m.subcommand() else {
        return code;
    };
    let harness = vm.get_one::<String>("harness").map_or("", String::as_str);
    if crate::skills_install::target(harness, Path::new("/")).is_none()
        || (verb != "status" && code != ExitCode::SUCCESS)
    {
        return code;
    }
    let apply = vm
        .try_get_one::<bool>("apply")
        .ok()
        .flatten()
        .copied()
        .unwrap_or(false);
    let skills = crate::skills_install::run(harness, verb, apply);
    if harness == "t3code" && verb == "uninstall" && apply && skills == ExitCode::SUCCESS {
        t3::remove_empty_dirs();
    }
    if code == ExitCode::SUCCESS {
        skills
    } else {
        code
    }
}

fn run_wiring(m: &ArgMatches) -> ExitCode {
    let Some((verb, vm)) = m.subcommand() else {
        return ExitCode::from(2);
    };
    let harness = vm.get_one::<String>("harness").map_or("", String::as_str);
    let apply = vm
        .try_get_one::<bool>("apply")
        .ok()
        .flatten()
        .copied()
        .unwrap_or(false);
    let user = vm
        .try_get_one::<bool>("user")
        .ok()
        .flatten()
        .copied()
        .unwrap_or(false);
    match harness {
        "claude-code" => {
            println!(
                "claude-code: foremAIn is a Claude Code plugin rooted at the repository (.claude-plugin/, hooks in adapters/claude-code/plugin/hooks/, skills in skills/); enable it with Claude Code's /plugin command. `adapter {verb}` writes nothing for it."
            );
            ExitCode::SUCCESS
        }
        "git" => match verb {
            "install" => git_install(apply),
            "uninstall" => git_uninstall(apply),
            _ => git_status(),
        },
        "pi" => pi_run(verb, vm, apply),
        "t3code" => t3::run(verb, vm, apply),
        "hermes" => hermes_run(verb, vm, apply),
        "gemini" | "antigravity" => run_gemini_like(harness, verb, vm, apply, user),
        "codex" => {
            let root = if user {
                None
            } else {
                match repo_root(vm) {
                    Ok(r) => Some(r),
                    Err(e) => {
                        return refuse(
                            verb,
                            &e,
                            "Codex project hooks and AGENTS.md live at a repository's root",
                            "run inside the repository, pass --repo <dir>, or pass --user for ~/.codex/hooks.json",
                        );
                    }
                }
            };
            if verb == "status" {
                return codex_status(root.as_deref());
            }
            let install = verb == "install";
            let note = format!("\n{CODEX_TRUST_NOTE}");
            match codex_changes(root.as_deref(), install) {
                Ok(ch) => run_changes(verb, "codex", &ch, apply, if install { &note } else { "" }),
                Err(e) => refuse(
                    verb,
                    &e,
                    "foremAIn changes only files it can parse, and never replaces one",
                    "fix or move the file, then re-run",
                ),
            }
        }
        _ => ExitCode::from(2),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_marks_changes() {
        let d = diff("a\nb\nc\n", "a\nx\nc\n");
        assert_eq!(d, "  a\n- b\n+ x\n  c\n");
        let long: String = (0..20).map(|i: u32| i.to_string() + "\n").collect();
        let d = diff(&long, &format!("{long}z\n"));
        assert!(d.contains("unchanged lines"));
        assert!(d.ends_with("+ z\n"));
    }
}
