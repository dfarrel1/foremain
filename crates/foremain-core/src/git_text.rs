//! Parsers for the text `git`, `gh` and `lsof` print. No I/O: the CLI runs
//! the programs (through `foremain-git`) and hands their output here.

use serde::Serialize;

/// One entry of `git worktree list --porcelain`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorktreeEntry {
    /// Absolute path of the worktree.
    pub path: String,
    /// Commit checked out, when git printed one.
    pub head: Option<String>,
    /// Branch name without `refs/heads/`; `None` when detached or bare.
    pub branch: Option<String>,
    /// The repository's bare entry.
    pub bare: bool,
    /// `Some(reason)` when locked; the reason may be empty.
    pub locked: Option<String>,
}

/// Parse `git worktree list --porcelain`. The first entry is the main
/// worktree.
pub fn parse_worktree_list(text: &str) -> Vec<WorktreeEntry> {
    let mut out = Vec::new();
    let mut cur: Option<WorktreeEntry> = None;
    for line in text.lines() {
        if line.is_empty() {
            if let Some(e) = cur.take() {
                out.push(e);
            }
            continue;
        }
        if let Some(p) = line.strip_prefix("worktree ") {
            if let Some(e) = cur.take() {
                out.push(e);
            }
            cur = Some(WorktreeEntry {
                path: p.to_owned(),
                ..WorktreeEntry::default()
            });
            continue;
        }
        let Some(e) = cur.as_mut() else { continue };
        if let Some(h) = line.strip_prefix("HEAD ") {
            e.head = Some(h.to_owned());
        } else if let Some(b) = line.strip_prefix("branch ") {
            e.branch = Some(b.strip_prefix("refs/heads/").unwrap_or(b).to_owned());
        } else if line == "bare" {
            e.bare = true;
        } else if line == "locked" {
            e.locked = Some(String::new());
        } else if let Some(r) = line.strip_prefix("locked ") {
            e.locked = Some(r.to_owned());
        }
    }
    if let Some(e) = cur {
        out.push(e);
    }
    out
}

/// What `git status --porcelain --ignored -z` reports for a worktree.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct StatusSummary {
    /// Tracked files with staged or unstaged changes (including deletions
    /// and renames).
    pub changed: Vec<String>,
    /// Untracked, not ignored.
    pub untracked: Vec<String>,
    /// Ignored by `.gitignore` or `info/exclude`; exist only in this tree.
    pub ignored: Vec<String>,
}

impl StatusSummary {
    /// Nothing changed, nothing untracked (ignored files are counted apart).
    pub fn is_clean(&self) -> bool {
        self.changed.is_empty() && self.untracked.is_empty()
    }
}

/// Parse `git status --porcelain --ignored -z`.
pub fn parse_status_z(text: &str) -> StatusSummary {
    let mut s = StatusSummary::default();
    let mut parts = text.split('\0');
    while let Some(entry) = parts.next() {
        if entry.len() < 4 {
            continue;
        }
        let (code, path) = entry.split_at(3);
        let path = path.to_owned();
        match &code[..2] {
            "??" => s.untracked.push(path),
            "!!" => s.ignored.push(path),
            xy => {
                // A rename or copy is followed by its original path.
                if xy.starts_with('R') || xy.starts_with('C') {
                    parts.next();
                }
                s.changed.push(path);
            }
        }
    }
    s
}

/// Count the `+` lines of `git cherry <upstream> <head>`: commits whose
/// patch is not in the upstream.
pub fn cherry_unmerged(text: &str) -> usize {
    text.lines().filter(|l| l.starts_with("+ ")).count()
}

/// `owner/name` from a remote URL (`https://host/o/n.git`, `git@host:o/n`,
/// a local path). `None` when the URL has fewer than two path parts.
pub fn slug_from_url(url: &str) -> Option<String> {
    let u = url.trim().trim_end_matches('/');
    let u = u.strip_suffix(".git").unwrap_or(u);
    let mut parts = u.rsplit(['/', ':']).filter(|p| !p.is_empty());
    let name = parts.next()?;
    let owner = parts.next()?;
    Some(format!("{owner}/{name}"))
}

/// One process and its current directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcCwd {
    /// Process id.
    pub pid: String,
    /// Command name.
    pub comm: String,
    /// Current directory.
    pub cwd: String,
}

/// Parse `lsof -a -d cwd -Fpcn` output.
pub fn parse_lsof_cwds(text: &str) -> Vec<ProcCwd> {
    let (mut pid, mut comm) = (String::new(), String::new());
    let mut out = Vec::new();
    for line in text.lines() {
        if let Some(p) = line.strip_prefix('p') {
            p.clone_into(&mut pid);
            comm.clear();
        } else if let Some(c) = line.strip_prefix('c') {
            c.clone_into(&mut comm);
        } else if let Some(n) = line.strip_prefix('n') {
            out.push(ProcCwd {
                pid: pid.clone(),
                comm: comm.clone(),
                cwd: n.to_owned(),
            });
        }
    }
    out
}

/// The processes whose current directory is `dir` or below it, as
/// `pid(command)`.
pub fn cwds_under(procs: &[ProcCwd], dir: &str) -> Vec<String> {
    let prefix = format!("{}/", dir.trim_end_matches('/'));
    procs
        .iter()
        .filter(|p| format!("{}/", p.cwd).starts_with(&prefix))
        .map(|p| format!("{}({})", p.pid, p.comm))
        .collect()
}

/// A UTC timestamp `YYYYMMDDTHHMMSSZ` for `secs` since the Unix epoch.
pub fn utc_stamp(secs: u64) -> String {
    let days = secs / 86_400;
    let rem = secs % 86_400;
    let (y, m, d) = civil_from_days(i64::try_from(days).unwrap_or(i64::MAX));
    format!(
        "{y:04}{m:02}{d:02}T{:02}{:02}{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

/// Days since 1970-01-01 to a proleptic Gregorian date (H. Hinnant's
/// algorithm).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = u32::try_from(doy - (153 * mp + 2) / 5 + 1).unwrap_or(1);
    let m = u32::try_from(if mp < 10 { mp + 3 } else { mp - 9 }).unwrap_or(1);
    (if m <= 2 { y + 1 } else { y }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worktree_list_with_detached_locked_and_bare() {
        let t = "worktree /r\nHEAD aaa\nbranch refs/heads/main\n\n\
                 worktree /r/wt/a\nHEAD bbb\nbranch refs/heads/track/a\nlocked\n\n\
                 worktree /r/wt/b\nHEAD ccc\ndetached\nlocked moving disks\n\n\
                 worktree /bare\nbare\n";
        let e = parse_worktree_list(t);
        assert_eq!(e.len(), 4);
        assert_eq!(e[0].branch.as_deref(), Some("main"));
        assert_eq!(e[1].branch.as_deref(), Some("track/a"));
        assert_eq!(e[1].locked.as_deref(), Some(""));
        assert_eq!(e[2].branch, None);
        assert_eq!(e[2].head.as_deref(), Some("ccc"));
        assert_eq!(e[2].locked.as_deref(), Some("moving disks"));
        assert!(e[3].bare);
    }

    #[test]
    fn status_z_sorts_changes_untracked_ignored_and_renames() {
        let t = " M a.txt\0R  new.txt\0old.txt\0?? u.txt\0!! .env\0!! target/\0D  gone\0";
        let s = parse_status_z(t);
        assert_eq!(s.changed, vec!["a.txt", "new.txt", "gone"]);
        assert_eq!(s.untracked, vec!["u.txt"]);
        assert_eq!(s.ignored, vec![".env", "target/"]);
        assert!(!s.is_clean());
        assert!(parse_status_z("!! x\0").is_clean());
        assert!(parse_status_z("").is_clean());
    }

    #[test]
    fn cherry_counts_plus_lines() {
        assert_eq!(cherry_unmerged("+ a\n- b\n+ c\n"), 2);
        assert_eq!(cherry_unmerged(""), 0);
    }

    #[test]
    fn slugs() {
        assert_eq!(
            slug_from_url("git@example.com:some-org/some-repo.git").as_deref(),
            Some("some-org/some-repo")
        );
        assert_eq!(
            slug_from_url("https://github.com/o/n.git/").as_deref(),
            Some("o/n")
        );
        assert_eq!(
            slug_from_url("/tmp/x/close.origin.git").as_deref(),
            Some("x/close.origin")
        );
        assert_eq!(slug_from_url("solo"), None);
    }

    #[test]
    fn lsof_matches_dir_and_below_only() {
        let t = "p1\ncbash\nn/r/wt/a\np2\ncvim\nn/r/wt/a/src\np3\ncsh\nn/r/wt/ab\n";
        assert_eq!(
            cwds_under(&parse_lsof_cwds(t), "/r/wt/a"),
            vec!["1(bash)", "2(vim)"]
        );
    }

    #[test]
    fn utc_stamps() {
        assert_eq!(utc_stamp(0), "19700101T000000Z");
        assert_eq!(utc_stamp(951_782_400), "20000229T000000Z");
        assert_eq!(utc_stamp(1_798_761_599), "20261231T235959Z");
    }
}
