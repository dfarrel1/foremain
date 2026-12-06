//! `foremain config get|show|migrate` and `foremain adopt` (design 8.1, 8.2).

use std::fs;
use std::path::{Path, PathBuf};

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_core::marker::{self, AdoptOptions, Effective, KEYS, MARKER_V1, MARKER_V2, Source};

use crate::repo::{Ctx, Io, Repo, git_out};
use crate::say;

fn json() -> Arg {
    Arg::new("json")
        .long("json")
        .action(ArgAction::SetTrue)
        .help("Print the result as JSON")
}

fn dry_run() -> Arg {
    Arg::new("dry-run")
        .long("dry-run")
        .action(ArgAction::SetTrue)
        .help("Print what would change and change nothing")
}

/// The `config` command tree.
pub fn command() -> Command {
    Command::new("config")
        .about("The effective config; migrate a version 1 marker")
        .subcommand_required(true)
        .subcommand(
            Command::new("get")
                .about("Print one key of the effective config")
                .arg(
                    Arg::new("key")
                        .required(true)
                        .value_name("KEY")
                        .help("trunk, tracker_dir, worktrees_dir, bus, check, check_timeout, master_readonly, records[.<kind>], autonomous_allowlist, policies[.<name>], harnesses, marker, schema_version"),
                )
                .arg(
                    Arg::new("default")
                        .long("default")
                        .value_name("VALUE")
                        .help("Print this when the value is empty"),
                ),
        )
        .subcommand(
            Command::new("show")
                .about("Print every key, its value and whether it came from the marker")
                .arg(json()),
        )
        .subcommand(
            Command::new("migrate")
                .about("Write .foremain.yaml from .claude/agent-workflow.yaml; records stay where they are")
                .arg(dry_run()),
        )
}

/// The `adopt` command.
pub fn adopt_command() -> Command {
    Command::new("adopt")
        .about("Write .foremain.yaml and the ignore lines for foremAIn's runtime state")
        .arg(
            Arg::new("local")
                .long("local")
                .action(ArgAction::SetTrue)
                .help("Only add the ignore lines to .git/info/exclude: nothing to commit, nothing switched on"),
        )
        .arg(
            Arg::new("bus")
                .long("bus")
                .value_name("NAME")
                .help("Put the repo on a named bus shared with sibling repos"),
        )
        .arg(
            Arg::new("no-master-guards")
                .long("no-master-guards")
                .action(ArgAction::SetTrue)
                .help("Write master_readonly: false (tracks and bus on, main-worktree guards off)"),
        )
        .arg(
            Arg::new("ci")
                .long("ci")
                .action(ArgAction::SetTrue)
                .hide(true)
                .help("Copy the CI gate templates (designed, not built)"),
        )
        .arg(dry_run())
}

/// Run `foremain config <verb>`.
pub fn run(m: &ArgMatches, ctx: &Ctx, io: &mut Io<'_>) -> u8 {
    let Some((verb, vm)) = m.subcommand() else {
        return 2;
    };
    let repo = match Repo::discover(ctx) {
        Ok(r) => r,
        Err(e) => {
            say!(io.err, "foremain config {verb}: {e}");
            return 1;
        }
    };
    match verb {
        "get" => get(vm, &repo, io),
        "show" => show(vm.get_flag("json"), &repo, io),
        "migrate" => migrate(vm.get_flag("dry-run"), &repo, io),
        _ => 2,
    }
}

fn get(m: &ArgMatches, repo: &Repo, io: &mut Io<'_>) -> u8 {
    let key = m.get_one::<String>("key").cloned().unwrap_or_default();
    let Some(v) = repo.config.get(&key) else {
        say!(
            io.err,
            "foremain config get: unknown key {key:?}\n  fix: use one of {}",
            KEYS.join(", ")
        );
        return 1;
    };
    let v = if v.is_empty() {
        m.get_one::<String>("default").cloned().unwrap_or_default()
    } else {
        v
    };
    say!(io.out, "{v}");
    0
}

fn source_word(e: &Effective, key: &str) -> &'static str {
    if e.set.iter().any(|k| k == key) {
        "marker"
    } else {
        "default"
    }
}

fn show(json: bool, repo: &Repo, io: &mut Io<'_>) -> u8 {
    let e = &repo.config;
    if json {
        match serde_json::to_string_pretty(e) {
            Ok(t) => say!(io.out, "{t}"),
            Err(err) => {
                say!(io.err, "foremain config show: could not encode: {err}");
                return 1;
            }
        }
        return 0;
    }
    let marker = match (&repo.marker_path, &e.source) {
        (Some(p), _) => repo.rel(p),
        (None, Source::InferredV1) => {
            "none (version 1 layout inferred from docs/project/active-work)".to_owned()
        }
        (None, _) => "none (defaults)".to_owned(),
    };
    say!(io.out, "marker: {marker}");
    for key in KEYS.iter().filter(|k| !matches!(**k, "marker")) {
        let v = e.get(key).unwrap_or_default();
        let shown = if v.is_empty() {
            "\"\"".to_owned()
        } else if v.contains('\n') {
            format!("\n    {}", v.replace('\n', "\n    "))
        } else {
            v
        };
        let from = if *key == "schema_version" {
            ""
        } else {
            source_word(e, key)
        };
        say!(
            io.out,
            "{key}: {shown}{}",
            if from.is_empty() {
                String::new()
            } else {
                format!("  ({from})")
            }
        );
    }
    if e.source == Source::InferredV1 {
        say!(io.out, "note: {}", marker::INFERRED_V1_NOTICE);
    }
    if e.source == Source::V1 {
        say!(
            io.out,
            "note: {MARKER_V1} is read until foremAIn 1.0; `foremain config migrate` writes {MARKER_V2} with the same values"
        );
    }
    0
}

fn migrate(dry: bool, repo: &Repo, io: &mut Io<'_>) -> u8 {
    let roots: Vec<&PathBuf> = std::iter::once(&repo.root)
        .chain(repo.main_root.as_ref())
        .collect();
    if let Some(v2) = roots
        .iter()
        .map(|r| r.join(MARKER_V2))
        .find(|p| p.is_file())
    {
        say!(io.err, "{} is present; left as is", repo.rel(&v2));
        return 0;
    }
    let Some(v1) = roots
        .iter()
        .map(|r| r.join(MARKER_V1))
        .find(|p| p.is_file())
    else {
        if repo.config.source == Source::InferredV1 {
            return write_migrated(&repo.root.join(MARKER_V2), "", dry, repo, io);
        }
        say!(
            io.err,
            "no {MARKER_V1} to migrate; `foremain adopt` writes a new {MARKER_V2}"
        );
        return 0;
    };
    let text = match fs::read_to_string(&v1) {
        Ok(t) => t,
        Err(e) => {
            say!(io.err, "foremain config migrate: {}: {e}", v1.display());
            return 1;
        }
    };
    let target = v1
        .parent()
        .and_then(Path::parent)
        .map_or_else(|| repo.root.join(MARKER_V2), |r| r.join(MARKER_V2));
    let code = write_migrated(&target, &text, dry, repo, io);
    if code != 0 {
        return code;
    }
    say!(
        io.err,
        "  {MARKER_V1} is kept: tools that read it keep working; remove it once none does"
    );
    0
}

/// Convert version 1 marker text (empty: the version 1 defaults) and write
/// it as `.foremain.yaml` at `target`, or show it with `dry`.
fn write_migrated(target: &Path, text: &str, dry: bool, repo: &Repo, io: &mut Io<'_>) -> u8 {
    let m = match marker::migrate(text) {
        Ok(m) => m,
        Err(e) => {
            say!(io.err, "foremain config migrate: {e}");
            return 1;
        }
    };
    if dry {
        say!(io.out, "would write {}:\n{}", repo.rel(target), m.text);
    } else if let Err(e) = fs::write(target, &m.text) {
        say!(
            io.err,
            "foremain config migrate: could not write {}: {e}",
            target.display()
        );
        return 1;
    } else {
        say!(io.err, "wrote {}", repo.rel(target));
    }
    for d in &m.dropped {
        say!(io.err, "  not carried over: {d}");
    }
    0
}

/// Run `foremain adopt`.
pub fn adopt(m: &ArgMatches, ctx: &Ctx, io: &mut Io<'_>) -> u8 {
    if m.get_flag("ci") {
        say!(
            io.err,
            "foremain adopt --ci: {} (the CI templates arrive with the `foremain ci` checks, phase 4)",
            foremain_core::NOT_BUILT
        );
        return 2;
    }
    let repo = match Repo::discover(ctx) {
        Ok(r) => r,
        Err(e) => {
            say!(io.err, "foremain adopt: {e}");
            return 1;
        }
    };
    let dry = m.get_flag("dry-run");
    if let Some(b) = m.get_one::<String>("bus")
        && !marker::valid_bus_name(b)
    {
        say!(
            io.err,
            "foremain adopt: bus name {b:?} may use only letters, digits, '.', '_' and '-'\n  fix: choose another name"
        );
        return 1;
    }
    if m.get_flag("local") {
        let Some(common) = &repo.common_dir else {
            say!(
                io.err,
                "foremain adopt --local: could not find the git directory"
            );
            return 1;
        };
        let lines = marker::ignore_lines(&repo.config);
        return add_lines(&common.join("info").join("exclude"), &lines, dry, &repo, io);
    }
    let v2 = repo.root.join(MARKER_V2);
    if v2.is_file() {
        say!(io.err, "marker present: {MARKER_V2} (left as is)");
    } else if repo.config.source == Source::V1 {
        say!(
            io.err,
            "foremain adopt: this repo has {MARKER_V1}\n  why: adopt writes defaults, which would move the tracker directory away from the existing records\n  fix: foremain config migrate"
        );
        return 1;
    } else {
        let trunk = git_out(
            &repo.root,
            &[
                "symbolic-ref",
                "--quiet",
                "--short",
                "refs/remotes/origin/HEAD",
            ],
        )
        .and_then(|t| t.strip_prefix("origin/").map(str::to_owned))
        .filter(|t| !t.is_empty());
        let text = marker::adopt_marker(&AdoptOptions {
            trunk,
            bus: m.get_one::<String>("bus").cloned(),
            master_readonly: !m.get_flag("no-master-guards"),
        });
        if dry {
            say!(io.out, "would write {MARKER_V2}:\n{text}");
        } else if let Err(e) = fs::write(&v2, &text) {
            say!(
                io.err,
                "foremain adopt: could not write {}: {e}",
                v2.display()
            );
            return 1;
        } else {
            say!(io.err, "wrote {MARKER_V2}");
        }
    }
    let effective = if v2.is_file() {
        fs::read_to_string(&v2)
            .ok()
            .and_then(|t| Effective::from_v2(&t).ok())
            .unwrap_or_else(Effective::defaults)
    } else {
        Effective::defaults()
    };
    let code = add_lines(
        &repo.root.join(".gitignore"),
        &marker::ignore_lines(&effective),
        dry,
        &repo,
        io,
    );
    if code == 0 && !dry {
        say!(io.err, "review and commit: git status --short");
    }
    code
}

/// Append each missing line to `file`, creating it when needed.
fn add_lines(file: &Path, lines: &[String], dry: bool, repo: &Repo, io: &mut Io<'_>) -> u8 {
    let current = fs::read_to_string(file).unwrap_or_default();
    let missing: Vec<&String> = lines
        .iter()
        .filter(|l| !current.lines().any(|c| c.trim() == l.as_str()))
        .collect();
    let shown = repo.rel(file);
    if missing.is_empty() {
        say!(io.err, "{shown}: already lists foremAIn's runtime state");
        return 0;
    }
    if dry {
        for l in &missing {
            say!(io.out, "would add to {shown}: {l}");
        }
        return 0;
    }
    let mut text = current;
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    for l in &missing {
        text.push_str(l);
        text.push('\n');
    }
    if let Some(dir) = file.parent()
        && let Err(e) = fs::create_dir_all(dir)
    {
        say!(
            io.err,
            "foremain adopt: could not create {}: {e}",
            dir.display()
        );
        return 1;
    }
    if let Err(e) = fs::write(file, text) {
        say!(
            io.err,
            "foremain adopt: could not write {}: {e}",
            file.display()
        );
        return 1;
    }
    for l in &missing {
        say!(io.err, "added to {shown}: {l}");
    }
    0
}
