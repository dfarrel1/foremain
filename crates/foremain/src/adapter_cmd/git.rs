//! `foremain adapter`: The git fallback: the `git` shim and the repository's git hooks.

use super::{FileChange, FileState, Path, PathBuf, Status, git_hook, refuse, say_status, shim};

/// The paths `adapter install git` manages.
#[derive(Debug)]
pub(super) struct GitPaths {
    shim_dir: PathBuf,
    shim: PathBuf,
    hooks_dir: PathBuf,
}

pub(super) fn git_paths() -> Option<GitPaths> {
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

pub(super) fn global_hooks_path() -> Option<String> {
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

pub(super) fn shim_on_path_first(shim_dir: &Path) -> (bool, bool) {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
    let c = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let want = c(shim_dir);
    let pos = dirs.iter().position(|d| c(d) == want);
    // First among the directories that hold a git.
    let first_git = dirs.iter().position(|d| d.join("git").is_file());
    (pos.is_some(), pos.is_some() && pos == first_git)
}

pub(super) fn link_target_is_foremain(link: &Path) -> bool {
    std::fs::canonicalize(link).is_ok_and(|t| t.file_stem().is_some_and(|s| s == "foremain"))
}

/// The hook files in `dir` as read, one per [`git_hook::HOOK_NAMES`] in
/// order; a file that cannot be read counts as absent.
pub(super) fn read_hook_files(dir: &Path) -> Vec<FileState> {
    git_hook::HOOK_NAMES
        .iter()
        .map(|name| {
            let path = dir.join(name);
            let text = std::fs::read_to_string(&path).ok();
            FileState { path, text }
        })
        .collect()
}

/// True when `f` is a hook file foremAIn wrote.
fn is_ours(f: &FileState) -> bool {
    f.text
        .as_deref()
        .is_some_and(|t| t.contains(git_hook::HOOK_FILE_MARKER))
}

/// The hook files install writes, each calling `exe`, from `files` as
/// [`read_hook_files`] read them; files already current are left out. `Err`
/// names the first file in the way that foremAIn did not write.
pub(super) fn hook_files_install(
    files: &[FileState],
    exe: &Path,
) -> Result<Vec<FileChange>, PathBuf> {
    let mut out = Vec::new();
    for (name, f) in git_hook::HOOK_NAMES.iter().zip(files) {
        let want = git_hook::hook_file(name, exe);
        match f.text.as_deref() {
            Some(t) if t == want => {}
            Some(_) if !is_ours(f) => return Err(f.path.clone()),
            _ => out.push(FileChange {
                path: f.path.clone(),
                before: f.text.clone(),
                after: Some(want),
            }),
        }
    }
    Ok(out)
}

/// The hook files uninstall removes: those in `files` that foremAIn wrote.
pub(super) fn hook_files_uninstall(files: &[FileState]) -> Vec<FileChange> {
    files
        .iter()
        .filter(|f| is_ours(f))
        .map(|f| FileChange {
            path: f.path.clone(),
            before: f.text.clone(),
            after: None,
        })
        .collect()
}

/// What `status` says about the hook files in `dir`: how many of
/// [`git_hook::HOOK_NAMES`] foremAIn wrote; ok when all.
pub(super) fn hook_files_status(dir: &Path, files: &[FileState]) -> Status {
    let n = files.iter().filter(|f| is_ours(f)).count();
    Status {
        lines: vec![format!(
            "hook files: {n} of {} in {}",
            git_hook::HOOK_NAMES.len(),
            dir.display()
        )],
        ok: n == git_hook::HOOK_NAMES.len(),
    }
}

/// Write the shim link and the hook files `git_install` planned.
pub(super) fn write_git_files(
    p: &GitPaths,
    exe: &Path,
    link_ok: bool,
    hook_writes: &[FileChange],
) -> std::io::Result<()> {
    std::fs::create_dir_all(&p.shim_dir)?;
    if !link_ok {
        if p.shim.symlink_metadata().is_ok() {
            std::fs::remove_file(&p.shim)?;
        }
        symlink(exe, &p.shim)?;
    }
    std::fs::create_dir_all(&p.hooks_dir)?;
    for c in hook_writes {
        if let Some(t) = &c.after {
            std::fs::write(&c.path, t)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&c.path, std::fs::Permissions::from_mode(0o755))?;
            }
        }
    }
    Ok(())
}

// One linear plan-then-apply sequence; each refusal is spelled out in full.
#[allow(clippy::too_many_lines)]
pub(super) fn git_install(apply: bool, io: &mut crate::repo::Io<'_>) -> u8 {
    let Some(p) = git_paths() else {
        return refuse(
            io.err,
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
                io.err,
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
            io.err,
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
                io.err,
                "install git",
                &format!("{} exists and is not foremAIn's link", p.shim.display()),
                "foremAIn writes only its own files",
                "move that file away, then re-run",
            );
        }
        plan.push(format!("link {} -> {}", p.shim.display(), exe.display()));
    }
    let hook_writes = match hook_files_install(&read_hook_files(&p.hooks_dir), &exe) {
        Ok(w) => w,
        Err(f) => {
            return refuse(
                io.err,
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
        crate::say!(io.out, "foremain adapter install git: nothing to change");
    } else {
        for l in &plan {
            crate::say!(io.out, "{l}");
        }
        if !apply {
            crate::say!(
                io.out,
                "\ndry run: nothing was changed. To make this change: foremain adapter install git --apply"
            );
        }
    }
    if apply && !plan.is_empty() {
        let res = write_git_files(&p, &exe, link_ok, &hook_writes);
        if let Err(e) = res {
            return refuse(
                io.err,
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
                        io.err,
                        "install git",
                        "could not set the global core.hooksPath",
                        &format!("{o:?}"),
                        "check that your global git config is writable and re-run",
                    );
                }
            }
        }
        crate::say!(io.out, "done.");
    }
    if !first {
        crate::say!(
            io.out,
            "\nthe git shim is active only where its directory comes first on PATH{}; add this line to your shell profile:\n  {path_line}",
            if on_path {
                " (it is on PATH, but after another git)"
            } else {
                ""
            }
        );
    }
    0
}

pub(super) fn symlink(target: &Path, link: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, link)
}

pub(super) fn git_uninstall(apply: bool, io: &mut crate::repo::Io<'_>) -> u8 {
    let Some(p) = git_paths() else {
        return refuse(
            io.err,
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
        crate::say!(io.out, "core.hooksPath is {c}, not foremAIn's; left alone");
    }
    let ours = hook_files_uninstall(&read_hook_files(&p.hooks_dir));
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
        crate::say!(io.out, "foremain adapter uninstall git: nothing to change");
        return 0;
    }
    for l in &plan {
        crate::say!(io.out, "{l}");
    }
    if !apply {
        crate::say!(
            io.out,
            "\ndry run: nothing was changed. To make this change: foremain adapter uninstall git --apply"
        );
        return 0;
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
            io.err,
            "uninstall git",
            "could not unset the global core.hooksPath",
            "git config failed",
            "run: git config --global --unset core.hooksPath",
        );
    }
    for c in &ours {
        let _ = std::fs::remove_file(&c.path);
    }
    let _ = std::fs::remove_dir(&p.hooks_dir);
    if link {
        let _ = std::fs::remove_file(&p.shim);
        let _ = std::fs::remove_dir(&p.shim_dir);
    }
    crate::say!(
        io.out,
        "done. Remove the shim directory from PATH in your shell profile if you added it."
    );
    0
}

pub(super) fn git_status(io: &mut crate::repo::Io<'_>) -> u8 {
    let Some(p) = git_paths() else {
        crate::say!(io.out, "git: no data directory (HOME unset)");
        return 1;
    };
    let hooks_dir = p.hooks_dir.display().to_string();
    let cur = global_hooks_path();
    let hooks_ok = cur.as_deref() == Some(hooks_dir.as_str());
    crate::say!(
        io.out,
        "core.hooksPath: {}",
        match &cur {
            Some(c) if hooks_ok => format!("{c} (foremAIn's)"),
            Some(c) => format!("{c} (not foremAIn's)"),
            None => "unset".to_owned(),
        }
    );
    let files_ok = say_status(
        &hook_files_status(&p.hooks_dir, &read_hook_files(&p.hooks_dir)),
        io,
    );
    let link = link_target_is_foremain(&p.shim);
    let (on_path, first) = shim_on_path_first(&p.shim_dir);
    crate::say!(
        io.out,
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
    u8::from(!(hooks_ok && files_ok && link && first))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIR: &str = "/d/git-hooks";
    const EXE: &str = "/opt/bin/foremain";

    fn files(text: impl Fn(&str) -> Option<String>) -> Vec<FileState> {
        git_hook::HOOK_NAMES
            .iter()
            .map(|&n| FileState {
                path: Path::new(DIR).join(n),
                text: text(n),
            })
            .collect()
    }

    fn current(name: &str) -> String {
        git_hook::hook_file(name, Path::new(EXE))
    }

    #[test]
    fn install_writes_every_absent_or_older_hook_file() {
        let c = hook_files_install(&files(|_| None), Path::new(EXE)).unwrap();
        assert_eq!(c.len(), git_hook::HOOK_NAMES.len());
        for (c, name) in c.iter().zip(git_hook::HOOK_NAMES) {
            assert_eq!(c.path, Path::new(DIR).join(name));
            assert_eq!(
                (c.before.as_deref(), c.after.clone()),
                (None, Some(current(name)))
            );
        }
        let older = |n: &str| Some(git_hook::hook_file(n, Path::new("/old/foremain")));
        let c = hook_files_install(&files(older), Path::new(EXE)).unwrap();
        assert_eq!(c.len(), git_hook::HOOK_NAMES.len());
        assert_eq!(c[0].before, older(git_hook::HOOK_NAMES[0]));
        assert_eq!(c[0].after, Some(current(git_hook::HOOK_NAMES[0])));
    }

    #[test]
    fn reinstall_leaves_current_files_out() {
        assert_eq!(
            hook_files_install(&files(|n| Some(current(n))), Path::new(EXE)).unwrap(),
            Vec::new()
        );
        let first = git_hook::HOOK_NAMES[0];
        let c = hook_files_install(
            &files(|n| if n == first { None } else { Some(current(n)) }),
            Path::new(EXE),
        )
        .unwrap();
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].path, Path::new(DIR).join(first));
    }

    #[test]
    fn install_refuses_the_first_foreign_file() {
        let (second, third) = (git_hook::HOOK_NAMES[1], git_hook::HOOK_NAMES[2]);
        let foreign = |n: &str| {
            if n == second || n == third {
                Some("#!/bin/sh\nexit 0\n".to_owned())
            } else {
                None
            }
        };
        assert_eq!(
            hook_files_install(&files(foreign), Path::new(EXE)),
            Err(Path::new(DIR).join(second))
        );
    }

    #[test]
    fn uninstall_removes_only_foremains_files() {
        let first = git_hook::HOOK_NAMES[0];
        let mixed = |n: &str| {
            if n == first {
                Some("#!/bin/sh\nexit 0\n".to_owned())
            } else {
                Some(current(n))
            }
        };
        let c = hook_files_uninstall(&files(mixed));
        assert_eq!(c.len(), git_hook::HOOK_NAMES.len() - 1);
        assert!(c.iter().all(|r| r.after.is_none() && r.changed()));
        assert!(c.iter().all(|r| r.path != Path::new(DIR).join(first)));
        assert_eq!(hook_files_uninstall(&files(|_| None)), Vec::new());
    }

    #[test]
    fn status_counts_foremains_files() {
        let all = git_hook::HOOK_NAMES.len();
        assert_eq!(
            hook_files_status(Path::new(DIR), &files(|n| Some(current(n)))),
            Status {
                lines: vec![format!("hook files: {all} of {all} in {DIR}")],
                ok: true
            }
        );
        let first = git_hook::HOOK_NAMES[0];
        let s = hook_files_status(
            Path::new(DIR),
            &files(|n| if n == first { None } else { Some(current(n)) }),
        );
        assert_eq!(
            s,
            Status {
                lines: vec![format!("hook files: {} of {all} in {DIR}", all - 1)],
                ok: false
            }
        );
        let s = hook_files_status(Path::new(DIR), &files(|_| None));
        assert_eq!(s.lines, [format!("hook files: 0 of {all} in {DIR}")]);
        assert!(!s.ok);
    }
}
