//! `foremain adapter`: pi wiring: the shipped extension in pi's agent directory.

use super::{
    ArgMatches, FileChange, Path, PathBuf, agents_change, agents_status, read_opt, refuse,
    repo_root, run_changes,
};

/// pi's agent directory: `PI_CODING_AGENT_DIR`, else `~/.pi/agent`.
pub(super) fn pi_agent_dir() -> Option<PathBuf> {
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

pub(super) fn pi_changes(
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
pub(super) fn pi_legacy_note(ext_dir: &Path) -> String {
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

pub(super) fn pi_status(ext_dir: &Path, root: Option<&Path>, io: &mut crate::repo::Io<'_>) -> u8 {
    use foremain_adapters::pi;
    let ext = ext_dir.join(pi::EXTENSION_FILE);
    let mut ok = match read_opt(&ext) {
        Ok(Some(t)) if t == pi::EXTENSION => {
            crate::say!(io.out, "{}: current", ext.display());
            true
        }
        Ok(Some(t)) if pi::is_ours(&t) => {
            crate::say!(
                io.out,
                "{}: out of date (re-run: foremain adapter install pi --apply)",
                ext.display()
            );
            false
        }
        Ok(Some(_)) => {
            crate::say!(io.out, "{}: not foremAIn's extension", ext.display());
            false
        }
        Ok(None) => {
            crate::say!(io.out, "{}: absent", ext.display());
            false
        }
        Err(e) => {
            crate::say!(io.out, "{e}");
            false
        }
    };
    match root {
        Some(r) => ok &= agents_status(r, "pi", io),
        None => crate::say!(
            io.out,
            "AGENTS.md: not in a repository (run inside one, or pass --repo <dir>)"
        ),
    }
    let _ = write!(
        io.out,
        "{}",
        pi_legacy_note(ext_dir).trim_start_matches('\n')
    );
    if !pi_legacy_note(ext_dir).is_empty() {
        crate::say!(io.out,);
    }
    crate::say!(
        io.out,
        "pi: extension API targeted: pi {}; the git shim covers git run outside pi's bash tool (foremain adapter install git)",
        pi::TARGET_VERSION
    );
    u8::from(!ok)
}

pub(super) fn pi_run(verb: &str, vm: &ArgMatches, apply: bool, io: &mut crate::repo::Io<'_>) -> u8 {
    let Some(agent_dir) = pi_agent_dir() else {
        return refuse(
            io.err,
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
                io.err,
                verb,
                &e,
                "AGENTS.md lives at a repository's root",
                "pass --repo <dir> naming a git work tree",
            );
        }
    };
    if verb == "status" {
        return pi_status(&ext_dir, root.as_deref(), io);
    }
    let install = verb == "install";
    match pi_changes(&ext_dir, root.as_deref(), install) {
        Ok(ch) => {
            if root.is_none() {
                crate::say!(
                    io.out,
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
            run_changes(verb, "pi", &ch, apply, &note, io)
        }
        Err(e) => refuse(
            io.err,
            verb,
            &e,
            "foremAIn writes only its own files, and never replaces one",
            "move that file away, then re-run",
        ),
    }
}
