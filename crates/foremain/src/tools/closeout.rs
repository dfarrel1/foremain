//! `foremain closeout check [--track <name>]`: run the cleanliness checks
//! and print each result and the verdict. Exit 0 clean, 1 not clean.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_core::closeout::{CloseoutCheck, CloseoutReport, render};
use foremain_core::{flat_marker, git_text};

use super::common::{Repo, gh, git, git_t, net_timeout, refuse};

/// Files larger than this are not read for key material.
const KEY_SCAN_MAX_BYTES: u64 = 10 * 1024 * 1024;
/// Entries walked at most in the key scan.
const KEY_SCAN_MAX_ENTRIES: usize = 500_000;
/// A track record whose `status:` is one of these is released.
const RELEASED: &[&str] = &["released", "done", "completed", "abandoned"];

/// The `check` verb.
pub fn command() -> Command {
    Command::new("check")
        .about("The cleanliness checks, each result, and the verdict")
        .arg(
            Arg::new("track")
                .long("track")
                .value_name("NAME")
                .help("Also judge this track's branch, pull request and record"),
        )
        .arg(
            Arg::new("repo")
                .long("repo")
                .value_name("OWNER/NAME")
                .help("GitHub repository [default: $GH_REPO, else the origin remote]"),
        )
        .arg(
            Arg::new("scratch")
                .long("scratch")
                .value_name("DIR")
                .help("Where to look for left-behind key material [default: $TMPDIR, else /tmp]"),
        )
        .arg(
            Arg::new("json")
                .long("json")
                .action(ArgAction::SetTrue)
                .help("Print the report as JSON"),
        )
}

fn check_fetch(repo: &Repo, remote: &str) -> CloseoutCheck {
    let t = "fetch";
    match git_t(&repo.main, &["fetch", "--quiet", remote], net_timeout()) {
        Ok(_) => CloseoutCheck::pass("fetch", t, vec![format!("fetched {remote}")]),
        Err(e) => CloseoutCheck::not_run(
            "fetch",
            t,
            format!("{e}; the comparisons below may be stale"),
            format!("check the network and access to {remote}, then re-run"),
        ),
    }
}

fn check_worktrees(repo: &Repo, trunk: &str) -> CloseoutCheck {
    let t = "worktrees";
    match git(&repo.main, &["worktree", "list", "--porcelain"]) {
        Err(e) => CloseoutCheck::not_run(
            "worktrees",
            t,
            e,
            "run git worktree list and fix what it reports",
        ),
        Ok(out) => {
            let extra: Vec<String> = git_text::parse_worktree_list(&out)
                .into_iter()
                .skip(1)
                .map(|e| format!("{} {}", e.path, e.branch.as_deref().unwrap_or("(detached)")))
                .collect();
            if extra.is_empty() {
                CloseoutCheck::pass("worktrees", t, vec!["only the main worktree".to_owned()])
            } else {
                let mut lines = vec![format!("{} linked worktree(s) still on disk", extra.len())];
                lines.extend(extra);
                CloseoutCheck::outstanding(
                    "worktrees",
                    t,
                    lines,
                    format!(
                        "foremain worktree reap (dry run), then --apply once the work is in {trunk}"
                    ),
                )
            }
        }
    }
}

fn check_uncommitted(repo: &Repo) -> CloseoutCheck {
    let t = "uncommitted work in the main worktree";
    let tracker = repo.tracker_dir();
    match git(&repo.main, &["status", "--porcelain"]) {
        Err(e) => CloseoutCheck::not_run(
            "uncommitted",
            t,
            e,
            "run git status in the main worktree and fix what it reports",
        ),
        Ok(out) => {
            let dirty: Vec<String> = out
                .lines()
                .filter(|l| !l.is_empty() && !l.contains(tracker.as_str()))
                .map(str::to_owned)
                .collect();
            if dirty.is_empty() {
                CloseoutCheck::pass(
                    "uncommitted",
                    t,
                    vec![format!(
                        "clean ({tracker} excluded; record churn is normal)"
                    )],
                )
            } else {
                let mut lines = vec![format!(
                    "{} uncommitted or untracked entr(ies) in {}",
                    dirty.len(),
                    repo.main.display()
                )];
                lines.extend(dirty.into_iter().take(12));
                CloseoutCheck::outstanding(
                    "uncommitted",
                    t,
                    lines,
                    "commit them on a branch, move them out, or name them as an open item",
                )
            }
        }
    }
}

fn check_open_prs(repo: &Repo, slug: &str) -> CloseoutCheck {
    let t = "your open pull requests";
    match gh(
        &repo.main,
        &[
            "pr",
            "list",
            "--repo",
            slug,
            "--state",
            "open",
            "--author",
            "@me",
            "--limit",
            "100",
            "--json",
            "number,title,headRefName",
        ],
    ) {
        Ok(None) => CloseoutCheck::not_run(
            "open-prs",
            t,
            "gh not found on PATH",
            "install the GitHub CLI, run gh auth login, and re-run",
        ),
        Err(e) => CloseoutCheck::not_run(
            "open-prs",
            t,
            e,
            "run gh auth status and fix what it reports, then re-run",
        ),
        Ok(Some(out)) => match serde_json::from_str::<serde_json::Value>(&out) {
            Ok(serde_json::Value::Array(prs)) if prs.is_empty() => CloseoutCheck::pass(
                "open-prs",
                t,
                vec!["none open under your account".to_owned()],
            ),
            Ok(serde_json::Value::Array(prs)) => {
                let mut lines = vec![format!("{} pull request(s) still open", prs.len())];
                lines.extend(prs.iter().map(|p| {
                    format!(
                        "#{} {}: {}",
                        p["number"],
                        p["headRefName"].as_str().unwrap_or("?"),
                        p["title"].as_str().unwrap_or("")
                    )
                }));
                CloseoutCheck::outstanding(
                    "open-prs",
                    t,
                    lines,
                    "merge or close each, or name it as an open item with its owner",
                )
            }
            _ => CloseoutCheck::not_run(
                "open-prs",
                t,
                "gh printed something that is not a JSON list",
                "run the gh command by hand and check its output",
            ),
        },
    }
}

fn check_track_branches(
    repo: &Repo,
    remote: &str,
    trunk: &str,
    track: Option<&str>,
) -> CloseoutCheck {
    let t = "remote track/* branches";
    let out = match git_t(
        &repo.main,
        &["ls-remote", remote, "refs/heads/track/*"],
        net_timeout(),
    ) {
        Ok(o) => o,
        Err(e) => {
            return CloseoutCheck::not_run(
                "track-branches",
                t,
                e,
                format!("check access to {remote}, then re-run"),
            );
        }
    };
    let branches: Vec<&str> = out
        .lines()
        .filter_map(|l| l.split_whitespace().nth(1))
        .filter_map(|r| r.strip_prefix("refs/heads/"))
        .collect();
    let total = format!(
        "{} track/* branch(es) on {remote} in all; other sessions' branches are not this close-out's",
        branches.len()
    );
    let Some(name) = track else {
        return CloseoutCheck::pass("track-branches", t, vec![total]);
    };
    let mine = format!("track/{name}");
    if !branches.contains(&mine.as_str()) {
        return CloseoutCheck::pass(
            "track-branches",
            t,
            vec![
                format!("{mine}: not on {remote} (merged and deleted, or never pushed)"),
                total,
            ],
        );
    }
    // Judged by content: a squash merge makes a new commit, so ancestry
    // checks fail on branches that are merged.
    let base = format!("{remote}/{trunk}");
    let head = format!("{remote}/{mine}");
    let files = match git(
        &repo.main,
        &["diff", "--name-only", &format!("{base}...{head}")],
    ) {
        Ok(f) => f,
        Err(e) => {
            return CloseoutCheck::not_run(
                "track-branches",
                t,
                e,
                format!("git fetch {remote}, then re-run"),
            );
        }
    };
    let files: Vec<&str> = files.lines().filter(|l| !l.is_empty()).collect();
    let mut args = vec!["diff", "--name-only", base.as_str(), head.as_str(), "--"];
    args.extend(files.iter().copied());
    match git(&repo.main, &args) {
        Err(e) => CloseoutCheck::not_run(
            "track-branches",
            t,
            e,
            format!("git fetch {remote}, then re-run"),
        ),
        Ok(resid) if resid.trim().is_empty() => CloseoutCheck::outstanding(
            "track-branches",
            t,
            vec![
                format!("{mine} is still on {remote}; its content is in {trunk}"),
                total,
            ],
            format!("git push {remote} --delete {mine}"),
        ),
        Ok(resid) => {
            let r: Vec<&str> = resid.lines().collect();
            CloseoutCheck::outstanding(
                "track-branches",
                t,
                vec![
                    format!(
                        "{mine} carries {} file(s) not in {trunk}, e.g. {}",
                        r.len(),
                        r.iter().take(3).copied().collect::<Vec<_>>().join(" ")
                    ),
                    total,
                ],
                "merge its pull request, or name it as an open item",
            )
        }
    }
}

fn check_track(repo: &Repo, slug: &str, track: Option<&str>) -> CloseoutCheck {
    let t = "the named track is finished";
    let Some(name) = track else {
        return CloseoutCheck::skipped("track", t, "no --track given");
    };
    let mut lines = Vec::new();
    let mut outstanding = Vec::new();
    match gh(
        &repo.main,
        &[
            "pr",
            "list",
            "--repo",
            slug,
            "--head",
            &format!("track/{name}"),
            "--state",
            "all",
            "--limit",
            "10",
            "--json",
            "number,state,title",
        ],
    ) {
        Ok(None) => {
            return CloseoutCheck::not_run(
                "track",
                t,
                "gh not found on PATH",
                "install the GitHub CLI, run gh auth login, and re-run",
            );
        }
        Err(e) => {
            return CloseoutCheck::not_run(
                "track",
                t,
                e,
                "run gh auth status and fix what it reports",
            );
        }
        Ok(Some(out)) => {
            let prs: Vec<serde_json::Value> = serde_json::from_str(&out).unwrap_or_default();
            if prs.is_empty() {
                lines.push(format!("no pull request was opened from track/{name}"));
            }
            for p in &prs {
                let state = p["state"].as_str().unwrap_or("?");
                lines.push(format!(
                    "#{} {state} {}",
                    p["number"],
                    p["title"].as_str().unwrap_or("")
                ));
                if state == "OPEN" {
                    outstanding.push(format!("the pull request from track/{name} is still open"));
                }
            }
        }
    }
    let record = repo
        .main
        .join(repo.tracker_dir())
        .join(format!("{name}.yaml"));
    if let Ok(text) = fs::read_to_string(&record) {
        let status = flat_marker::get(&text, "status").unwrap_or_default();
        if !RELEASED.contains(&status.as_str()) {
            outstanding.push(format!(
                "track record {} is not released (status: {})",
                record.display(),
                if status.is_empty() { "none" } else { &status }
            ));
        }
    }
    if outstanding.is_empty() {
        CloseoutCheck::pass("track", t, lines)
    } else {
        outstanding.extend(lines);
        CloseoutCheck::outstanding(
            "track",
            t,
            outstanding,
            format!("merge the pull request, then foremain track release {name}"),
        )
    }
}

fn skip_name(name: &str) -> bool {
    [".rs", ".go", ".py", ".sh", ".ts", ".js", ".md", ".json"]
        .iter()
        .any(|e| name.ends_with(e))
}

fn has_private_key(path: &Path) -> bool {
    let Ok(mut f) = fs::File::open(path) else {
        return false;
    };
    let mut buf = Vec::new();
    if f.by_ref()
        .take(KEY_SCAN_MAX_BYTES)
        .read_to_end(&mut buf)
        .is_err()
    {
        return false;
    }
    String::from_utf8_lossy(&buf).lines().any(|l| {
        l.strip_prefix("-----BEGIN ")
            .and_then(|r| r.strip_suffix("PRIVATE KEY-----"))
            .is_some_and(|mid| {
                mid.is_empty()
                    || (mid.ends_with(' ')
                        && mid
                            .trim_end()
                            .bytes()
                            .all(|b| b.is_ascii_uppercase() || b == b' '))
            })
    })
}

fn check_keys(scratch: &Path) -> CloseoutCheck {
    let t = "key material left in the temp directory";
    let mut found = Vec::new();
    let mut seen = 0usize;
    let mut stack = vec![scratch.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            seen += 1;
            if seen > KEY_SCAN_MAX_ENTRIES {
                return CloseoutCheck::not_run(
                    "keys",
                    t,
                    format!(
                        "stopped after {KEY_SCAN_MAX_ENTRIES} entries under {}",
                        scratch.display()
                    ),
                    "remove build trees from the temp directory, or pass --scratch <smaller dir>",
                );
            }
            let name = e.file_name().to_string_lossy().into_owned();
            let Ok(m) = fs::symlink_metadata(e.path()) else {
                continue;
            };
            if m.is_dir() {
                if !matches!(
                    name.as_str(),
                    "target" | "node_modules" | "node-compile-cache" | ".git"
                ) {
                    stack.push(e.path());
                }
            } else if m.is_file()
                && m.len() < KEY_SCAN_MAX_BYTES
                && !skip_name(&name)
                && has_private_key(&e.path())
            {
                found.push(e.path().display().to_string());
            }
        }
    }
    if found.is_empty() {
        CloseoutCheck::pass(
            "keys",
            t,
            vec![format!("none found under {}", scratch.display())],
        )
    } else {
        found.sort();
        found.truncate(5);
        CloseoutCheck::outstanding(
            "keys",
            t,
            found,
            "delete the key files, and rotate any key that was real",
        )
    }
}

/// Run `foremain closeout check`.
pub fn run(m: &ArgMatches) -> ExitCode {
    let cmd = "closeout check";
    let repo = match Repo::here(cmd) {
        Ok(r) => r,
        Err(code) => return code,
    };
    let remotes = repo.remotes();
    let remote = remotes.first().cloned();
    let slug = m
        .get_one::<String>("repo")
        .cloned()
        .or_else(|| std::env::var("GH_REPO").ok().filter(|s| !s.is_empty()))
        .or_else(|| remote.as_deref().and_then(|r| repo.slug(r)));
    let (Some(remote), Some(slug)) = (remote, slug) else {
        return refuse(
            cmd,
            "no remote to judge against",
            "a close-out compares local work with a remote trunk and its pull requests",
            "add a remote (git remote add origin <url>), or pass --repo <owner/name>",
        );
    };
    let track = m.get_one::<String>("track").map(String::as_str);
    let trunk = repo.trunk();
    let scratch = m
        .get_one::<String>("scratch")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("TMPDIR").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    let checks = vec![
        check_fetch(&repo, &remote),
        check_worktrees(&repo, &trunk),
        check_uncommitted(&repo),
        check_open_prs(&repo, &slug),
        check_track_branches(&repo, &remote, &trunk, track),
        check_track(&repo, &slug, track),
        check_keys(&scratch),
    ];
    let report = CloseoutReport::new(slug, track.map(str::to_owned), checks);
    if m.get_flag("json") {
        println!(
            "{}",
            serde_json::to_string_pretty(&report).unwrap_or_default()
        );
    } else {
        print!("{}", render(&report));
    }
    if report.clean {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_key_headers() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("k");
        for (text, want) in [
            ("x\n-----BEGIN PRIVATE KEY-----\n", true),
            ("-----BEGIN OPENSSH PRIVATE KEY-----\n", true),
            ("-----BEGIN EC PRIVATE KEY-----\n", true),
            ("-----BEGIN PUBLIC KEY-----\n", false),
            ("  -----BEGIN PRIVATE KEY-----\n", false),
        ] {
            fs::write(&p, text).unwrap();
            assert_eq!(has_private_key(&p), want, "{text}");
        }
    }

    #[test]
    fn key_scan_skips_sources_and_build_dirs() {
        let t = tempfile::tempdir().unwrap();
        let key = ["-----BEGIN ", "PRIVATE KEY-----\n"].concat();
        fs::create_dir(t.path().join("target")).unwrap();
        fs::write(t.path().join("target/k"), &key).unwrap();
        fs::write(t.path().join("doc.md"), &key).unwrap();
        assert_eq!(
            check_keys(t.path()).status,
            foremain_core::closeout::CheckStatus::Pass
        );
        fs::write(t.path().join("id_x"), &key).unwrap();
        let c = check_keys(t.path());
        assert_eq!(c.status, foremain_core::closeout::CheckStatus::Outstanding);
        assert!(c.lines[0].ends_with("id_x"));
    }
}
