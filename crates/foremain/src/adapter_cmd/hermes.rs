//! `foremain adapter`: Hermes wiring: the tagged hook and MCP lines in the profile's `config.yaml`.

use super::{
    ArgMatches, FileChange, Path, PathBuf, agents_change, agents_status, read_opt, refuse,
    repo_root, run_changes,
};

/// Everything `adapter <verb> hermes` works from.
pub(super) struct HermesPlan {
    config: PathBuf,
    params: foremain_adapters::hermes::Params,
    profile: String,
}

pub(super) fn hermes_plan(
    vm: &ArgMatches,
    root: &Path,
) -> Result<HermesPlan, (String, String, String)> {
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

pub(super) fn hermes_changes(
    p: &HermesPlan,
    root: &Path,
    install: bool,
) -> Result<Vec<FileChange>, String> {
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

pub(super) fn hermes_notes(p: &HermesPlan, text: &str) -> String {
    let mut n = String::new();
    if p.params.bus.is_none() {
        n.push_str("\nnote: no bus is named (--bus) or declared by the repository, so the hooks deliver no bus events and no MCP server is written. Re-run with --bus <name> to add them.");
    }
    if foremain_adapters::hermes::has_legacy_bus_hook(text) {
        n.push_str(&format!("\nnote: {} also runs today's bus hook (abus deliver); with both, each bus event shows twice. Remove that hook entry once foremAIn's is in place.", p.config.display()));
    }
    n
}

pub(super) fn hermes_status(p: &HermesPlan, root: &Path, io: &mut crate::repo::Io<'_>) -> u8 {
    use foremain_adapters::hermes;
    let text = read_opt(&p.config);
    let mut ok = match &text {
        Ok(Some(t)) => match hermes::state(t, &p.params) {
            Some(true) => {
                crate::say!(io.out, "{}: foremAIn's entries current", p.config.display());
                true
            }
            Some(false) => {
                crate::say!(
                    io.out,
                    "{}: foremAIn's entries out of date or for another repo, bus or session (re-run: foremain adapter install hermes --apply)",
                    p.config.display()
                );
                false
            }
            None => {
                crate::say!(io.out, "{}: no foremAIn entries", p.config.display());
                false
            }
        },
        Ok(None) => {
            crate::say!(io.out, "{}: absent", p.config.display());
            false
        }
        Err(e) => {
            crate::say!(io.out, "{e}");
            false
        }
    };
    ok &= agents_status(root, "hermes", io);
    crate::say!(
        io.out,
        "hermes: profile {} is session {}; bus: {}",
        p.profile,
        p.params.session,
        p.params.bus.as_deref().unwrap_or("none")
    );
    let _ = write!(
        io.out,
        "{}",
        hermes_notes(p, text.ok().flatten().as_deref().unwrap_or("")).trim_start_matches('\n')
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
