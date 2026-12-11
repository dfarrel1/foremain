//! `foremain adapter`: pi wiring: the shipped extension in pi's agent directory.
//!
//! What the extension file should hold is decided in `foremain_adapters::pi`;
//! this finds pi's agent directory, reads the files, and prints status.

use foremain_adapters::pi;

use super::{
    AGENTS_MD, ArgMatches, FileChange, Path, PathBuf, file_status, managed_change, managed_status,
    read_state, refuse, repo_root, run_changes, say_status,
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
    let ext = read_state(ext_dir.join(pi::EXTENSION_FILE))?;
    let mut changes = vec![pi::extension_change(&ext, install)?];
    if let Some(r) = root {
        changes.push(managed_change(r.join(AGENTS_MD), "pi", install)?);
    }
    Ok(changes)
}

/// The note about the agent-bus extension when it is installed in
/// `ext_dir`; empty when it is not.
pub(super) fn pi_legacy_note(ext_dir: &Path) -> String {
    let old = ext_dir.join(pi::LEGACY_EXTENSION_FILE);
    if old.is_file() {
        pi::legacy_note(&old)
    } else {
        String::new()
    }
}

pub(super) fn pi_status(ext_dir: &Path, root: Option<&Path>, io: &mut crate::repo::Io<'_>) -> u8 {
    let ext = ext_dir.join(pi::EXTENSION_FILE);
    let mut ok = say_status(&file_status(ext, pi::extension_status), io);
    match root {
        Some(r) => ok &= managed_status(&r.join(AGENTS_MD), "pi", io),
        None => crate::say!(
            io.out,
            "AGENTS.md: not in a repository (run inside one, or pass --repo <dir>)"
        ),
    }
    let legacy = pi_legacy_note(ext_dir);
    let _ = write!(io.out, "{}", legacy.trim_start_matches('\n'));
    if !legacy.is_empty() {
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
