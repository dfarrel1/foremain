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
//! | `claude-code` | Nothing: it is the plugin; this prints how to enable it |

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Arg, ArgAction, ArgMatches, Command};
use serde_json::Value;

use crate::git_hook;
use crate::hook::facts;
use crate::instructions;
use crate::shim;

/// The harnesses `adapter` takes.
pub const ADAPTERS: &[&str] = &["claude-code", "codex", "git"];

fn verb(name: &'static str, about: &'static str, apply: bool) -> Command {
    let mut c = Command::new(name)
        .about(about)
        .arg(
            Arg::new("harness")
                .required(true)
                .value_name("HARNESS")
                .value_parser(clap::builder::PossibleValuesParser::new(ADAPTERS))
                .help("claude-code, codex or git"),
        )
        .arg(
            Arg::new("repo")
                .long("repo")
                .value_name("DIR")
                .help("The repository for project-level files (default: the current directory's)"),
        );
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
    let dir = crate::hook::state::state_dir(
        std::env::var("XDG_STATE_HOME").ok().as_deref(),
        std::env::var("HOME").ok().as_deref(),
    )?;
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
        crate::hook::state::write_atomic(&p, b.as_bytes())?;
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

fn codex_changes(root: &Path, install: bool) -> Result<Vec<FileChange>, String> {
    let hooks_path = root.join(CODEX_HOOKS);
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
    let agents = root.join(AGENTS_MD);
    let before = read_opt(&agents)?;
    let text = before.clone().unwrap_or_default();
    let after = if install {
        Some(
            instructions::upsert(&text, &instructions::block("codex"))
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
    changes.push(FileChange {
        path: agents,
        before,
        after,
    });
    Ok(changes)
}

fn codex_status(root: &Path) -> ExitCode {
    let hooks_path = root.join(CODEX_HOOKS);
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
    let agents = root.join(AGENTS_MD);
    let want = instructions::block("codex");
    let text = read_opt(&agents).ok().flatten();
    let line = match text.as_deref().map(instructions::current) {
        Some(Some(b)) if b == want => "managed block current",
        Some(Some(_)) => {
            "managed block out of date (re-run: foremain adapter install codex --apply)"
        }
        Some(None) => "no managed block",
        None => "absent",
    };
    ok &= line == "managed block current";
    println!("{}: {line}", agents.display());
    println!(
        "codex: hook format targeted: Codex {}; project hooks run only after you trust them in Codex (/hooks)",
        foremain_adapters::codex::TARGET_VERSION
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

// ------------------------------------------------------------- dispatch ---

/// Run `foremain adapter <verb> <harness>`.
pub fn run(m: &ArgMatches) -> ExitCode {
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
    match harness {
        "claude-code" => {
            println!(
                "claude-code: foremAIn is a Claude Code plugin (adapters/claude-code/plugin); enable it with Claude Code's /plugin command. `adapter {verb}` writes nothing for it."
            );
            ExitCode::SUCCESS
        }
        "git" => match verb {
            "install" => git_install(apply),
            "uninstall" => git_uninstall(apply),
            _ => git_status(),
        },
        "codex" => {
            let root = match repo_root(vm) {
                Ok(r) => r,
                Err(e) => {
                    return refuse(
                        verb,
                        &e,
                        "Codex project hooks and AGENTS.md live at a repository's root",
                        "run inside the repository, or pass --repo <dir>",
                    );
                }
            };
            if verb == "status" {
                return codex_status(&root);
            }
            let install = verb == "install";
            match codex_changes(&root, install) {
                Ok(ch) => run_changes(
                    verb,
                    "codex",
                    &ch,
                    apply,
                    if install {
                        "\nCodex runs project hooks only after you trust them: open codex in this repo and approve them with /hooks."
                    } else {
                        ""
                    },
                ),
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
