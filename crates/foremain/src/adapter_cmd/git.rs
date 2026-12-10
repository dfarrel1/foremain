//! `foremain adapter`: The git fallback: the `git` shim and the repository's git hooks.

use super::{Path, PathBuf, git_hook, refuse, shim};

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

/// The hook files that need writing; `Err` names a file in the way that
/// foremAIn did not write.
pub(super) fn plan_hook_files(p: &GitPaths, exe: &Path) -> Result<Vec<(PathBuf, String)>, PathBuf> {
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
pub(super) fn write_git_files(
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
    let hook_writes = match plan_hook_files(&p, &exe) {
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
    for f in &ours {
        let _ = std::fs::remove_file(f);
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
    let n = git_hook::HOOK_NAMES
        .iter()
        .filter(|h| {
            std::fs::read_to_string(p.hooks_dir.join(h))
                .is_ok_and(|t| t.contains(git_hook::HOOK_FILE_MARKER))
        })
        .count();
    crate::say!(
        io.out,
        "hook files: {n} of {} in {}",
        git_hook::HOOK_NAMES.len(),
        p.hooks_dir.display()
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
    u8::from(!(hooks_ok && n == git_hook::HOOK_NAMES.len() && link && first))
}
