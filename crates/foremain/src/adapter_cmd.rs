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

use foremain_adapters::HarnessExt as _;
use foremain_adapters::{
    FileChange, FileState, FileWiring, Harness, Place, Scope, Status, Step, WiredFile, Wiring, spec,
};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Arg, ArgAction, ArgMatches, Command};
use serde_json::Value;

use crate::git_hook;
use crate::hook::facts;
use crate::instructions;
use crate::shim;

mod doctor;
mod git;
mod managed_md;
mod t3;
#[allow(clippy::wildcard_imports, unused_imports)]
pub(crate) use self::{doctor::*, git::*, managed_md::*};

/// The adapters `adapter` takes besides the harnesses: the git fallback and
/// the T3 Code host.
const OTHER_ADAPTERS: [&str; 2] = ["git", "t3code"];

const ADAPTER_NAMES: [&str; Harness::ALL.len() + OTHER_ADAPTERS.len()] = {
    let mut names = [""; Harness::ALL.len() + OTHER_ADAPTERS.len()];
    let mut i = 0;
    while i < Harness::ALL.len() {
        names[i] = Harness::ALL[i].name();
        i += 1;
    }
    let mut j = 0;
    while j < OTHER_ADAPTERS.len() {
        names[i + j] = OTHER_ADAPTERS[j];
        j += 1;
    }
    names
};

/// The harnesses `adapter` takes: every built harness, then git and T3 Code.
pub const ADAPTERS: &[&str] = &ADAPTER_NAMES;

/// The adapters as help lists them: `a, b or c`.
fn adapters_help() -> String {
    let last = ADAPTERS.len() - 1;
    format!("{} or {}", ADAPTERS[..last].join(", "), ADAPTERS[last])
}

fn verb(name: &'static str, about: &'static str, apply: bool) -> Command {
    let mut c = Command::new(name)
        .about(about)
        .arg(
            Arg::new("harness")
                .required(true)
                .value_name("HARNESS")
                .value_parser(clap::builder::PossibleValuesParser::new(ADAPTERS))
                .help(adapters_help()),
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

fn refuse(err: &mut dyn std::io::Write, cmd: &str, what: &str, why: &str, fix: &str) -> u8 {
    let r =
        foremain_core::refusal::Refusal::new(foremain_core::refusal::Code::Other, what, why, fix);
    crate::say!(err, "{}", r.render(&format!("adapter {cmd}")));
    r.exit().code()
}

/// The text of the file at `p`; `None` when it does not exist.
fn read_opt(p: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(p) {
        Ok(t) => Ok(Some(t)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot read {}: {e}", p.display())),
    }
}

/// The file at `path` as read.
fn read_state(path: PathBuf) -> Result<FileState, String> {
    let text = read_opt(&path)?;
    Ok(FileState { path, text })
}

/// The file at `path` as read; one that cannot be read counts as absent.
fn read_or_absent(path: PathBuf) -> FileState {
    let text = read_opt(&path).ok().flatten();
    FileState { path, text }
}

/// `HOME`, or why it is missing.
fn home_dir(ctx: &crate::repo::Ctx) -> Result<PathBuf, String> {
    ctx.vars
        .get("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| "HOME is not set".to_owned())
}

/// Print `status`'s lines; true when it is ok.
fn say_status(status: &Status, io: &mut crate::repo::Io<'_>) -> bool {
    for line in &status.lines {
        crate::say!(io.out, "{line}");
    }
    status.ok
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

fn show(c: &FileChange, io: &mut crate::repo::Io<'_>) {
    match (&c.before, &c.after) {
        (None, Some(a)) => {
            crate::say!(io.out, "create {}:", c.path.display());
            let _ = write!(io.out, "{}", diff("", a));
        }
        (Some(_), None) => crate::say!(io.out, "remove {}", c.path.display()),
        (Some(b), Some(a)) => {
            crate::say!(io.out, "change {}:", c.path.display());
            let _ = write!(io.out, "{}", diff(b, a));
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

/// Print the changes that change something, then, with `apply`, make them
/// in order, keeping each previous file; `after_note` follows `done.`.
fn run_changes(
    cmd: &str,
    harness: &str,
    changes: &[FileChange],
    apply: bool,
    after_note: &str,
    io: &mut crate::repo::Io<'_>,
) -> u8 {
    let todo: Vec<&FileChange> = changes.iter().filter(|c| c.changed()).collect();
    if todo.is_empty() {
        crate::say!(
            io.out,
            "foremain adapter {cmd} {harness}: nothing to change"
        );
        return 0;
    }
    for c in &todo {
        show(c, io);
    }
    if !apply {
        crate::say!(
            io.out,
            "\ndry run: nothing was changed. To make this change: foremain adapter {cmd} {harness} --apply"
        );
        return 0;
    }
    for c in &todo {
        match apply_change(c) {
            Ok(Some(kept)) => crate::say!(
                io.out,
                "previous {} kept at {}",
                c.path.display(),
                kept.display()
            ),
            Ok(None) => {}
            Err(e) => {
                return refuse(
                    io.err,
                    cmd,
                    &format!("could not write {}", c.path.display()),
                    &e.to_string(),
                    "check the file's permissions and that the state directory is writable, then re-run",
                );
            }
        }
    }
    crate::say!(io.out, "done.{after_note}");
    0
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

// ------------------------------------------------------------- dispatch ---

/// Whether the flag `name` is given; false for a verb without it.
fn flag(vm: &ArgMatches, name: &str) -> bool {
    vm.try_get_one::<bool>(name)
        .ok()
        .flatten()
        .copied()
        .unwrap_or(false)
}

/// A wiring's files in one scope, each with its path, in order.
type Placed = Vec<(&'static WiredFile, PathBuf)>;

/// `wiring`'s files in the place's scope; the error is the first path's.
fn placed(wiring: &FileWiring, place: &Place<'_>) -> Result<Placed, String> {
    wiring
        .files_in(place.scope)
        .map(|f| (f.path)(place).map(|p| (f, p)))
        .collect()
}

/// True in project scope with no repository: the wiring goes ahead without
/// its instruction file.
fn no_repository(place: &Place<'_>) -> bool {
    place.scope == Scope::Project && place.root.is_none()
}

/// What a step makes of the wired files: their changes, then the managed
/// block's in a repository; the notes install prints first; the files as
/// read.
struct Planned {
    changes: Vec<FileChange>,
    notes: String,
    read: Vec<FileState>,
}

/// The changes a step makes to `files`, read in order, then to the managed
/// block in a repository.
fn file_changes(
    harness: &str,
    wiring: &FileWiring,
    files: Placed,
    place: &Place<'_>,
    step: Step,
) -> Result<Planned, String> {
    let mut planned = Planned {
        changes: Vec::new(),
        notes: String::new(),
        read: Vec::new(),
    };
    for (f, path) in files {
        let file = read_state(path)?;
        let (change, note) = (f.change)(&file, step, place)?;
        planned.changes.push(change);
        planned.notes.push_str(&note);
        planned.read.push(file);
    }
    if let (Some(root), Some(name)) = (place.root, wiring.instructions) {
        planned
            .changes
            .push(managed_change(root.join(name), harness, step.install)?);
    }
    Ok(planned)
}

/// `adapter status` for `files`: each file's lines, the managed block in a
/// repository (or the line said without one), then the wiring's closing
/// line.
fn file_status_all(
    harness: &str,
    wiring: &FileWiring,
    files: Placed,
    place: &Place<'_>,
    io: &mut crate::repo::Io<'_>,
) -> u8 {
    let mut ok = true;
    let mut read = Vec::new();
    for (f, path) in files {
        let file = if f.unreadable_is_absent {
            Ok(read_or_absent(path.clone()))
        } else {
            read_state(path.clone())
        };
        let status = match &file {
            Ok(file) => (f.status)(file, place),
            Err(e) => Status {
                lines: vec![e.clone()],
                ok: false,
            },
        };
        ok &= say_status(&status, io);
        read.push(file.unwrap_or(FileState { path, text: None }));
    }
    if let (Some(root), Some(name)) = (place.root, wiring.instructions) {
        ok &= managed_status(&root.join(name), harness, io);
    } else if let Some(without) = wiring.without_repository.filter(|_| no_repository(place)) {
        crate::say!(io.out, "{}", without.status);
    }
    if let Some(note) = wiring.status_note {
        crate::say!(io.out, "{}", note(&read, place));
    }
    u8::from(!ok)
}

/// The repository's root for project scope: `None` with `--user`, or when
/// the wiring goes ahead without one and `--repo` is not given; the error
/// is the refusal's exit code.
fn wired_root(
    wiring: &FileWiring,
    verb: &str,
    vm: &ArgMatches,
    user: bool,
    io: &mut crate::repo::Io<'_>,
) -> Result<Option<PathBuf>, u8> {
    if user {
        return Ok(None);
    }
    match repo_root(vm) {
        Ok(r) => Ok(Some(r)),
        Err(_) if wiring.without_repository.is_some() && vm.get_one::<String>("repo").is_none() => {
            Ok(None)
        }
        Err(e) => Err(refuse(
            io.err,
            verb,
            &e,
            wiring.needs_repository,
            wiring.needs_repository_fix,
        )),
    }
}

/// The bus the repository at `root` declares.
fn declared_bus(ctx: &crate::repo::Ctx, root: &Path) -> Option<String> {
    let env = foremain_bus::env::Env::from_ctx(&ctx.sys());
    foremain_bus::location::resolve_bus(&env, root, None)
        .ok()
        .filter(|(_, src)| src.declared())
        .map(|(name, _)| name)
}

/// `adapter <verb> <harness>` for a harness wired through config files: the
/// repository's root (or `--user`), then the files' status or changes.
fn run_files(
    harness: &str,
    wiring: &FileWiring,
    verb: &str,
    vm: &ArgMatches,
    ctx: &crate::repo::Ctx,
    io: &mut crate::repo::Io<'_>,
) -> u8 {
    let user = flag(vm, "user");
    let scope = if user { Scope::User } else { Scope::Project };
    if !wiring.scopes().contains(&scope) {
        return refuse(
            io.err,
            verb,
            &format!("{harness} has no {} wiring", scope.name()),
            "its adapter wires other files",
            if user {
                "leave out --user"
            } else {
                "pass --user"
            },
        );
    }
    let root = match wired_root(wiring, verb, vm, user, io) {
        Ok(r) => r,
        Err(code) => return code,
    };
    let home = home_dir(ctx).ok();
    let env = |k: &str| ctx.var(k);
    let arg = |k: &str| vm.try_get_one::<String>(k).ok().flatten().cloned();
    let declared = std::cell::OnceCell::new();
    let bus = || {
        declared
            .get_or_init(|| root.as_deref().and_then(|r| declared_bus(ctx, r)))
            .clone()
    };
    let canonical = |p: &Path| std::fs::canonicalize(p).ok();
    let place = Place {
        scope,
        root: root.as_deref(),
        home: home.as_deref(),
        env: &env,
        arg: &arg,
        declared_bus: &bus,
        canonical: &canonical,
        is_file: &Path::is_file,
    };
    let files = match placed(wiring, &place) {
        Ok(files) => files,
        Err(e) => {
            return match (wiring.unplaced, verb) {
                (Some(r), _) => refuse(io.err, verb, &e, r.why, r.fix),
                (None, "status") => {
                    crate::say!(io.out, "{harness}: {e}");
                    1
                }
                (None, _) => refuse(io.err, verb, &e, wiring.refused.why, wiring.refused.fix),
            };
        }
    };
    if verb == "status" {
        return file_status_all(harness, wiring, files, &place, io);
    }
    let step = Step {
        install: verb == "install",
        force_enable: flag(vm, "force-enable"),
        scope,
    };
    match file_changes(harness, wiring, files, &place, step) {
        Ok(planned) => {
            if let Some(without) = wiring.without_repository.filter(|_| no_repository(&place)) {
                crate::say!(io.out, "{}", without.change);
            }
            // Said on every install, dry run or not, changed or not, so a
            // person whose hooks are off hears it each time.
            if !planned.notes.is_empty() {
                crate::say!(io.out, "{}", planned.notes.trim_start());
            }
            let after = match wiring.installed_note {
                Some(note) if step.install => note(&planned.read, &place),
                _ => String::new(),
            };
            let apply = flag(vm, "apply");
            run_changes(verb, harness, &planned.changes, apply, &after, io)
        }
        Err(e) => refuse(io.err, verb, &e, wiring.refused.why, wiring.refused.fix),
    }
}

/// Run `foremain adapter <verb> <harness>`: the harness's wiring, then, for
/// harnesses that read a user skills directory, the skills
/// ([`crate::skills_install`]).
pub fn run(m: &ArgMatches, ctx: &crate::repo::Ctx, io: &mut crate::repo::Io<'_>) -> u8 {
    let code = run_wiring(m, ctx, io);
    let Some((verb, vm)) = m.subcommand() else {
        return code;
    };
    let harness = vm.get_one::<String>("harness").map_or("", String::as_str);
    if crate::skills_install::target(harness, Path::new("/")).is_none()
        || (verb != "status" && code != 0)
    {
        return code;
    }
    let apply = flag(vm, "apply");
    // skills_install prints to standard output itself and exits 0 or 1.
    let skills = u8::from(crate::skills_install::run(harness, verb, apply) != ExitCode::SUCCESS);
    if harness == "t3code" && verb == "uninstall" && apply && skills == 0 {
        t3::remove_empty_dirs(ctx);
    }
    if code == 0 { skills } else { code }
}

/// The wiring step of `adapter <verb> <harness>`: git and T3 Code by name;
/// every harness as its spec says.
fn run_wiring(m: &ArgMatches, ctx: &crate::repo::Ctx, io: &mut crate::repo::Io<'_>) -> u8 {
    let Some((verb, vm)) = m.subcommand() else {
        return 2;
    };
    let harness = vm.get_one::<String>("harness").map_or("", String::as_str);
    let apply = flag(vm, "apply");
    match harness {
        "git" => match verb {
            "install" => git_install(apply, io),
            "uninstall" => git_uninstall(apply, io),
            _ => git_status(io),
        },
        "t3code" => t3::run(verb, vm, apply, ctx, io),
        _ => match Harness::parse(harness).map(|h| spec(h).wiring) {
            Some(Wiring::Plugin(note)) => {
                crate::say!(io.out, "{}", note(verb));
                0
            }
            Some(Wiring::Files(wiring)) => run_files(harness, &wiring, verb, vm, ctx, io),
            None => 2,
        },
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
