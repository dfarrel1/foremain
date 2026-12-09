//! `foremain ci instructions-size` and `foremain ci agent-refs`.

use std::fs;
use std::path::{Path, PathBuf};

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_core::gates;

use super::common::{Repo, git, refuse_to};

/// Allow-list files for the agent-refs gate, at the repository root.
const AGENT_REFS_ALLOW: &[&str] = &[".foremain/agent-refs-allow", ".agent-references-allow"];

/// The verbs.
pub fn command(verb: &str) -> Command {
    match verb {
        "instructions-size" => Command::new("instructions-size")
            .about("Fail when an instruction file passes its size trip line")
            .arg(Arg::new("files").value_name("FILE").num_args(0..).help("Files to check [default: AGENTS.md, CLAUDE.md, GEMINI.md, CONVENTIONS.md where present]"))
            .arg(Arg::new("trip").long("trip").value_name("BYTES").value_parser(clap::value_parser!(usize)).default_value("35000"))
            .arg(Arg::new("target").long("target").value_name("BYTES").value_parser(clap::value_parser!(usize)).default_value("25000")),
        _ => Command::new("agent-refs")
            .about("Refuse agent-tooling references in committed text and commit messages (opt-in)")
            .arg(Arg::new("staged").long("staged").action(ArgAction::SetTrue).help("Scan the staged versions of changed files"))
            .arg(Arg::new("commits").long("commits").value_name("RANGE").conflicts_with("staged").help("Scan the commit messages of a range (A..B)"))
            .arg(Arg::new("census").long("census").action(ArgAction::SetTrue).help("Report every hit, never fail")),
    }
}

fn instructions_size(m: &ArgMatches, io: &mut crate::repo::Io<'_>) -> u8 {
    let trip = m
        .get_one::<usize>("trip")
        .copied()
        .unwrap_or(gates::DEFAULT_TRIP_BYTES);
    let target = m
        .get_one::<usize>("target")
        .copied()
        .unwrap_or(gates::DEFAULT_TARGET_BYTES);
    let files: Vec<PathBuf> = if let Some(f) = m.get_many::<String>("files") {
        f.map(PathBuf::from).collect()
    } else {
        let cwd = std::env::current_dir().unwrap_or_default();
        let root = Repo::locate(&cwd).map_or(cwd, |r| r.top);
        gates::INSTRUCTION_FILES
            .iter()
            .map(|n| root.join(n))
            .filter(|p| p.is_file())
            .collect()
    };
    if files.is_empty() {
        crate::say!(io.out, "ok: no instruction files to check");
        return 0;
    }
    let mut ok = true;
    for f in &files {
        let text = match fs::read_to_string(f) {
            Ok(t) => t,
            Err(e) => {
                return refuse_to(
                    io.err,
                    "ci instructions-size",
                    &format!("cannot read {}", f.display()),
                    &e.to_string(),
                    "name a readable file",
                );
            }
        };
        let v = gates::instructions_size(&f.display().to_string(), &text, trip, target);
        if v.ok {
            crate::say!(io.out, "{}", v.message);
        } else {
            let _ = write!(io.err, "{}", v.message);
            ok = false;
        }
    }
    u8::from(!ok)
}

fn allow_globs(root: &Path) -> Vec<String> {
    AGENT_REFS_ALLOW
        .iter()
        .filter_map(|f| fs::read_to_string(root.join(f)).ok())
        .flat_map(|t| gates::parse_allow(&t))
        .collect()
}

fn scan_text(path: &str, text: &str, out: &mut Vec<String>) {
    for (i, line) in text.lines().enumerate() {
        if let Some(hit) = gates::agent_ref_in(line) {
            out.push(format!("{path}:{}: {hit}", i + 1));
        }
    }
}

fn is_binary(bytes: &[u8]) -> bool {
    bytes.iter().take(8000).any(|b| *b == 0)
}

/// Scan tracked files (or the staged versions of changed files) outside the
/// allowed paths.
fn scan_files(top: &Path, staged: bool, hits: &mut Vec<String>) -> Result<(), String> {
    let globs = allow_globs(top);
    let list = if staged {
        git(
            top,
            &["diff", "--cached", "--name-only", "-z", "--diff-filter=ACM"],
        )?
    } else {
        git(top, &["ls-files", "-z"])?
    };
    for path in list.split('\0').filter(|p| !p.is_empty()) {
        if gates::agent_refs_builtin_allowed(path)
            || globs.iter().any(|g| gates::glob_match(g, path))
        {
            continue;
        }
        let bytes = if staged {
            match foremain_git::git(
                ["show", &format!(":{path}")],
                Some(top),
                super::common::GIT_TIMEOUT,
            ) {
                foremain_git::Outcome::Success(o) => o.stdout.into_bytes(),
                _ => continue,
            }
        } else {
            match fs::read(top.join(path)) {
                Ok(b) => b,
                Err(_) => continue,
            }
        };
        if !is_binary(&bytes) {
            scan_text(path, &String::from_utf8_lossy(&bytes), hits);
        }
    }
    Ok(())
}

fn agent_refs(m: &ArgMatches, ctx: &crate::repo::Ctx, io: &mut crate::repo::Io<'_>) -> u8 {
    let cmd = "ci agent-refs";
    let repo = match Repo::here_in(cmd, &ctx.cwd, io.err) {
        Ok(r) => r,
        Err(code) => return code,
    };
    let census = m.get_flag("census");
    let mut hits = Vec::new();
    if let Some(range) = m.get_one::<String>("commits") {
        let log = match git(&repo.top, &["log", "--format=%H%x00%B%x1e", range]) {
            Ok(l) => l,
            Err(e) => {
                return refuse_to(
                    io.err,
                    cmd,
                    &format!("cannot read the commits of {range}"),
                    &e,
                    "name a range both ends of which exist (git fetch first)",
                );
            }
        };
        for rec in log.split('\u{1e}') {
            let rec = rec.trim_start_matches('\n');
            if let Some((sha, body)) = rec.split_once('\0') {
                scan_text(
                    &format!("commit {}", &sha[..sha.len().min(12)]),
                    body,
                    &mut hits,
                );
            }
        }
    } else if let Err(e) = scan_files(&repo.top, m.get_flag("staged"), &mut hits) {
        return refuse_to(
            io.err,
            cmd,
            "cannot list files",
            &e,
            "run git status and fix what it reports",
        );
    }
    for h in &hits {
        crate::say!(io.out, "  {}  {h}", if census { "seen" } else { "REFUSED" });
    }
    if census {
        crate::say!(io.out, "census: {} reference(s)", hits.len());
        return 0;
    }
    if hits.is_empty() {
        crate::say!(
            io.out,
            "ok: no agent-tooling references outside the allowed paths"
        );
        return 0;
    }
    crate::say!(
        io.err,
        "refused: {} agent-tooling reference(s).\n  why: links into an agent vendor's site, session trailers and local memory paths mean nothing to a reader of the repository.\n  fix: remove them, or list the path in .foremain/agent-refs-allow if the file exists for the tooling.",
        hits.len()
    );
    1
}

/// Run one verb.
pub fn run(verb: &str, m: &ArgMatches, ctx: &crate::repo::Ctx, io: &mut crate::repo::Io<'_>) -> u8 {
    if verb == "instructions-size" {
        instructions_size(m, io)
    } else {
        agent_refs(m, ctx, io)
    }
}
