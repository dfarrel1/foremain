//! The decisions behind `foremain track`: who owns a track, whether a branch
//! counts as merged, what a released record holds, which tracks are stale.
//!
//! Facts (environment, git output, the current time) come in as arguments;
//! the CLI gathers them. No I/O.

use crate::time::Timestamp;
use crate::track::{Completed, Track};

/// The trailer `track commit` appends to a commit message.
pub fn commit_trailer(name: &str) -> String {
    format!("[track: {name}]")
}

/// The commit message `track commit` writes: the message, a blank line, the
/// trailer, a newline.
pub fn commit_message(msg: &str, name: &str) -> String {
    format!("{msg}\n\n{}\n", commit_trailer(name))
}

/// Reduce an email address to its local part, the handle a team uses for a
/// person: `ada.lovelace@example.com` becomes `ada.lovelace`. A value with no
/// `@`, or with nothing before it, is returned unchanged.
pub fn handle_from_email(v: &str) -> &str {
    match v.find('@') {
        Some(i) if i > 0 => &v[..i],
        _ => v,
    }
}

/// Who holds a track, in this order:
/// 1. `FOREMAIN_OWNER`, then `WORK_OWNER` (read until 1.0);
/// 2. the session: `FOREMAIN_HARNESS` and `FOREMAIN_SESSION_ID` as
///    `<harness>:<id>`, then `AGENT_PROVIDER` and `AGENT_SESSION_ID`
///    (read until 1.0), then `CLAUDE_SESSION_ID` as `claude:<id>`;
/// 3. the local part of git's `user.email`;
/// 4. the host name; otherwise `unknown`.
///
/// Records are committed, so an email address is never recorded whole.
pub fn owner(
    var: &dyn Fn(&str) -> Option<String>,
    git_email: Option<&str>,
    host: Option<&str>,
) -> String {
    let set = |k: &str| var(k).filter(|v| !v.is_empty());
    if let Some(v) = set("FOREMAIN_OWNER").or_else(|| set("WORK_OWNER")) {
        return v;
    }
    for (harness, id) in [
        ("FOREMAIN_HARNESS", "FOREMAIN_SESSION_ID"),
        ("AGENT_PROVIDER", "AGENT_SESSION_ID"),
    ] {
        if let (Some(h), Some(i)) = (set(harness), set(id)) {
            return format!("{h}:{i}");
        }
    }
    if let Some(id) = set("CLAUDE_SESSION_ID") {
        return format!("claude:{id}");
    }
    if let Some(e) = git_email.filter(|e| !e.is_empty()) {
        return handle_from_email(e).to_owned();
    }
    if let Some(h) = host.filter(|h| !h.is_empty()) {
        return h.to_owned();
    }
    "unknown".to_owned()
}

/// Split a comma-separated flag value, dropping empty items.
pub fn split_csv(s: &str) -> Vec<String> {
    s.split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The release merge check's decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeVerdict {
    /// Every commit is on some remote's trunk, or a merged PR exists.
    Pass,
    /// Commits are on no remote's trunk and no override was given.
    Refuse,
    /// Commits are on no remote's trunk; the person released anyway with a
    /// reason, which is recorded.
    AllowUnmerged,
}

/// Decide the merge check from the patch-id check (`unmerged` commits on no
/// remote's trunk), the merged-PR fallback (squash merges defeat patch ids),
/// and an `--allow-unmerged` reason (empty when not given).
pub fn merge_verdict(unmerged: usize, merged_via_pr: bool, allow_reason: &str) -> MergeVerdict {
    if unmerged == 0 || merged_via_pr {
        MergeVerdict::Pass
    } else if allow_reason.is_empty() {
        MergeVerdict::Refuse
    } else {
        MergeVerdict::AllowUnmerged
    }
}

/// The commits `git cherry <upstream> <branch>` reports as not upstream
/// (lines `+ <sha>`).
pub fn parse_cherry(output: &str) -> Vec<String> {
    output
        .lines()
        .filter_map(|l| l.strip_prefix("+ "))
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Put `origin` first, keeping the rest in order.
pub fn origin_first(mut remotes: Vec<String>) -> Vec<String> {
    if let Some(i) = remotes.iter().position(|r| r == "origin") {
        let o = remotes.remove(i);
        remotes.insert(0, o);
    }
    remotes
}

/// The `owner/repo` of a hosted remote URL, for `gh --repo`: `ssh://`,
/// `https://` and scp-style `git@host:owner/repo` URLs, with or without
/// `.git` or a trailing slash. A local path or `file://` URL has none, so
/// the merged-PR check never asks a hosting service about a local remote.
pub fn remote_slug(url: &str) -> Option<String> {
    let url = url.trim();
    let scp_like = url
        .find(':')
        .is_some_and(|c| !url[..c].contains('/') && !url.starts_with('.'));
    let hosted = if url.starts_with("file://") {
        false
    } else {
        url.contains("://") || scp_like
    };
    if !hosted {
        return None;
    }
    let url = url.trim_end_matches('/');
    let url = url.strip_suffix(".git").unwrap_or(url);
    let mut parts = url.rsplit('/');
    let repo = parts.next()?;
    let owner = parts.next()?;
    let owner = owner.rsplit(':').next().unwrap_or(owner);
    if owner.is_empty() || repo.is_empty() || owner.contains('@') {
        return None;
    }
    Some(format!("{owner}/{repo}"))
}

/// Where `track pickup` says the work happens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkPlace {
    /// `master` or `worktree`; empty when git could not tell.
    pub mode: String,
    /// The worktree path relative to the main worktree, or `<master>`.
    pub worktree_path: String,
    /// The branch.
    pub branch: String,
}

/// The `worktree_path` recorded for work in the main worktree.
pub const MASTER_SENTINEL: &str = "<master>";

/// Decide the work place from git facts: whether the current worktree is
/// the main one, the current worktree's path relative to the main one, the
/// current branch, and whether a worktree for this track already exists at
/// `<worktrees_dir>/<name>` on `track/<name>` (given as its relative path).
pub fn work_place(
    is_main: bool,
    relative_toplevel: &str,
    branch: &str,
    canonical_worktree: Option<&str>,
    name: &str,
) -> WorkPlace {
    if is_main {
        if let Some(rel) = canonical_worktree {
            return WorkPlace {
                mode: "worktree".into(),
                worktree_path: rel.into(),
                branch: format!("track/{name}"),
            };
        }
        return WorkPlace {
            mode: "master".into(),
            worktree_path: MASTER_SENTINEL.into(),
            branch: branch.into(),
        };
    }
    WorkPlace {
        mode: "worktree".into(),
        worktree_path: relative_toplevel.into(),
        branch: branch.into(),
    }
}

/// Flags of `track pickup`.
#[derive(Debug, Clone, Default)]
pub struct Pickup {
    /// Comma-separated scope.
    pub scope: String,
    /// ETA.
    pub eta: String,
    /// Note.
    pub note: String,
    /// Comma-separated cross references.
    pub cross_refs: String,
    /// Cluster (kept for records that use it).
    pub cluster: String,
}

/// The record `track pickup` writes.
pub fn picked_up(
    name: &str,
    owner: &str,
    now: Timestamp,
    flags: &Pickup,
    place: &WorkPlace,
    host: &str,
) -> Track {
    Track {
        name: name.into(),
        owner: owner.into(),
        picked_up_at: now,
        last_activity_at: now,
        scope: split_csv(&flags.scope),
        status: "active".into(),
        eta: flags.eta.clone(),
        notes: flags.note.clone(),
        cross_refs: split_csv(&flags.cross_refs),
        cluster: flags.cluster.clone(),
        mode: place.mode.clone(),
        worktree_path: place.worktree_path.clone(),
        branch: place.branch.clone(),
        host: host.into(),
        ..Track::default()
    }
}

/// Flags of `track update`; `None` leaves a field as it is.
#[derive(Debug, Clone, Default)]
pub struct Update {
    /// New status.
    pub status: Option<String>,
    /// New comma-separated scope.
    pub scope: Option<String>,
    /// New note (replaces the old one).
    pub note: Option<String>,
    /// New ETA.
    pub eta: Option<String>,
    /// New cluster; an empty value clears it.
    pub cluster: Option<String>,
}

/// Apply `track update`: activity is bumped; empty values other than the
/// cluster are ignored, as `work` ignores them.
pub fn updated(mut t: Track, now: Timestamp, u: &Update) -> Track {
    t.last_activity_at = now;
    let given = |v: &Option<String>| v.as_deref().filter(|s| !s.is_empty()).map(str::to_owned);
    if let Some(v) = given(&u.status) {
        t.status = v;
    }
    if let Some(v) = given(&u.scope) {
        t.scope = split_csv(&v);
    }
    if let Some(v) = given(&u.note) {
        t.notes = v;
    }
    if let Some(v) = given(&u.eta) {
        t.eta = v;
    }
    if let Some(v) = &u.cluster {
        t.cluster.clone_from(v);
    }
    t
}

/// What `final_commit` holds when a track is released with
/// `--allow-unmerged` and no `--final-commit`.
pub const ABANDONED: &str = "(none \u{2014} abandoned)";

/// The record `track release` writes. `unmerged` and `branch` describe the
/// merge check; the `--allow-unmerged` note is added only when the verdict
/// was [`MergeVerdict::AllowUnmerged`]. Unknown fields of the active record
/// are carried over.
pub fn released(
    t: &Track,
    now: Timestamp,
    final_commit: &str,
    allow_reason: &str,
    verdict: Option<(MergeVerdict, usize, &str)>,
) -> Completed {
    let mut notes = t.notes.clone();
    if let Some((MergeVerdict::AllowUnmerged, n, branch)) = verdict {
        let add = format!(
            "[released --allow-unmerged: {allow_reason}; {n} commit(s) abandoned on {branch}]"
        );
        notes = if notes.is_empty() {
            add
        } else {
            format!("{notes} {add}")
        };
    }
    let final_commit = if final_commit.is_empty() && !allow_reason.is_empty() {
        ABANDONED.to_owned()
    } else {
        final_commit.to_owned()
    };
    Completed {
        name: t.name.clone(),
        owner: t.owner.clone(),
        picked_up_at: t.picked_up_at,
        released_at: now,
        final_commit,
        notes,
        cluster: t.cluster.clone(),
        party: t.party.clone(),
        done_when: t.done_when.clone(),
        extra: t.extra.clone(),
        ..Completed::default()
    }
}

/// Evidence for a done-when item, by kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Evidence {
    /// `ran: <command> -> <output>`.
    Ran,
    /// `test: <name>`.
    Test,
    /// `read: <path>:<line>`: the file must have that line.
    Read { path: String, line: usize },
    /// A code claim (`` code: <path>:<line> `<quote>` <what it does> ``),
    /// checked like `foremain code-claims check`.
    Code(crate::code_claims::Claim),
}

/// What a done-when item's evidence is, or why it is not evidence.
pub fn evidence(text: &str) -> Result<Evidence, String> {
    let t = text.trim();
    if t.is_empty() {
        return Err("no evidence".to_owned());
    }
    if let Some(r) = t.strip_prefix("ran:") {
        return match r.split_once(" -> ") {
            Some((cmd, out)) if !cmd.trim().is_empty() && !out.trim().is_empty() => {
                Ok(Evidence::Ran)
            }
            _ => Err(
                "a ran: line needs the command and its output: ran: <command> -> <output>"
                    .to_owned(),
            ),
        };
    }
    if let Some(r) = t.strip_prefix("test:") {
        return if r.trim().is_empty() {
            Err("a test: line needs the test's name".to_owned())
        } else {
            Ok(Evidence::Test)
        };
    }
    if let Some(r) = t.strip_prefix("read:") {
        return match crate::code_claims::parse_cite(r.trim()) {
            Some((path, start, _)) => Ok(Evidence::Read { path, line: start }),
            None => {
                Err("a read: line needs a repository path and line: read: <path>:<line>".to_owned())
            }
        };
    }
    if t.starts_with("code:") {
        let (claims, bad) = crate::code_claims::parse(t);
        return match (claims.into_iter().next(), bad.into_iter().next()) {
            (Some(c), _) => Ok(Evidence::Code(c)),
            (None, Some(b)) => Err(b.why),
            (None, None) => Err("not a code claim".to_owned()),
        };
    }
    Err("evidence starts with ran:, test:, read: or code:".to_owned())
}

/// The refusal for a release whose done-when items lack evidence; each
/// entry is (item, why).
pub fn evidence_refusal(name: &str, problems: &[(String, String)]) -> String {
    let list = problems
        .iter()
        .map(|(item, why)| format!("    {item}: {why}"))
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "refused: {} done-when item(s) of {name:?} carry no evidence that holds:\n{list}\n  why: releasing marks the work done, and a done-when item with no evidence is a claim nobody checked\n  fix: give each item its evidence, then re-run `foremain track release {name}`:\n       foremain track update {name} --done-when \"<item>\" --evidence \"ran: <command> -> <output>\"\n       (or test: <name>, read: <path>:<line>, or code: <path>:<line> `<code>` <what it does>)",
        problems.len()
    )
}

/// Parse a Go duration (`24h`, `90m`, `1h30m`, `1.5h`, `300ms`): signed
/// decimal numbers with units `ns`, `us`, `µs`, `ms`, `s`, `m`, `h`.
/// Returns whole seconds (fractions truncated toward zero).
pub fn parse_duration(s: &str) -> Option<i64> {
    let (neg, mut rest) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    if rest == "0" {
        return Some(0);
    }
    if rest.is_empty() {
        return None;
    }
    let mut nanos: f64 = 0.0;
    while !rest.is_empty() {
        let num_end = rest
            .find(|c: char| !(c.is_ascii_digit() || c == '.'))
            .unwrap_or(rest.len());
        let num = &rest[..num_end];
        if num.is_empty() || num == "." || num.matches('.').count() > 1 {
            return None;
        }
        let value: f64 = num.parse().ok()?;
        rest = &rest[num_end..];
        let unit_end = rest
            .find(|c: char| c.is_ascii_digit() || c == '.')
            .unwrap_or(rest.len());
        let scale = match &rest[..unit_end] {
            "ns" => 1.0,
            "us" | "\u{b5}s" | "\u{3bc}s" => 1e3,
            "ms" => 1e6,
            "s" => 1e9,
            "m" => 60e9,
            "h" => 3600e9,
            _ => return None,
        };
        rest = &rest[unit_end..];
        nanos += value * scale;
    }
    #[allow(clippy::cast_possible_truncation)]
    let secs = (nanos / 1e9).trunc() as i64;
    Some(if neg { -secs } else { secs })
}

/// A track idle past the threshold.
#[derive(Debug, Clone, PartialEq)]
pub struct Stale {
    /// Track name.
    pub name: String,
    /// Owner.
    pub owner: String,
    /// Last activity.
    pub last_activity_at: Timestamp,
    /// Hours since then.
    pub hours: f64,
}

/// Tracks whose last activity is older than `now - threshold_secs`.
pub fn stale(tracks: &[Track], now: Timestamp, threshold_secs: i64) -> Vec<Stale> {
    let cutoff = now.unix - threshold_secs;
    tracks
        .iter()
        .filter(|t| t.last_activity_at.sort_key() < (cutoff, 0))
        .map(|t| {
            // Idle times are far below 2^52 seconds, so the cast is exact.
            #[allow(clippy::cast_precision_loss)]
            let delta = (now.unix - t.last_activity_at.unix) as f64
                - f64::from(t.last_activity_at.nanos) / 1e9;
            Stale {
                name: t.name.clone(),
                owner: t.owner.clone(),
                last_activity_at: t.last_activity_at,
                hours: delta / 3600.0,
            }
        })
        .collect()
}

/// Filters of `track list`.
#[derive(Debug, Clone, Default)]
pub struct ListFilter {
    /// Exact owner.
    pub owner: Option<String>,
    /// Status prefix (`blocked` matches `blocked:review`).
    pub status: Option<String>,
    /// Exact cluster.
    pub cluster: Option<String>,
}

/// The tracks `track list` shows, oldest pickup first; ties keep file order.
pub fn listed<'a>(tracks: &'a [Track], f: &ListFilter) -> Vec<&'a Track> {
    let mut out: Vec<&Track> = tracks
        .iter()
        .filter(|t| f.owner.as_ref().is_none_or(|o| &t.owner == o))
        .filter(|t| {
            f.status
                .as_ref()
                .is_none_or(|s| t.status.starts_with(s.as_str()))
        })
        .filter(|t| f.cluster.as_ref().is_none_or(|c| &t.cluster == c))
        .collect();
    out.sort_by_key(|t| t.picked_up_at.sort_key());
    out
}

/// The table `track list` prints: a header and one tab-separated row per
/// track, the columns `work list` prints.
pub fn list_table(tracks: &[&Track]) -> String {
    let mut s =
        String::from("TRACK\tOWNER\tSTATUS\tCLUSTER\tPICKED_UP\tLAST_ACTIVITY\tETA\tSCOPE\n");
    for t in tracks {
        s.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            t.name,
            t.owner,
            t.status,
            t.cluster,
            t.picked_up_at.rfc3339_seconds(),
            t.last_activity_at.rfc3339_seconds(),
            t.eta,
            t.scope.join(",")
        ));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evidence_kinds_and_bare_items() {
        assert_eq!(evidence("ran: cargo test -> 12 passed"), Ok(Evidence::Ran));
        assert!(
            evidence("ran: cargo test")
                .unwrap_err()
                .contains("its output")
        );
        assert_eq!(evidence("test: verify::knob"), Ok(Evidence::Test));
        assert_eq!(
            evidence("read: src/a.rs:12"),
            Ok(Evidence::Read {
                path: "src/a.rs".into(),
                line: 12
            })
        );
        assert!(evidence("read: src/a.rs").is_err());
        assert!(matches!(
            evidence("code: src/a.rs:3 `x()` does y"),
            Ok(Evidence::Code(_))
        ));
        assert!(
            evidence("code: src/a.rs:3 does y")
                .unwrap_err()
                .contains("backquotes")
        );
        assert_eq!(evidence("  "), Err("no evidence".to_owned()));
        assert!(
            evidence("it works")
                .unwrap_err()
                .contains("ran:, test:, read: or code:")
        );
        let r = evidence_refusal("t", &[("docs".into(), "no evidence".into())]);
        assert!(
            r.contains("why:") && r.contains("fix:") && r.contains("--evidence"),
            "{r}"
        );
    }

    fn ts(s: &str) -> Timestamp {
        Timestamp::parse(s).unwrap()
    }

    #[test]
    fn handle_from_email_matches_work() {
        for (input, want) in [
            ("ada.lovelace@example.com", "ada.lovelace"),
            ("ada@sub.example.com", "ada"),
            ("already-a-handle", "already-a-handle"),
            ("", ""),
            ("@leading", "@leading"),
        ] {
            assert_eq!(handle_from_email(input), want, "{input:?}");
        }
    }

    #[test]
    fn owner_precedence() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| (*v).to_owned())
            }
        };
        let e = env(&[("WORK_OWNER", "w"), ("FOREMAIN_OWNER", "f")]);
        assert_eq!(owner(&e, Some("x@example.com"), Some("h")), "f");
        let e = env(&[("WORK_OWNER", "w"), ("CLAUDE_SESSION_ID", "s")]);
        assert_eq!(owner(&e, None, None), "w");
        let e = env(&[("FOREMAIN_HARNESS", "codex"), ("FOREMAIN_SESSION_ID", "9")]);
        assert_eq!(owner(&e, Some("x@example.com"), None), "codex:9");
        let e = env(&[("AGENT_PROVIDER", "pi"), ("AGENT_SESSION_ID", "3")]);
        assert_eq!(owner(&e, None, None), "pi:3");
        let e = env(&[("CLAUDE_SESSION_ID", "abc")]);
        assert_eq!(owner(&e, Some("x@example.com"), None), "claude:abc");
        let e = env(&[("WORK_OWNER", "")]);
        assert_eq!(owner(&e, Some("ada@example.com"), Some("h")), "ada");
        assert_eq!(owner(&e, None, Some("host-a")), "host-a");
        assert_eq!(owner(&e, None, None), "unknown");
    }

    #[test]
    fn merge_verdict_table_matches_work() {
        let cases = [
            (0, false, "", MergeVerdict::Pass),
            (6, true, "", MergeVerdict::Pass),
            (6, false, "", MergeVerdict::Refuse),
            (
                6,
                false,
                "abandoned: superseded",
                MergeVerdict::AllowUnmerged,
            ),
            (6, true, "whatever", MergeVerdict::Pass),
            (0, false, "reason", MergeVerdict::Pass),
        ];
        for (n, pr, reason, want) in cases {
            assert_eq!(merge_verdict(n, pr, reason), want, "{n} {pr} {reason:?}");
        }
    }

    #[test]
    fn cherry_lines() {
        assert_eq!(
            parse_cherry("- aaa\n+ bbb\n+ ccc\n\n"),
            vec!["bbb".to_owned(), "ccc".to_owned()]
        );
        assert_eq!(parse_cherry(""), Vec::<String>::new());
    }

    #[test]
    fn slugs_match_work_for_hosted_urls_and_skip_local_paths() {
        for (url, want) in [
            (
                "ssh://git@gh-alias/example-org/project.git",
                Some("example-org/project"),
            ),
            (
                "ssh://git@github.com/mirror-org/project-mirror.git", // no-personal: allow (a remote URL)
                Some("mirror-org/project-mirror"),
            ),
            (
                "git@github.com:example-org/project.git", // no-personal: allow (a remote URL)
                Some("example-org/project"),
            ),
            (
                "https://github.com/example-org/project",
                Some("example-org/project"),
            ),
            (
                "https://github.com/example-org/project/",
                Some("example-org/project"),
            ),
            ("https://example.invalid/a/b.git", Some("a/b")),
            ("git@example.invalid:c/b.git", Some("c/b")), // no-personal: allow (a remote URL)
            ("/tmp/x/primary.git", None),
            ("./mirror.git", None),
            ("file:///tmp/x/primary.git", None),
            ("git@host:repo", None),
        ] {
            assert_eq!(remote_slug(url).as_deref(), want, "{url}");
        }
    }

    #[test]
    fn origin_is_probed_first() {
        assert_eq!(
            origin_first(vec!["primary".into(), "origin".into(), "fork".into()]),
            vec!["origin", "primary", "fork"]
        );
    }

    #[test]
    fn work_place_decisions() {
        let p = work_place(true, "", "main", None, "t");
        assert_eq!(
            (p.mode.as_str(), p.worktree_path.as_str(), p.branch.as_str()),
            ("master", "<master>", "main")
        );
        let p = work_place(true, "", "main", Some(".claude/worktrees/t"), "t");
        assert_eq!(
            (p.mode.as_str(), p.worktree_path.as_str(), p.branch.as_str()),
            ("worktree", ".claude/worktrees/t", "track/t")
        );
        let p = work_place(false, ".claude/worktrees/x", "track/x", None, "t");
        assert_eq!(
            (p.mode.as_str(), p.worktree_path.as_str()),
            ("worktree", ".claude/worktrees/x")
        );
    }

    #[test]
    fn release_notes_and_final_commit() {
        let t = Track {
            name: "t".into(),
            owner: "o".into(),
            notes: "first".into(),
            picked_up_at: ts("2026-05-21T13:00:00Z"),
            ..Track::default()
        };
        let now = ts("2026-05-22T13:00:00Z");
        let c = released(
            &t,
            now,
            "",
            "superseded",
            Some((MergeVerdict::AllowUnmerged, 2, "track/t")),
        );
        assert_eq!(c.final_commit, ABANDONED);
        assert_eq!(
            c.notes,
            "first [released --allow-unmerged: superseded; 2 commit(s) abandoned on track/t]"
        );
        // The default applies whenever a reason is given, as in `work`.
        let c = released(
            &t,
            now,
            "",
            "superseded",
            Some((MergeVerdict::Pass, 0, "track/t")),
        );
        assert_eq!(
            (c.final_commit.as_str(), c.notes.as_str()),
            (ABANDONED, "first")
        );
        let c = released(&t, now, "abc123", "", None);
        assert_eq!((c.final_commit.as_str(), c.released_at), ("abc123", now));
    }

    #[test]
    fn update_ignores_empty_values_but_can_clear_cluster() {
        let t = Track {
            status: "active".into(),
            cluster: "c".into(),
            ..Track::default()
        };
        let now = ts("2026-05-22T13:00:00Z");
        let u = Update {
            status: Some(String::new()),
            note: Some("n".into()),
            cluster: Some(String::new()),
            ..Update::default()
        };
        let t = updated(t, now, &u);
        assert_eq!(
            (t.status.as_str(), t.notes.as_str(), t.cluster.as_str()),
            ("active", "n", "")
        );
        assert_eq!(t.last_activity_at, now);
    }

    #[test]
    fn go_durations() {
        assert_eq!(parse_duration("24h"), Some(86_400));
        assert_eq!(parse_duration("1h30m"), Some(5400));
        assert_eq!(parse_duration("1.5h"), Some(5400));
        assert_eq!(parse_duration("90s"), Some(90));
        assert_eq!(parse_duration("0"), Some(0));
        assert_eq!(parse_duration("-2h"), Some(-7200));
        for bad in ["", "1d", "h", "1", "1..5h", "1hh"] {
            assert_eq!(parse_duration(bad), None, "{bad}");
        }
    }

    #[test]
    fn stale_and_list() {
        let mk = |n: &str, picked: &str, last: &str| Track {
            name: n.into(),
            owner: "o".into(),
            status: "active".into(),
            picked_up_at: ts(picked),
            last_activity_at: ts(last),
            ..Track::default()
        };
        let tracks = vec![
            mk("b", "2026-05-20T00:00:00Z", "2026-05-20T00:00:00Z"),
            mk("a", "2026-05-19T00:00:00Z", "2026-05-21T23:00:00Z"),
        ];
        let now = ts("2026-05-22T00:00:00Z");
        let s = stale(&tracks, now, 86_400);
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].name, "b");
        assert!((s[0].hours - 48.0).abs() < 1e-9);
        let l = listed(&tracks, &ListFilter::default());
        assert_eq!(
            l.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
            ["a", "b"]
        );
        let table = list_table(&l);
        assert!(table.starts_with("TRACK\tOWNER\tSTATUS"));
        assert!(table.contains("a\to\tactive\t\t2026-05-19T00:00:00Z\t2026-05-21T23:00:00Z\t\t\n"));
        let f = ListFilter {
            status: Some("act".into()),
            owner: Some("nobody".into()),
            ..ListFilter::default()
        };
        assert_eq!(listed(&tracks, &f).len(), 0);
    }
}
