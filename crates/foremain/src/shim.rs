//! The `git` shim (design 4.4): the `foremain` binary reached as `git`
//! through a symlink in `${XDG_DATA_HOME}/foremain/shim/`, placed first on
//! `PATH`. Every `git` call by any agent or person passes the
//! destructive-git guard on its argv, then runs the real `git` found later on
//! `PATH`.
//!
//! The shim never calls itself: the real git is the first `git` on `PATH`
//! that is neither in the shim directory nor this binary, and every git call
//! the shim makes for its own facts goes to that real git by full path.
//! When no real git is found it says so and exits 127, the shell's code for
//! a missing command.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use foremain_core::guard::{self, GuardContext, GuardId, RepoFacts};

use crate::hook::{facts, state};

/// Exit code of a refused git command.
pub const EXIT_REFUSED: u8 = 1;

fn canonical(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// `${XDG_DATA_HOME:-$HOME/.local/share}/foremain`.
pub fn data_dir(xdg_data: Option<&str>, home: Option<&str>) -> Option<PathBuf> {
    match (xdg_data.filter(|s| s.starts_with('/')), home) {
        (Some(x), _) => Some(Path::new(x).join("foremain")),
        (None, Some(h)) if !h.is_empty() => Some(Path::new(h).join(".local/share/foremain")),
        _ => None,
    }
}

/// The shim directory for the process's environment.
pub fn shim_dir() -> Option<PathBuf> {
    data_dir(
        std::env::var("XDG_DATA_HOME").ok().as_deref(),
        std::env::var("HOME").ok().as_deref(),
    )
    .map(|d| d.join("shim"))
}

fn is_executable(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        p.is_file()
    }
}

/// The real `git`: the first executable `git` on `path` that is not in
/// `shim_dir` and does not resolve to `self_exe` (or to any binary named
/// `foremain`).
pub fn find_real_git(
    path: &OsStr,
    self_exe: Option<&Path>,
    shim_dir: Option<&Path>,
) -> Option<PathBuf> {
    let me = self_exe.map(canonical);
    let shim = shim_dir.map(canonical);
    let name = if cfg!(windows) { "git.exe" } else { "git" };
    std::env::split_paths(path).find_map(|dir| {
        if dir.as_os_str().is_empty() {
            return None;
        }
        if shim.as_ref().is_some_and(|s| canonical(&dir) == *s) {
            return None;
        }
        let cand = dir.join(name);
        if !is_executable(&cand) {
            return None;
        }
        let target = canonical(&cand);
        let is_me = me.as_ref().is_some_and(|m| *m == target)
            || target.file_stem().is_some_and(|s| s == "foremain");
        (!is_me).then_some(cand)
    })
}

/// The decision for one argv (`args` without the program name): `Some`
/// with the refusal text when the destructive-git guard refuses.
pub fn decide(
    args: &[OsString],
    cwd: &Path,
    real_git: &Path,
    env: &[(String, String)],
) -> Option<guard::Refusal> {
    if guard::overrides_in(env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .contains(&GuardId::DestructiveGit)
    {
        return None;
    }
    // An argv that is not text cannot be one of the refused shapes, which
    // are all plain words.
    let words: Vec<&str> = args.iter().map(|a| a.to_str()).collect::<Option<_>>()?;
    let mut line = String::from("git");
    for w in &words {
        line.push(' ');
        line.push_str(&foremain_adapters::codex::shell_quote(w));
    }
    let parsed = foremain_shell::parse(&line);
    let cwd_s = cwd.display().to_string();
    let mut ctx = GuardContext::new(&cwd_s);
    ctx.home = env
        .iter()
        .find(|(k, _)| k == "HOME")
        .map(|(_, v)| v.clone());
    // Only `stash` depends on the repo (refused in marker repos alone), so
    // the repo is looked up only then.
    if words.contains(&"stash") {
        let git = real_git.display().to_string();
        ctx.repo = facts::tree_of_with(&git, cwd).map(|tree| {
            let marker = facts::find_marker(&[&tree.toplevel, &tree.main]);
            RepoFacts {
                master_root: tree.main.display().to_string(),
                marker: marker.is_some(),
                master_readonly: marker.as_ref().is_none_or(|(_, _, k)| k.master_readonly),
                worktrees_dir: marker.as_ref().map_or_else(
                    || ".claude/worktrees".to_owned(),
                    |(_, _, k)| k.worktrees_dir.clone(),
                ),
            }
        });
    }
    guard::check_destructive_git(&parsed, &ctx)
}

fn audit(env: &[(String, String)], r: &guard::Refusal) {
    let get = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    let Some(dir) = state::state_dir(get("XDG_STATE_HOME"), get("HOME")) else {
        return;
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0));
    let line = serde_json::json!({
        "schema_version": 1,
        "at": foremain_core::session::rfc3339(now),
        "kind": "guard.refusal",
        "harness": get("FOREMAIN_HARNESS").unwrap_or("shell"),
        "session_id": get("FOREMAIN_SESSION_ID"),
        "via": "git-shim",
        "guard": r.guard.id(),
        "what": r.what,
    });
    let _ = state::append_capped(&dir.join("audit.jsonl"), &line.to_string());
}

/// Run as `git`: guard, then hand over to the real git.
pub fn run(args: &[OsString]) -> ExitCode {
    let env: Vec<(String, String)> = std::env::vars().collect();
    let path = std::env::var_os("PATH").unwrap_or_default();
    let me = std::env::current_exe().ok();
    let Some(real) = find_real_git(&path, me.as_deref(), shim_dir().as_deref()) else {
        eprintln!(
            "foremain git shim: no real git found on PATH after the shim\n\
why: the shim runs the destructive-git guard and then the first other `git` on PATH; there is none\n\
fix: install git and put its directory on PATH after the shim directory, then run: foremain doctor"
        );
        return ExitCode::from(127);
    };
    let rest = args.get(1..).unwrap_or_default();
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    if let Some(r) = decide(rest, &cwd, &real, &env) {
        eprintln!(
            "{}\n(refused by the foremAIn git shim; the real git was not run)",
            r.text
        );
        audit(&env, &r);
        return ExitCode::from(EXIT_REFUSED);
    }
    exec(&real, args.first().map(OsString::as_os_str), rest)
}

#[cfg(unix)]
fn exec(real: &Path, argv0: Option<&OsStr>, rest: &[OsString]) -> ExitCode {
    use std::os::unix::process::CommandExt;
    let mut c = std::process::Command::new(real);
    if let Some(a) = argv0 {
        c.arg0(a);
    }
    let err = c.args(rest).exec();
    eprintln!(
        "foremain git shim: could not run {}: {err}\nfix: check that file is an executable git, then run: foremain doctor",
        real.display()
    );
    ExitCode::from(126)
}

#[cfg(not(unix))]
fn exec(real: &Path, _argv0: Option<&OsStr>, rest: &[OsString]) -> ExitCode {
    match std::process::Command::new(real).args(rest).status() {
        Ok(s) => ExitCode::from(u8::try_from(s.code().unwrap_or(1)).unwrap_or(1)),
        Err(e) => {
            eprintln!("foremain git shim: could not run {}: {e}", real.display());
            ExitCode::from(126)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn exe(p: &Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(p, body).unwrap();
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn real_git_skips_the_shim_dir_and_itself() {
        let t = tempfile::tempdir().unwrap();
        let root = canonical(t.path());
        let (shim, me_dir, a, b) = (
            root.join("shim"),
            root.join("bin"),
            root.join("a"),
            root.join("b"),
        );
        for d in [&shim, &me_dir, &a, &b] {
            std::fs::create_dir_all(d).unwrap();
        }
        let me = me_dir.join("foremain");
        exe(&me, "#!/bin/sh\n");
        std::os::unix::fs::symlink(&me, shim.join("git")).unwrap();
        // A second link to this binary elsewhere on PATH is skipped too.
        std::os::unix::fs::symlink(&me, a.join("git")).unwrap();
        exe(&b.join("git"), "#!/bin/sh\n");
        let path = std::env::join_paths([&shim, &a, &b]).unwrap();
        assert_eq!(
            find_real_git(&path, Some(&me), Some(&shim)),
            Some(b.join("git"))
        );
        let path = std::env::join_paths([&shim, &a]).unwrap();
        assert_eq!(find_real_git(&path, Some(&me), Some(&shim)), None);
        // A non-executable file is not a git.
        std::fs::write(a.join("git2"), "").unwrap();
    }

    #[test]
    fn data_dir_prefers_absolute_xdg() {
        assert_eq!(
            data_dir(Some("/x"), Some("/h")),
            Some(PathBuf::from("/x/foremain"))
        );
        assert_eq!(
            data_dir(Some("rel"), Some("/h")),
            Some(PathBuf::from("/h/.local/share/foremain"))
        );
        assert_eq!(data_dir(None, None), None);
    }
}
