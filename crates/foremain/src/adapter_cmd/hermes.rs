//! `foremain adapter`: Hermes wiring: the tagged hook and MCP lines in the profile's `config.yaml`.
//!
//! What `config.yaml` should hold is decided in `foremain_adapters::hermes`;
//! this finds the profile and the bus, reads the files, and prints status.

use foremain_adapters::{FileState, hermes};

use super::{
    AGENTS_MD, ArgMatches, FileChange, Path, PathBuf, managed_change, managed_status, read_state,
    refuse, repo_root, run_changes, say_status,
};

/// Everything `adapter <verb> hermes` works from.
pub(super) struct HermesPlan {
    config: PathBuf,
    params: hermes::Params,
    profile: String,
}

pub(super) fn hermes_plan(
    vm: &ArgMatches,
    root: &Path,
) -> Result<HermesPlan, (String, String, String)> {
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

/// The changes `install` (or `uninstall`) makes: the profile's
/// `config.yaml`, then `AGENTS.md`; and on install the notes about the
/// config as it was.
pub(super) fn hermes_changes(
    p: &HermesPlan,
    root: &Path,
    install: bool,
) -> Result<(Vec<FileChange>, String), String> {
    let config = read_state(p.config.clone())?;
    let changes = vec![
        hermes::config_change(&config, install, &p.params)?,
        managed_change(root.join(AGENTS_MD), "hermes", install)?,
    ];
    let notes = if install {
        hermes::config_notes(&config, &p.params)
    } else {
        String::new()
    };
    Ok((changes, notes))
}

pub(super) fn hermes_status(p: &HermesPlan, root: &Path, io: &mut crate::repo::Io<'_>) -> u8 {
    let config = read_state(p.config.clone());
    let mut ok = match &config {
        Ok(c) => say_status(&hermes::config_status(c, &p.params), io),
        Err(e) => {
            crate::say!(io.out, "{e}");
            false
        }
    };
    ok &= managed_status(&root.join(AGENTS_MD), "hermes", io);
    crate::say!(
        io.out,
        "hermes: profile {} is session {}; bus: {}",
        p.profile,
        p.params.session,
        p.params.bus.as_deref().unwrap_or("none")
    );
    let config = config.unwrap_or_else(|_| FileState {
        path: p.config.clone(),
        text: None,
    });
    let _ = write!(
        io.out,
        "{}",
        hermes::config_notes(&config, &p.params).trim_start_matches('\n')
    );
    crate::say!(
        io.out,
        "\nhermes: hook format targeted: Hermes Agent {}; a version without pre_tool_call skips it, and the git shim and git hooks guard instead (foremain adapter install git)",
        hermes::TARGET_VERSION
    );
    u8::from(!ok)
}

pub(super) fn hermes_run(
    verb: &str,
    vm: &ArgMatches,
    apply: bool,
    io: &mut crate::repo::Io<'_>,
) -> u8 {
    let root = match repo_root(vm) {
        Ok(r) => r,
        Err(e) => {
            return refuse(
                io.err,
                verb,
                &e,
                "Hermes hooks run outside the project, so each names the repository its sessions work in",
                "run inside the repository, or pass --repo <dir>",
            );
        }
    };
    let p = match hermes_plan(vm, &root) {
        Ok(p) => p,
        Err((what, why, fix)) => return refuse(io.err, verb, &what, &why, &fix),
    };
    if verb == "status" {
        return hermes_status(&p, &root, io);
    }
    let install = verb == "install";
    match hermes_changes(&p, &root, install) {
        Ok((ch, notes)) => {
            let note = if install {
                format!(
                    "{notes}\nHermes asks you to approve new hooks the first time they run; approve them there (foremAIn never sets hooks_auto_accept). Then restart this profile's gateway so it reads them: HERMES_HOME={} hermes gateway stop\nStart this profile's sessions with: HERMES_HOME={} foremain run hermes -- chat (so foremain commands from the terminal tool run as session {}). Give each concurrent session its own profile. If this Hermes version has no pre_tool_call hook, the git fallback guards instead: foremain adapter install git --apply",
                    shell_quote(&p.profile),
                    shell_quote(&p.profile),
                    p.params.session
                )
            } else {
                String::new()
            };
            run_changes(verb, "hermes", &ch, apply, &note, io)
        }
        Err(e) => refuse(
            io.err,
            verb,
            &e,
            "foremAIn changes only files it can extend line by line, and never replaces one",
            "fix or move the file, then re-run",
        ),
    }
}

pub(super) fn shell_quote(s: &str) -> String {
    foremain_adapters::codex::shell_quote(s)
}
