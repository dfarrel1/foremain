//! `foremain memory seed | budget`: a harness memory directory.
//!
//! Built for Claude Code's memory directory,
//! `${CLAUDE_CONFIG_DIR:-~/.claude}/projects/<project path, non-alphanumerics as ->/memory`;
//! `--dir` names any other.

use std::fs;
use std::path::PathBuf;

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_core::memory as core;

use super::common::{Repo, refuse_to};

macro_rules! seed {
    ($name:literal) => {
        (
            $name,
            include_str!(concat!("../../../../memory-seeds/", $name)),
        )
    };
}

/// The seeds shipped with foremAIn: (file name, text).
pub const SEEDS: &[(&str, &str)] = &[
    seed!("feedback_main_worktree_readonly.md"),
    seed!("feedback_worktree_from_first_write.md"),
    seed!("feedback_track_start_on_track_shaped_work.md"),
    seed!("feedback_bus_post_at_release.md"),
    seed!("feedback_claim_record_numbers.md"),
    seed!("feedback_handoff_at_pause_points.md"),
    seed!("feedback_no_destructive_git_without_check.md"),
    seed!("feedback_pr_title_scope_lowercase.md"),
];

fn location(c: Command) -> Command {
    c.arg(
        Arg::new("dir")
            .long("dir")
            .value_name("DIR")
            .help("The memory directory [default: the harness's directory for this repository]"),
    )
    .arg(Arg::new("project").long("project").value_name("DIR").help(
        "The project whose memory directory to use [default: this repository's main worktree]",
    ))
    .arg(
        Arg::new("harness")
            .long("harness")
            .value_name("HARNESS")
            .default_value("claude-code")
            .value_parser(["claude-code"]),
    )
}

/// The verbs.
pub fn command(verb: &str) -> Command {
    match verb {
        "seed" => {
            location(Command::new("seed").about("Copy the missing memory seeds; never overwrite"))
                .arg(
                    Arg::new("dry-run")
                        .long("dry-run")
                        .action(ArgAction::SetTrue)
                        .help("Say what would be added"),
                )
        }
        _ => location(
            Command::new("budget").about("The memory index size against the harness's load cap"),
        )
        .arg(
            Arg::new("cap-lines")
                .long("cap-lines")
                .value_parser(clap::value_parser!(usize))
                .default_value("200"),
        )
        .arg(
            Arg::new("cap-bytes")
                .long("cap-bytes")
                .value_parser(clap::value_parser!(usize))
                .default_value("25000"),
        )
        .arg(
            Arg::new("target-bytes")
                .long("target-bytes")
                .value_parser(clap::value_parser!(usize))
                .default_value("20000"),
        )
        .arg(crate::output::json_flag().help("Print the report as JSON")),
    }
}

fn memory_dir(m: &ArgMatches, sys: &crate::repo::Ctx) -> Result<PathBuf, String> {
    if let Some(d) = m.get_one::<String>("dir") {
        return Ok(PathBuf::from(d));
    }
    let project = match m.get_one::<String>("project") {
        Some(p) => fs::canonicalize(p).map_err(|e| format!("{p}: {e}"))?,
        None => Repo::locate(&sys.cwd)?.main,
    };
    let config = sys
        .vars
        .raw("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| {
            sys.vars
                .raw("HOME")
                .map(|h| PathBuf::from(h).join(".claude"))
        })
        .ok_or("HOME is not set")?;
    Ok(config
        .join("projects")
        .join(core::claude_project_slug(&project.display().to_string()))
        .join("memory"))
}

fn seed(m: &ArgMatches, dir: &std::path::Path, io: &mut crate::repo::Io<'_>) -> u8 {
    let dry = m.get_flag("dry-run");
    let index = dir.join("MEMORY.md");
    let mut added = 0;
    for (name, text) in SEEDS {
        if dir.join(name).exists() {
            crate::say!(io.out, "keep    {name} (already present)");
            continue;
        }
        if dry {
            crate::say!(io.out, "would add {name}");
            continue;
        }
        let Some((title, desc)) = core::front_matter(text) else {
            continue;
        };
        let line = core::index_line(&title, name, &desc);
        let written = fs::create_dir_all(dir)
            .and_then(|()| fs::write(dir.join(name), text))
            .and_then(|()| {
                let cur = fs::read_to_string(&index).unwrap_or_default();
                if cur.contains(&format!("]({name})")) {
                    return Ok(());
                }
                let sep = if cur.is_empty() || cur.ends_with('\n') {
                    ""
                } else {
                    "\n"
                };
                fs::write(&index, format!("{cur}{sep}{line}\n"))
            });
        if let Err(e) = written {
            return refuse_to(
                io.err,
                "memory seed",
                &format!("could not write {name}"),
                &e.to_string(),
                &format!("check that {} is writable", dir.display()),
            );
        }
        crate::say!(io.out, "added   {name}");
        added += 1;
    }
    crate::say!(io.out, "memory dir: {} ({added} added)", dir.display());
    0
}

fn budget(m: &ArgMatches, dir: &std::path::Path, io: &mut crate::repo::Io<'_>) -> u8 {
    let index = dir.join("MEMORY.md");
    let Ok(text) = fs::read_to_string(&index) else {
        crate::say!(
            io.out,
            "no index at {}; nothing to measure",
            index.display()
        );
        return 0;
    };
    let is_memory = |n: &String| {
        std::path::Path::new(n)
            .extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("md"))
            && n != "MEMORY.md"
    };
    let mut files: Vec<String> = fs::read_dir(dir).map_or_else(
        |_| Vec::new(),
        |rd| {
            rd.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(is_memory)
                .collect()
        },
    );
    files.sort();
    let get = |k: &str, d: usize| m.get_one::<usize>(k).copied().unwrap_or(d);
    let b = core::budget(
        &text,
        &files,
        get("cap-lines", core::DEFAULT_CAP_LINES),
        get("cap-bytes", core::DEFAULT_CAP_BYTES),
        get("target-bytes", core::DEFAULT_TARGET_BYTES),
    );
    if m.get_flag("json") {
        crate::output::write_json(io.out, &b);
    } else {
        let _ = write!(
            io.out,
            "{}",
            core::render_budget(&b, &index.display().to_string())
        );
    }
    u8::from(b.over_cap)
}

/// Run one verb.
pub fn run(verb: &str, m: &ArgMatches, sys: &crate::repo::Ctx, io: &mut crate::repo::Io<'_>) -> u8 {
    let dir = match memory_dir(m, sys) {
        Ok(d) => d,
        Err(e) => {
            return refuse_to(
                io.err,
                &format!("memory {verb}"),
                "cannot tell which memory directory",
                &e,
                "run inside a repository, or pass --dir <memory dir>",
            );
        }
    };
    if verb == "seed" {
        seed(m, &dir, io)
    } else {
        budget(m, &dir, io)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_seed_has_front_matter_and_no_harness_only_command() {
        for (name, text) in SEEDS {
            assert!(core::front_matter(text).is_some(), "{name}");
            assert!(name.starts_with("feedback_"), "{name}");
        }
    }
}
