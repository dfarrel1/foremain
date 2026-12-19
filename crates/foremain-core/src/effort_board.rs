//! The effort board behind `foremain status efforts` (design 50): every
//! effort of a program, its status derived from artifacts, how long since it
//! last moved, and the evidence that says so.
//!
//! An effort is a row of the program's efforts file (tab-separated: id,
//! owner lane, `open|held|closed`, title, a pattern naming its pull
//! requests, jobs and bus posts). The file's own word is the row's intent;
//! everything else comes from what can be checked: the owner lane's
//! session, the bus posts and pull requests the pattern names. Notes in a
//! title are shown, never read as status (failure catalogue F14, F125).
//!
//! The board groups efforts as the person ordered them: the focus efforts in
//! the configured order, then other open rows, then parked (held) rows, then
//! complete rows at the bottom. Within a group, by priority (`[P<n>]` in the
//! title, lower first; untagged after), then file order.
//!
//! No I/O: the CLI reads the file, the sessions, the bus and the forge.

use std::collections::{BTreeMap, BTreeSet};

use regex::Regex;
use serde::{Deserialize, Serialize};

/// An effort that has not moved for this long is stale (seconds).
pub const STALE_AFTER_SECS: i64 = 3600;
/// Bus posts kept per effort, newest first.
pub const POSTS_KEPT: usize = 5;
/// Pull requests kept per effort, newest first.
pub const PRS_KEPT: usize = 8;

/// The word an efforts file gives a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Intent {
    /// Being worked, or to be worked.
    Open,
    /// Stopped on purpose (parked, or waiting on a decision).
    Held,
    /// Finished.
    Closed,
}

impl Intent {
    fn parse(s: &str) -> Option<Self> {
        match s.trim() {
            "open" => Some(Self::Open),
            "held" => Some(Self::Held),
            "closed" => Some(Self::Closed),
            _ => None,
        }
    }
}

/// One row of an efforts file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EffortRow {
    /// Its id.
    pub id: String,
    /// The lane (session tab, label or bus track) that owns it.
    pub owner: String,
    /// What the file says.
    pub intent: Intent,
    /// Its title, notes included.
    pub title: String,
    /// The pattern naming its jobs, pull requests and bus posts; the id
    /// always matches too.
    pub pattern: String,
    /// `[P<n>]` in the title, when present.
    pub priority: Option<u8>,
    /// Its line in the file, from 1.
    pub line: usize,
}

/// Parse an efforts file. Lines starting with `#` and blank lines are
/// skipped; a line that cannot be read is reported and skipped, so one bad
/// line never hides the others.
pub fn parse(text: &str) -> (Vec<EffortRow>, Vec<String>) {
    let mut rows = Vec::new();
    let mut problems = Vec::new();
    let mut seen = BTreeSet::new();
    for (i, line) in text.lines().enumerate() {
        let n = i + 1;
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() < 4 {
            problems.push(format!("line {n}: {} fields, need at least 4", f.len()));
            continue;
        }
        let id = f[0].trim();
        if id.is_empty() {
            problems.push(format!("line {n}: no id"));
            continue;
        }
        let Some(intent) = Intent::parse(f[2]) else {
            problems.push(format!(
                "line {n}: {id}: state {:?} is not open, held or closed",
                f[2].trim()
            ));
            continue;
        };
        if !seen.insert(id.to_owned()) {
            problems.push(format!("line {n}: {id}: a second row with this id"));
            continue;
        }
        let pattern = f.get(4).map_or("", |p| p.trim()).to_owned();
        if !pattern.is_empty() && Regex::new(&pattern).is_err() {
            problems.push(format!(
                "line {n}: {id}: pattern does not compile; the id alone is matched"
            ));
        }
        rows.push(EffortRow {
            id: id.to_owned(),
            owner: f[1].trim().to_owned(),
            intent,
            title: f[3].trim().to_owned(),
            priority: priority_of(f[3]),
            pattern,
            line: n,
        });
    }
    (rows, problems)
}

fn priority_of(title: &str) -> Option<u8> {
    let i = title.find("[P")?;
    let rest = &title[i + 2..];
    let end = rest.find(']')?;
    rest[..end].parse().ok()
}

/// The matcher of one row: its pattern, or its id alone.
pub(crate) fn matcher(row: &EffortRow) -> Regex {
    let id = regex::escape(&row.id);
    let own = format!(r"(?i)(^|[^A-Za-z0-9-]){id}([^A-Za-z0-9-]|$)");
    if row.pattern.is_empty() {
        return Regex::new(&own).unwrap_or_else(|_| never());
    }
    Regex::new(&format!("{own}|(?:{})", row.pattern))
        .or_else(|_| Regex::new(&own))
        .unwrap_or_else(|_| never())
}

fn never() -> Regex {
    // An empty alternation never matches non-empty text and always compiles.
    Regex::new(r"[^\s\S]").expect("a fixed pattern compiles")
}

/// A focus effort: a name the person gave, and the rows it is made of, in
/// priority order with the other focus efforts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Focus {
    /// Its name.
    pub name: String,
    /// The ids of its rows.
    #[serde(default)]
    pub rows: Vec<String>,
}

/// Where a lane's session is, from the session rows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lane {
    /// The lane's name (tab, label or track).
    pub name: String,
    /// The computer its session runs on.
    pub machine: String,
    /// The session id.
    pub session: String,
    /// `busy`, `idle`, `needs you`, `limit` or `unknown`.
    pub state: String,
    /// What it waits on, when it says.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waits_on: Option<String>,
    /// Last activity (Unix seconds).
    pub active: i64,
}

/// A bus post, as read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Post {
    /// Its id.
    pub id: String,
    /// The bus.
    pub bus: String,
    /// When (Unix seconds).
    pub at: i64,
    /// The sender's track.
    pub track: String,
    /// The sender's session; empty when the post does not say.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub session: String,
    /// Its text.
    pub text: String,
}

/// A pull request, as the forge gives it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pr {
    /// `owner/name`.
    pub repo: String,
    /// Its number.
    pub number: u64,
    /// Its title.
    pub title: String,
    /// Its head branch.
    pub branch: String,
    /// `open`, `merged` or `closed`.
    pub state: String,
    /// `pass`, `fail`, `pending`, `no checks`, or why they were not read.
    pub checks: String,
    /// Last update (Unix seconds).
    pub updated: i64,
    /// Its web page.
    pub url: String,
}

/// Everything read for one board.
#[derive(Debug, Clone, Default)]
pub struct Evidence {
    /// One entry per live session that names a lane.
    pub lanes: Vec<Lane>,
    /// Bus posts, any order.
    pub posts: Vec<Post>,
    /// Pull requests, any order.
    pub prs: Vec<Pr>,
    /// The repositories the pull requests were read from. A bare `#<n>`
    /// names a pull request only when there is one; when this is empty, the
    /// repositories of `prs` count.
    pub repos: Vec<String>,
}

/// An effort's status, derived.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    /// Open, and it moved within [`STALE_AFTER_SECS`] or its lane is busy.
    Active,
    /// Open, nothing moved recently and its lane is not working on it.
    Queued,
    /// Held in the file.
    Held,
    /// Closed in the file.
    Complete,
}

impl Status {
    /// The word shown.
    pub fn word(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Queued => "queued",
            Self::Held => "held",
            Self::Complete => "complete",
        }
    }
}

/// What made an effort move last.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Moved {
    /// When (Unix seconds).
    pub at: i64,
    /// `bus <id>`, `pr <repo>#<n>`, or `lane <name>`.
    pub by: String,
}

/// One row on the board.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Effort {
    /// The row.
    pub row: EffortRow,
    /// Its status.
    pub status: Status,
    /// The newest evidence of movement, when any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub moved: Option<Moved>,
    /// Open or active, and not moved within [`STALE_AFTER_SECS`].
    pub stale: bool,
    /// Its owner lane's sessions.
    pub lanes: Vec<Lane>,
    /// Its pull requests, newest first.
    pub prs: Vec<Pr>,
    /// Its bus posts, newest first.
    pub posts: Vec<Post>,
    /// Its items in the work graph, the zombie hunter, hunger and placement
    /// (`effort_links::attach`); empty when those were not read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<crate::effort_links::Link>,
}

/// A focus effort or a group's entry: one or more rows under one name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// The focus name, or the row id.
    pub name: String,
    /// The combined status.
    pub status: Status,
    /// The newest movement of any row.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub moved: Option<Moved>,
    /// Any open row is stale.
    pub stale: bool,
    /// Its rows.
    pub rows: Vec<Effort>,
    /// Focus ids that name no row in the file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,
}

/// A group of the board.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Group {
    /// `focus`, `open`, `parked` or `complete`.
    pub name: String,
    /// Its entries, in order.
    pub entries: Vec<Entry>,
}

/// The board.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Board {
    /// When it was made (Unix seconds).
    pub at: i64,
    /// The groups, in order: focus, open, parked, complete. Empty groups
    /// are left out.
    pub groups: Vec<Group>,
    /// Lines of the efforts file that could not be read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub problems: Vec<String>,
    /// Linked services that could not be read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unread: Vec<String>,
}

fn lane_matches(lane: &Lane, owner: &str) -> bool {
    !owner.is_empty() && lane.name.eq_ignore_ascii_case(owner)
}

/// Whether a post comes from the row's owner lane: its track is the owner,
/// or its session is a live session of the owner lane (`lanes`, already
/// matched to the owner). A lane whose sessions post with no track, or with
/// another track, still moves its own row.
pub(crate) fn own_post(p: &Post, owner: &str, lanes: &[Lane]) -> bool {
    !owner.is_empty()
        && (p.track.eq_ignore_ascii_case(owner)
            || (!p.session.is_empty()
                && lanes
                    .iter()
                    .any(|l| lane_matches(l, owner) && l.session == p.session)))
}

/// How many repositories the pull requests come from.
pub(crate) fn repo_count(ev: &Evidence) -> usize {
    if ev.repos.is_empty() {
        ev.prs
            .iter()
            .map(|p| p.repo.as_str())
            .collect::<BTreeSet<_>>()
            .len()
    } else {
        ev.repos.len()
    }
}

/// A row's matcher held to the end of the text, for `owner/name#<n>`.
pub(crate) fn at_end(m: &Regex) -> Regex {
    Regex::new(&format!(r"(?:{})\z", m.as_str())).unwrap_or_else(|_| never())
}

/// Whether a row names a pull request: its matcher `m` finds the title or
/// the branch, or `end` (from [`at_end`]) finds `owner/name#<n>` up to its
/// last digit, so `#10` never names 101. A match that leaves the repository
/// out (`#101`) counts only when one repository is read, so the same number
/// in two repositories is never mistaken; `app#101` names it either way.
pub(crate) fn pr_named(m: &Regex, end: &Regex, p: &Pr, one_repo: bool) -> bool {
    if m.is_match(&p.title) || m.is_match(&p.branch) {
        return true;
    }
    let hay = format!("{}#{}", p.repo, p.number);
    end.find(&hay)
        .is_some_and(|f| f.start() < p.repo.len() || one_repo)
}

/// One row with its evidence.
pub fn effort(row: &EffortRow, ev: &Evidence, now: i64) -> Effort {
    let m = matcher(row);
    let lanes: Vec<Lane> = ev
        .lanes
        .iter()
        .filter(|l| lane_matches(l, &row.owner))
        .cloned()
        .collect();
    let mut posts: Vec<Post> = ev
        .posts
        .iter()
        .filter(|p| m.is_match(&p.text))
        .cloned()
        .collect();
    posts.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| a.id.cmp(&b.id)));
    let end = at_end(&m);
    let one_repo = repo_count(ev) == 1;
    let mut prs: Vec<Pr> = ev
        .prs
        .iter()
        .filter(|p| pr_named(&m, &end, p, one_repo))
        .cloned()
        .collect();
    prs.sort_by(|a, b| {
        b.updated
            .cmp(&a.updated)
            .then_with(|| a.number.cmp(&b.number))
    });

    let mut moved: Option<Moved> = None;
    let mut consider = |at: i64, by: String| {
        if at > 0 && moved.as_ref().is_none_or(|m| at > m.at) {
            moved = Some(Moved { at, by });
        }
    };
    // Only the owner lane's own posts move a row: an alert or a question
    // naming a quiet row is shown with it, and leaves it stale (F142).
    if let Some(p) = posts.iter().find(|p| own_post(p, &row.owner, &lanes)) {
        consider(p.at, format!("bus {}", p.id));
    }
    if let Some(p) = prs.first() {
        consider(p.updated, format!("pr {}#{}", p.repo, p.number));
    }
    posts.truncate(POSTS_KEPT);
    prs.truncate(PRS_KEPT);

    let fresh = moved
        .as_ref()
        .is_some_and(|m| now - m.at <= STALE_AFTER_SECS);
    let busy = lanes.iter().any(|l| l.state == "busy");
    let status = match row.intent {
        Intent::Closed => Status::Complete,
        Intent::Held => Status::Held,
        Intent::Open if fresh || busy => Status::Active,
        Intent::Open => Status::Queued,
    };
    Effort {
        stale: row.intent == Intent::Open && !fresh,
        row: row.clone(),
        status,
        moved,
        lanes,
        prs,
        posts,
        links: Vec::new(),
    }
}

fn combine(name: String, rows: Vec<Effort>, missing: Vec<String>) -> Entry {
    let open: Vec<&Effort> = rows
        .iter()
        .filter(|e| e.status != Status::Complete)
        .collect();
    let status = if rows.is_empty() {
        Status::Queued
    } else if open.is_empty() {
        Status::Complete
    } else if open.iter().any(|e| e.status == Status::Active) {
        Status::Active
    } else if open.iter().all(|e| e.status == Status::Held) {
        Status::Held
    } else {
        Status::Queued
    };
    let moved = rows
        .iter()
        .filter_map(|e| e.moved.clone())
        .max_by(|a, b| a.at.cmp(&b.at).then_with(|| b.by.cmp(&a.by)));
    let stale = rows.iter().any(|e| e.stale);
    Entry {
        name,
        status,
        moved,
        stale,
        rows,
        missing,
    }
}

fn order_key(e: &Effort) -> (u8, usize) {
    (e.row.priority.unwrap_or(u8::MAX), e.row.line)
}

/// Build the board.
pub fn board(
    rows: &[EffortRow],
    problems: Vec<String>,
    focus: &[Focus],
    ev: &Evidence,
    now: i64,
) -> Board {
    let by_id: BTreeMap<&str, &EffortRow> = rows.iter().map(|r| (r.id.as_str(), r)).collect();
    let mut in_focus = BTreeSet::new();
    let mut focus_entries = Vec::new();
    let mut complete = Vec::new();
    for f in focus {
        let mut efforts = Vec::new();
        let mut missing = Vec::new();
        for id in &f.rows {
            match by_id.get(id.as_str()) {
                Some(r) if in_focus.insert(r.id.clone()) => efforts.push(effort(r, ev, now)),
                Some(_) => {}
                None => missing.push(id.clone()),
            }
        }
        efforts.sort_by_key(order_key);
        let e = combine(f.name.clone(), efforts, missing);
        if e.status == Status::Complete {
            complete.push(e);
        } else {
            focus_entries.push(e);
        }
    }
    let mut open = Vec::new();
    let mut parked = Vec::new();
    let mut done_rows = Vec::new();
    for r in rows.iter().filter(|r| !in_focus.contains(&r.id)) {
        let e = effort(r, ev, now);
        match e.status {
            Status::Complete => done_rows.push(e),
            Status::Held => parked.push(e),
            Status::Active | Status::Queued => open.push(e),
        }
    }
    let single = |mut v: Vec<Effort>| -> Vec<Entry> {
        v.sort_by_key(order_key);
        v.into_iter()
            .map(|e| combine(e.row.id.clone(), vec![e], Vec::new()))
            .collect()
    };
    complete.extend(single(done_rows));
    let mut groups = Vec::new();
    for (name, entries) in [
        ("focus", focus_entries),
        ("open", single(open)),
        ("parked", single(parked)),
        ("complete", complete),
    ] {
        if !entries.is_empty() {
            groups.push(Group {
                name: name.to_owned(),
                entries,
            });
        }
    }
    Board {
        at: now,
        groups,
        problems,
        unread: Vec::new(),
    }
}

/// The board as text lines: one per entry, with its rows indented under a
/// focus entry that has more than one.
pub fn lines(b: &Board, ago: impl Fn(i64) -> String) -> Vec<String> {
    let mut out = Vec::new();
    for g in &b.groups {
        out.push(format!("{}:", g.name.to_uppercase()));
        for e in &g.entries {
            out.push(format!(
                "  {}",
                entry_line(&e.name, e.status, e.moved.as_ref(), e.stale, &ago)
            ));
            if e.rows.len() > 1 || e.rows.first().is_some_and(|r| r.row.id != e.name) {
                for r in &e.rows {
                    out.push(format!(
                        "    {}",
                        entry_line(&r.row.id, r.status, r.moved.as_ref(), r.stale, &ago)
                    ));
                }
            }
            if !e.missing.is_empty() {
                out.push(format!(
                    "    not in the efforts file: {}",
                    e.missing.join(", ")
                ));
            }
        }
    }
    for p in &b.problems {
        out.push(format!("efforts file {p}"));
    }
    out
}

fn entry_line(
    name: &str,
    status: Status,
    moved: Option<&Moved>,
    stale: bool,
    ago: &impl Fn(i64) -> String,
) -> String {
    let when = match moved {
        Some(m) => format!("last moved {} ago ({})", ago(m.at), m.by),
        None => "never moved".to_owned(),
    };
    let stale = if stale && status != Status::Complete && status != Status::Held {
        " STALE"
    } else {
        ""
    };
    format!("{name}  {}  {when}{stale}", status.word())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_000_000;

    fn file() -> &'static str {
        "# id\towner\tstate\ttitle\tpattern\n\
         A\tlane-a\topen\t[P2] first\talpha|#101\n\
         B\tlane-b\topen\t[P1] second\tbeta\n\
         C\tlane-c\theld\t[PARKED] third\tgamma\n\
         D\tlane-d\tclosed\tfourth\tdelta\n\
         E\tlane-e\topen\tfifth\t\n"
    }

    fn post(id: &str, at: i64, text: &str) -> Post {
        Post {
            id: id.into(),
            bus: "b".into(),
            at,
            track: String::new(),
            session: String::new(),
            text: text.into(),
        }
    }

    fn from(track: &str, p: Post) -> Post {
        Post {
            track: track.into(),
            ..p
        }
    }

    fn pr_in(repo: &str, number: u64, updated: i64) -> Pr {
        Pr {
            repo: repo.into(),
            number,
            title: "t".into(),
            branch: "x".into(),
            state: "open".into(),
            checks: "pass".into(),
            updated,
            url: String::new(),
        }
    }

    #[test]
    fn parse_reads_rows_and_reports_bad_lines_without_hiding_others() {
        let (rows, problems) = parse(&format!(
            "{}X\tw\tmaybe\tt\n\tw\topen\tt\nA\tw\topen\tdup\nshort\n",
            file()
        ));
        assert_eq!(rows.len(), 5);
        assert_eq!(rows[0].priority, Some(2));
        assert_eq!(rows[4].priority, None);
        assert_eq!(problems.len(), 4, "{problems:?}");
        assert!(problems[0].contains("maybe"));
    }

    #[test]
    fn status_is_derived_from_evidence_not_from_the_title() {
        let (rows, _) = parse(file());
        let ev = Evidence {
            posts: vec![
                from("lane-a", post("m1", NOW - 60, "alpha landed")),
                post("m2", NOW - 7200, "beta"),
            ],
            lanes: vec![Lane {
                name: "lane-e".into(),
                machine: "m".into(),
                session: "s".into(),
                state: "busy".into(),
                waits_on: None,
                active: NOW,
            }],
            ..Evidence::default()
        };
        let a = effort(&rows[0], &ev, NOW);
        assert_eq!((a.status, a.stale), (Status::Active, false));
        assert_eq!(a.moved.as_ref().map(|m| m.by.as_str()), Some("bus m1"));
        let b = effort(&rows[1], &ev, NOW);
        assert_eq!((b.status, b.stale), (Status::Queued, true));
        // A busy owner lane is active even with nothing on the bus, but stale.
        let e = effort(&rows[4], &ev, NOW);
        assert_eq!((e.status, e.stale), (Status::Active, true));
        assert_eq!(effort(&rows[2], &ev, NOW).status, Status::Held);
        assert_eq!(effort(&rows[3], &ev, NOW).status, Status::Complete);
    }

    #[test]
    fn the_id_matches_as_a_word_only() {
        let (rows, _) = parse("RMF-CA\tw\topen\tt\t\n");
        let ev = Evidence {
            posts: vec![
                post("1", NOW - 5, "RMF-CA-PORTAL moved"),
                post("2", NOW - 9, "rmf-ca: PR open"),
            ],
            ..Evidence::default()
        };
        let e = effort(&rows[0], &ev, NOW);
        assert_eq!(
            e.posts.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            ["2"]
        );
    }

    #[test]
    fn pull_requests_match_by_number_title_or_branch_and_newest_moves() {
        let (rows, _) = parse(file());
        let pr = |n: u64, title: &str, updated: i64| Pr {
            repo: "o/r".into(),
            number: n,
            title: title.into(),
            branch: "x".into(),
            state: "open".into(),
            checks: "pass".into(),
            updated,
            url: String::new(),
        };
        let ev = Evidence {
            prs: vec![
                pr(101, "unrelated", NOW - 30),
                pr(7, "alpha fix", NOW - 10),
                pr(8, "nope", NOW),
            ],
            posts: vec![from("lane-a", post("m", NOW - 20, "alpha"))],
            ..Evidence::default()
        };
        let a = effort(&rows[0], &ev, NOW);
        assert_eq!(a.prs.iter().map(|p| p.number).collect::<Vec<_>>(), [7, 101]);
        assert_eq!(a.moved.unwrap().by, "pr o/r#7");
    }

    #[test]
    fn only_the_owner_lanes_posts_move_a_row() {
        let (rows, _) = parse(file());
        // A stall alert and a question name row B; neither is its lane.
        let ev = Evidence {
            posts: vec![
                from(
                    "watcher",
                    post("alert", NOW - 10, "STALL: beta unchanged 2h"),
                ),
                from("lead", post("ask", NOW - 20, "why is beta stuck?")),
                from("lane-b", post("own", NOW - 7200, "beta: started")),
            ],
            ..Evidence::default()
        };
        let b = effort(&rows[1], &ev, NOW);
        assert_eq!((b.status, b.stale), (Status::Queued, true));
        assert_eq!(b.moved.as_ref().map(|m| m.by.as_str()), Some("bus own"));
        // The others are shown with the row, newest first.
        assert_eq!(
            b.posts.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            ["alert", "ask", "own"]
        );
        // The owner lane posting moves it, matched without case.
        let mut ev = ev;
        ev.posts
            .push(from("LANE-B", post("now", NOW - 5, "beta: PR open")));
        let b = effort(&rows[1], &ev, NOW);
        assert_eq!((b.status, b.stale), (Status::Active, false));
        assert_eq!(b.moved.unwrap().by, "bus now");
    }

    #[test]
    fn a_post_from_a_live_session_of_the_owner_lane_moves_its_row() {
        let (rows, _) = parse(file());
        let lane = |name: &str, session: &str| Lane {
            name: name.into(),
            machine: "m".into(),
            session: session.into(),
            state: "idle".into(),
            waits_on: None,
            active: NOW - 3600,
        };
        let by = |track: &str, session: &str, id: &str| Post {
            session: session.into(),
            ..from(track, post(id, NOW - 5, "beta: PR open"))
        };
        let moved = |posts: Vec<Post>| {
            let ev = Evidence {
                posts,
                lanes: vec![lane("lane-b", "s-b"), lane("lane-x", "s-x")],
                ..Evidence::default()
            };
            effort(&rows[1], &ev, NOW).moved.map(|m| m.by)
        };
        // The owner lane's session posts with no track, or with another one.
        assert_eq!(
            moved(vec![by("", "s-b", "bare")]).as_deref(),
            Some("bus bare")
        );
        assert_eq!(
            moved(vec![by("other", "s-b", "other")]).as_deref(),
            Some("bus other")
        );
        // Another lane's session, an unknown session or none moves nothing.
        assert_eq!(moved(vec![by("", "s-x", "x")]), None);
        assert_eq!(moved(vec![by("", "s-gone", "gone")]), None);
        assert_eq!(moved(vec![by("", "", "none")]), None);
    }

    #[test]
    fn a_pull_request_number_is_whole_and_belongs_to_its_repository() {
        let row = |pattern: &str| parse(&format!("R\tw\topen\tt\t{pattern}\n")).0.remove(0);
        let numbers = |pattern: &str, ev: &Evidence| {
            effort(&row(pattern), ev, NOW)
                .prs
                .iter()
                .map(|p| format!("{}#{}", p.repo, p.number))
                .collect::<Vec<_>>()
        };
        let one = Evidence {
            prs: vec![pr_in("o/app", 101, NOW), pr_in("o/app", 10, NOW - 1)],
            repos: vec!["o/app".into()],
            ..Evidence::default()
        };
        // One repository: a bare number names it, and only as a whole number.
        assert_eq!(numbers("#101", &one), ["o/app#101"]);
        assert_eq!(numbers("#10", &one), ["o/app#10"]);
        assert_eq!(numbers("#10|#101", &one), ["o/app#101", "o/app#10"]);
        // Two repositories sharing number 101: a bare number names neither,
        // the qualified pattern names its own.
        let two = Evidence {
            prs: vec![pr_in("o/app", 101, NOW), pr_in("o/web", 101, NOW - 1)],
            repos: vec!["o/app".into(), "o/web".into()],
            ..Evidence::default()
        };
        assert_eq!(numbers("#101", &two), Vec::<String>::new());
        assert_eq!(numbers("app#101", &two), ["o/app#101"]);
        assert_eq!(numbers("o/web#101", &two), ["o/web#101"]);
        // Without the repositories given, those of the pull requests count.
        let unsaid = Evidence {
            repos: Vec::new(),
            ..two
        };
        assert_eq!(numbers("#101", &unsaid), Vec::<String>::new());
    }

    #[test]
    fn board_groups_focus_open_parked_complete_and_orders_by_priority() {
        let (rows, problems) = parse(file());
        let focus = vec![
            Focus {
                name: "Second".into(),
                rows: vec!["B".into(), "Z".into()],
            },
            Focus {
                name: "Done".into(),
                rows: vec!["D".into()],
            },
        ];
        let b = board(&rows, problems, &focus, &Evidence::default(), NOW);
        let names: Vec<(&str, Vec<&str>)> = b
            .groups
            .iter()
            .map(|g| {
                (
                    g.name.as_str(),
                    g.entries.iter().map(|e| e.name.as_str()).collect(),
                )
            })
            .collect();
        assert_eq!(
            names,
            [
                ("focus", vec!["Second"]),
                ("open", vec!["A", "E"]),
                ("parked", vec!["C"]),
                ("complete", vec!["Done"]),
            ]
        );
        assert_eq!(b.groups[0].entries[0].missing, ["Z"]);
        let text = lines(&b, |_| "1m".into());
        assert_eq!(text[0], "FOCUS:");
        assert!(
            text[1].starts_with("  Second  queued  never moved STALE"),
            "{text:?}"
        );
        assert!(
            text.iter()
                .any(|l| l.contains("not in the efforts file: Z"))
        );
    }
}
