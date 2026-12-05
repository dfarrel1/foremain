//! Continuity through disruption (design 36): the session ledger, the
//! restore plan, the resume preamble, work-in-progress refs and the
//! reboot-cleared path check.
//!
//! The ledger is desired state: which sessions should be running, where,
//! under which account, from which brief, with which loop and watchers.
//! Hooks and launchers write it; `foremain continuity restore` reads it.
//! Everything here is pure: the CLI gathers facts and acts.

use std::collections::{BTreeMap, BTreeSet};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The bus topic ledger entries travel on.
pub const TOPIC: &str = "continuity";

/// Schema version of [`Entry`].
pub const SCHEMA_VERSION: u32 = 1;

/// The ref prefix work-in-progress checkpoints are pushed under.
pub const WIP_REF_PREFIX: &str = "refs/foremain/wip/";

/// Where worktrees go instead of a reboot-cleared folder.
pub const SAFE_WORKTREE_ROOT: &str = "~/.cache/foremain/worktrees";

/// A session's role. Restore starts coordinators first, then leads, then
/// everyone else, so the sessions that direct others are back to direct
/// them.
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum Role {
    /// Directs other sessions across a program.
    Coordinator,
    /// Leads a group of workers.
    Lead,
    /// Reviews other sessions' work.
    Reviewer,
    /// Does one lane of work.
    #[default]
    Worker,
}

impl Role {
    /// Parse a role name.
    pub fn parse(s: &str) -> Option<Role> {
        match s.trim().to_ascii_lowercase().as_str() {
            "coordinator" | "coord" => Some(Role::Coordinator),
            "lead" => Some(Role::Lead),
            "reviewer" => Some(Role::Reviewer),
            "worker" | "lane" => Some(Role::Worker),
            _ => None,
        }
    }

    /// Its name.
    pub fn name(self) -> &'static str {
        match self {
            Role::Coordinator => "coordinator",
            Role::Lead => "lead",
            Role::Reviewer => "reviewer",
            Role::Worker => "worker",
        }
    }
}

/// Whether an entry still wants its session running.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum EntryState {
    /// Should be running; restore brings it back.
    #[default]
    Active,
    /// Closed out or ended by a person; restore leaves it.
    Closed,
}

/// A long run a session started (a timed bench run, a cloud job): enough
/// to resume or restart it after a disruption.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Run {
    /// The run's id (a job name, a bench run id).
    pub id: String,
    /// What it is, one line.
    #[serde(default)]
    pub what: String,
    /// The last phase it reached.
    #[serde(default)]
    pub phase: String,
    /// The command that picks it up where it stopped, when it can.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume: Option<String>,
    /// The command that starts it again from the beginning.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restart: Option<String>,
    /// Where its output and records go (a log, a job folder).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record: Option<String>,
    /// `running`, `done` or `failed`.
    #[serde(default = "running")]
    pub state: String,
    /// When it started (RFC 3339).
    #[serde(default)]
    pub started: String,
    /// When it last changed (RFC 3339).
    #[serde(default)]
    pub updated: String,
}

fn running() -> String {
    "running".into()
}

/// One ledger entry: a session that should be running.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Entry {
    /// `continuity-entry`.
    #[serde(default = "schema_name")]
    pub schema: String,
    /// [`SCHEMA_VERSION`].
    #[serde(default = "schema_version")]
    pub schema_version: u32,
    /// The harness's session id.
    pub session_id: String,
    /// `claude-code`, `codex`.
    pub harness: String,
    /// The computer it runs on.
    pub machine: String,
    /// The harness config directory it runs under (`CLAUDE_CONFIG_DIR`),
    /// which is its account on a computer with one sign-in per directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_dir: Option<String>,
    /// The account's short name, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// The folder it runs in.
    pub cwd: String,
    /// The main checkout of the repository `cwd` is in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// The repository's `origin` URL.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,
    /// The branch checked out in `cwd`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// `cwd` is a linked worktree (not the main checkout).
    #[serde(default)]
    pub worktree: bool,
    /// Its role; restore order follows it.
    #[serde(default)]
    pub role: Role,
    /// Who it reports to (a session id) or who owns it (a person).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// The brief file it was started from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brief: Option<String>,
    /// Its name or tab title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Where it runs: `tmux:<session>:<window>` or `iterm:<tab name>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal: Option<String>,
    /// Its self-paced loop: the interval (`20m`) or `dynamic`, and the
    /// prompt it loops on after a tab.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loop_cadence: Option<String>,
    /// Background watchers it had armed, one command or description each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub watchers: Vec<String>,
    /// What it was doing, one line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doing: Option<String>,
    /// Its next step, one line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_step: Option<String>,
    /// Long runs it started.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runs: Vec<Run>,
    /// Active or closed.
    #[serde(default)]
    pub state: EntryState,
    /// Why it closed, when it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed_reason: Option<String>,
    /// When it was first recorded (RFC 3339).
    #[serde(default)]
    pub since: String,
    /// When it last changed (RFC 3339). The latest wins when copies meet.
    #[serde(default)]
    pub updated: String,
}

fn schema_name() -> String {
    "continuity-entry".into()
}

fn schema_version() -> u32 {
    SCHEMA_VERSION
}

/// A partial change to an entry: every `Some` field replaces the entry's.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Update {
    /// Harness.
    pub harness: Option<String>,
    /// Config directory.
    pub config_dir: Option<String>,
    /// Account name.
    pub account: Option<String>,
    /// Folder.
    pub cwd: Option<String>,
    /// Main checkout.
    pub repo: Option<String>,
    /// Origin URL.
    pub remote: Option<String>,
    /// Branch.
    pub branch: Option<String>,
    /// Linked worktree.
    pub worktree: Option<bool>,
    /// Role.
    pub role: Option<Role>,
    /// Owner.
    pub owner: Option<String>,
    /// Brief file.
    pub brief: Option<String>,
    /// Name.
    pub name: Option<String>,
    /// Terminal.
    pub terminal: Option<String>,
    /// Loop cadence; `Some("")` clears it.
    pub loop_cadence: Option<String>,
    /// Watchers; `Some(vec![])` clears them.
    pub watchers: Option<Vec<String>>,
    /// What it is doing.
    pub doing: Option<String>,
    /// Next step.
    pub next_step: Option<String>,
}

fn set<T: PartialEq + Clone>(slot: &mut T, v: Option<&T>, changed: &mut bool) {
    if let Some(v) = v
        && slot != v
    {
        *slot = v.clone();
        *changed = true;
    }
}

fn set_opt(slot: &mut Option<String>, v: Option<&String>, changed: &mut bool) {
    if let Some(v) = v {
        let want = (!v.is_empty()).then(|| v.clone());
        if *slot != want {
            *slot = want;
            *changed = true;
        }
    }
}

impl Entry {
    /// A new active entry.
    pub fn new(session_id: &str, harness: &str, machine: &str, cwd: &str, now: &str) -> Entry {
        Entry {
            schema: schema_name(),
            schema_version: SCHEMA_VERSION,
            session_id: session_id.into(),
            harness: harness.into(),
            machine: machine.into(),
            cwd: cwd.into(),
            since: now.into(),
            updated: now.into(),
            ..Entry::default()
        }
    }

    /// Apply `u`; true when anything changed. A closed entry that is
    /// updated is active again (the session came back).
    pub fn apply(&mut self, u: &Update, now: &str) -> bool {
        let mut c = false;
        set(&mut self.harness, u.harness.as_ref(), &mut c);
        set_opt(&mut self.config_dir, u.config_dir.as_ref(), &mut c);
        set_opt(&mut self.account, u.account.as_ref(), &mut c);
        set(&mut self.cwd, u.cwd.as_ref(), &mut c);
        set_opt(&mut self.repo, u.repo.as_ref(), &mut c);
        set_opt(&mut self.remote, u.remote.as_ref(), &mut c);
        set_opt(&mut self.branch, u.branch.as_ref(), &mut c);
        set(&mut self.worktree, u.worktree.as_ref(), &mut c);
        set(&mut self.role, u.role.as_ref(), &mut c);
        set_opt(&mut self.owner, u.owner.as_ref(), &mut c);
        set_opt(&mut self.brief, u.brief.as_ref(), &mut c);
        set_opt(&mut self.name, u.name.as_ref(), &mut c);
        set_opt(&mut self.terminal, u.terminal.as_ref(), &mut c);
        set_opt(&mut self.loop_cadence, u.loop_cadence.as_ref(), &mut c);
        set(&mut self.watchers, u.watchers.as_ref(), &mut c);
        set_opt(&mut self.doing, u.doing.as_ref(), &mut c);
        set_opt(&mut self.next_step, u.next_step.as_ref(), &mut c);
        if self.state == EntryState::Closed {
            self.state = EntryState::Active;
            self.closed_reason = None;
            c = true;
        }
        if c {
            self.updated = now.into();
        }
        c
    }

    /// Close the entry: restore leaves it.
    pub fn close(&mut self, reason: &str, now: &str) {
        self.state = EntryState::Closed;
        self.closed_reason = Some(reason.into());
        self.updated = now.into();
    }

    /// Record a long run's start or progress; `done`/`failed` end it.
    pub fn record_run(&mut self, run: Run, now: &str) {
        if let Some(r) = self.runs.iter_mut().find(|r| r.id == run.id) {
            if !run.what.is_empty() {
                r.what = run.what;
            }
            if !run.phase.is_empty() {
                r.phase = run.phase;
            }
            if run.resume.is_some() {
                r.resume = run.resume;
            }
            if run.restart.is_some() {
                r.restart = run.restart;
            }
            if run.record.is_some() {
                r.record = run.record;
            }
            r.state = run.state;
            r.updated = now.into();
        } else {
            let mut run = run;
            if run.started.is_empty() {
                run.started = now.into();
            }
            run.updated = now.into();
            self.runs.push(run);
        }
        // Keep the open runs and the last five ended ones.
        let ended: Vec<usize> = self
            .runs
            .iter()
            .enumerate()
            .filter(|(_, r)| r.state != "running")
            .map(|(i, _)| i)
            .collect();
        if ended.len() > 5 {
            let drop: BTreeSet<usize> = ended[..ended.len() - 5].iter().copied().collect();
            let mut i = 0;
            self.runs.retain(|_| {
                let keep = !drop.contains(&i);
                i += 1;
                keep
            });
        }
        self.updated = now.into();
    }

    /// The runs still in flight.
    pub fn open_runs(&self) -> impl Iterator<Item = &Run> {
        self.runs.iter().filter(|r| r.state == "running")
    }

    /// The key copies of this entry meet on.
    pub fn key(&self) -> (String, String) {
        (self.machine.clone(), self.session_id.clone())
    }
}

/// Every machine's ledger: the latest copy of each entry.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ledger {
    /// By (machine, session id).
    pub entries: BTreeMap<(String, String), Entry>,
}

impl Ledger {
    /// Take `e` when it is newer than the copy held (RFC 3339 times in UTC
    /// compare as text; a tie keeps the copy held).
    pub fn fold(&mut self, e: Entry) {
        let k = e.key();
        match self.entries.get(&k) {
            Some(held) if held.updated >= e.updated => {}
            _ => {
                self.entries.insert(k, e);
            }
        }
    }

    /// The active entries for `machine`.
    pub fn active_on<'a>(&'a self, machine: &'a str) -> impl Iterator<Item = &'a Entry> + 'a {
        self.entries
            .values()
            .filter(move |e| e.machine == machine && e.state == EntryState::Active)
    }

    /// The active entries per machine.
    pub fn by_machine(&self) -> BTreeMap<String, Vec<&Entry>> {
        let mut out: BTreeMap<String, Vec<&Entry>> = BTreeMap::new();
        for e in self
            .entries
            .values()
            .filter(|e| e.state == EntryState::Active)
        {
            out.entry(e.machine.clone()).or_default().push(e);
        }
        out
    }
}

/// One step of a restore.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Running already, or cannot be restored here: why.
    Skip {
        /// Session id.
        session_id: String,
        /// Why.
        why: String,
    },
    /// Recreate the worktree at `path` from `branch` (pushed) in `repo`.
    Worktree {
        /// Session id it is for.
        session_id: String,
        /// The main checkout.
        repo: String,
        /// The worktree folder.
        path: String,
        /// The branch to check out.
        branch: String,
        /// The session's checkpoint ref, applied on top when it exists.
        wip_ref: String,
    },
    /// Resume the session.
    Resume(Box<Entry>),
}

/// Facts about this computer the plan needs.
pub trait Facts {
    /// The folder exists.
    fn exists(&self, path: &str) -> bool;
    /// The session is running on this computer now.
    fn running(&self, session_id: &str) -> bool;
    /// Seconds since the session last wrote to its transcript, when known.
    fn idle_secs(&self, _session_id: &str) -> Option<i64> {
        None
    }
}

/// The restore plan for `machine`: every active entry that is not running,
/// coordinators first, then leads, reviewers and workers; within a role the
/// most recently updated first. A missing worktree on a branch is recreated
/// before its session resumes; a missing folder that cannot be recreated is
/// skipped with the reason, and so is a session idle longer than
/// `max_idle_secs`: it is reopened by hand with `sessions open`.
pub fn plan(
    ledger: &Ledger,
    machine: &str,
    facts: &dyn Facts,
    max_idle_secs: Option<i64>,
) -> Vec<Step> {
    let mut want: Vec<&Entry> = ledger.active_on(machine).collect();
    want.sort_by(|a, b| {
        a.role
            .cmp(&b.role)
            .then_with(|| b.updated.cmp(&a.updated))
            .then_with(|| a.session_id.cmp(&b.session_id))
    });
    let mut out = Vec::new();
    for e in want {
        if facts.running(&e.session_id) {
            out.push(Step::Skip {
                session_id: e.session_id.clone(),
                why: "running".into(),
            });
            continue;
        }
        if let (Some(max), Some(idle)) = (max_idle_secs, facts.idle_secs(&e.session_id))
            && idle > max
        {
            out.push(Step::Skip {
                session_id: e.session_id.clone(),
                why: format!(
                    "idle {} hours, over the {}-hour limit; reopen it by hand with foremain sessions open",
                    idle / 3600,
                    max / 3600
                ),
            });
            continue;
        }
        if !crate::recover::RESUMABLE.contains(&e.harness.as_str()) {
            out.push(Step::Skip {
                session_id: e.session_id.clone(),
                why: format!(
                    "a {} session cannot be resumed by id (foremAIn resumes {})",
                    e.harness,
                    crate::recover::RESUMABLE.join(" and ")
                ),
            });
            continue;
        }
        if !facts.exists(&e.cwd) {
            match (&e.repo, &e.branch, e.worktree) {
                (Some(repo), Some(branch), true) if facts.exists(repo) && branch != "HEAD" => {
                    out.push(Step::Worktree {
                        session_id: e.session_id.clone(),
                        repo: repo.clone(),
                        path: e.cwd.clone(),
                        branch: branch.clone(),
                        wip_ref: wip_ref(&e.session_id),
                    });
                }
                _ => {
                    out.push(Step::Skip {
                        session_id: e.session_id.clone(),
                        why: format!(
                            "its folder {} is gone and there is no pushed branch to recreate it from",
                            e.cwd
                        ),
                    });
                    continue;
                }
            }
        }
        out.push(Step::Resume(Box::new(e.clone())));
    }
    out
}

/// The ref a session's work-in-progress checkpoint is pushed to.
pub fn wip_ref(session_id: &str) -> String {
    let safe: String = session_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    format!("{WIP_REF_PREFIX}{safe}")
}

/// The text a resumed session is started with.
pub fn preamble(e: &Entry, now: &str) -> String {
    let mut s = format!(
        "foremAIn continuity restore, {now}: this computer ({}) restarted or this session's terminal closed, and `foremain sessions restore` resumed you from the session ledger.",
        e.machine
    );
    let mut lines: Vec<String> = Vec::new();
    if let Some(d) = &e.doing {
        lines.push(format!("You were doing: {d}"));
    }
    if let Some(n) = &e.next_step {
        lines.push(format!("Your next step: {n}"));
    }
    if let Some(b) = &e.brief {
        lines.push(format!("Your brief: {b} (read it again if you need it)."));
    }
    if let Some(o) = &e.owner {
        lines.push(format!("You report to: {o}."));
    }
    if let Some(l) = &e.loop_cadence {
        lines.push(format!(
            "You ran a /loop ({l}). Its wake-ups died with the process: re-arm it now with the same prompt and cadence."
        ));
    }
    if !e.watchers.is_empty() {
        lines.push(format!(
            "Background watchers you had armed died with the process; re-arm each: {}",
            e.watchers.join(" | ")
        ));
    }
    let open: Vec<&Run> = e.open_runs().collect();
    if !open.is_empty() {
        let runs: Vec<String> = open
            .iter()
            .map(|r| {
                let mut t = format!("{} ({}) reached '{}'", r.id, r.what, r.phase);
                if let Some(c) = &r.resume {
                    t.push_str(&format!("; resume: {c}"));
                }
                if let Some(c) = &r.restart {
                    t.push_str(&format!("; restart: {c}"));
                }
                if let Some(c) = &r.record {
                    t.push_str(&format!("; record: {c}"));
                }
                t
            })
            .collect();
        lines.push(format!(
            "Long runs in flight when it stopped; check each and resume or restart it: {}",
            runs.join(" | ")
        ));
    }
    lines.push(format!(
        "If your worktree was recreated, your uncommitted work is on {} (git checkout {} -- . to take it back). Check what survived: PRs and their CI, worktrees, jobs, the bus. Then continue from your next step.",
        wip_ref(&e.session_id),
        wip_ref(&e.session_id)
    ));
    for l in lines {
        s.push('\n');
        s.push_str(&l);
    }
    s
}

/// The operating system a path check is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    /// macOS.
    Mac,
    /// Linux and the rest.
    Linux,
}

impl Os {
    /// This build's.
    pub fn this() -> Os {
        if cfg!(target_os = "macos") {
            Os::Mac
        } else {
            Os::Linux
        }
    }
}

/// Why `path` is a folder a reboot empties, or `None` when it survives.
/// `tmpdir` is `$TMPDIR` (on macOS a per-user folder under `/var/folders`).
pub fn reboot_cleared(path: &str, os: Os, tmpdir: Option<&str>) -> Option<String> {
    let p = path.trim_end_matches('/');
    let under = |root: &str| p == root || p.starts_with(&format!("{root}/"));
    let mut roots: Vec<&str> = vec!["/tmp", "/run", "/dev/shm"];
    if os == Os::Mac {
        roots.extend(["/private/tmp", "/private/var/folders", "/var/folders"]);
    }
    if let Some(root) = roots.into_iter().find(|r| under(r)) {
        return Some(format!(
            "{root} is emptied when the computer restarts (and by periodic cleanup)"
        ));
    }
    if let Some(t) = tmpdir
        .map(|t| t.trim_end_matches('/'))
        .filter(|t| !t.is_empty())
        && under(t)
    {
        return Some(format!(
            "$TMPDIR ({t}) is emptied when the computer restarts (and by periodic cleanup)"
        ));
    }
    None
}

/// The refusal text for a worktree under a reboot-cleared folder.
pub fn worktree_refusal(path: &str, why: &str) -> String {
    let leaf = path
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or("wt");
    format!(
        "refused: a worktree at {path}: {why}, so its uncommitted work and any session working in it are lost.\nfix: put it under {SAFE_WORKTREE_ROOT}/{leaf}"
    )
}

/// The folder a `git worktree add` command line creates, when it is one.
pub fn worktree_add_path(argv: &[&str]) -> Option<String> {
    let i = argv.iter().position(|a| *a == "worktree")?;
    if argv.get(i + 1) != Some(&"add") {
        return None;
    }
    let mut rest = argv[i + 2..].iter();
    while let Some(a) = rest.next() {
        match *a {
            "-b" | "-B" | "--reason" => {
                rest.next();
            }
            a if a.starts_with('-') => {}
            a => return Some(a.to_owned()),
        }
    }
    None
}

/// Every `git worktree add` folder in a shell command line, split on the
/// usual separators.
pub fn worktree_adds_in(command: &str) -> Vec<String> {
    command
        .split(['\n', ';', '&', '|'])
        .filter_map(|part| {
            let words: Vec<&str> = part.split_whitespace().collect();
            let g = words
                .iter()
                .position(|w| *w == "git" || w.ends_with("/git"))?;
            // Skip `-C <dir>` and other leading git options.
            let mut v: Vec<&str> = vec!["git"];
            let mut it = words[g + 1..].iter();
            while let Some(w) = it.next() {
                if *w == "-C" || *w == "-c" {
                    it.next();
                    continue;
                }
                v.push(w);
            }
            worktree_add_path(&v)
        })
        .collect()
}

/// Hook end reasons that mean a person ended the session on purpose; a
/// restart kills a session without one of these.
pub const PERSON_ENDED: &[&str] = &["prompt_input_exit", "logout", "clear"];

#[cfg(test)]
mod tests {
    use super::*;

    struct F {
        dirs: BTreeSet<String>,
        live: BTreeSet<String>,
    }
    impl Facts for F {
        fn exists(&self, p: &str) -> bool {
            self.dirs.contains(p)
        }
        fn running(&self, s: &str) -> bool {
            self.live.contains(s)
        }
    }

    fn e(id: &str, role: Role, updated: &str) -> Entry {
        let mut e = Entry::new(
            id,
            "claude-code",
            "wh",
            &format!("/w/{id}"),
            "2026-12-04T10:00:00Z",
        );
        e.role = role;
        e.updated = updated.into();
        e
    }

    struct Idle(i64);
    impl Facts for Idle {
        fn exists(&self, _: &str) -> bool {
            true
        }
        fn running(&self, _: &str) -> bool {
            false
        }
        fn idle_secs(&self, _: &str) -> Option<i64> {
            Some(self.0)
        }
    }

    #[test]
    fn plan_leaves_a_long_idle_session_to_a_person() {
        let mut ledger = Ledger::default();
        ledger.fold(e("old", Role::Worker, "2026-12-01T12:00:00Z"));
        let steps = plan(&ledger, "wh", &Idle(100 * 3600), Some(72 * 3600));
        assert!(
            matches!(&steps[..], [Step::Skip { why, .. }] if why.contains("idle 100 hours, over the 72-hour limit"))
        );
        let steps = plan(&ledger, "wh", &Idle(3600), Some(72 * 3600));
        assert!(matches!(&steps[..], [Step::Resume(_)]));
        assert!(matches!(
            &plan(&ledger, "wh", &Idle(100 * 3600), None)[..],
            [Step::Resume(_)]
        ));
    }

    #[test]
    fn plan_puts_coordinators_first_and_skips_running() {
        let mut l = Ledger::default();
        l.fold(e("w1", Role::Worker, "2026-12-04T12:00:00Z"));
        l.fold(e("c1", Role::Coordinator, "2026-12-04T09:00:00Z"));
        l.fold(e("l1", Role::Lead, "2026-12-04T11:00:00Z"));
        l.fold(e("w2", Role::Worker, "2026-12-04T13:00:00Z"));
        let f = F {
            dirs: ["/w/w1", "/w/c1", "/w/l1", "/w/w2"]
                .map(String::from)
                .into(),
            live: ["w1".to_owned()].into(),
        };
        let ids: Vec<String> = plan(&l, "wh", &f, None)
            .into_iter()
            .map(|s| match s {
                Step::Resume(e) => format!("resume {}", e.session_id),
                Step::Skip { session_id, why } => format!("skip {session_id} {why}"),
                Step::Worktree { session_id, .. } => format!("wt {session_id}"),
            })
            .collect();
        assert_eq!(
            ids,
            ["resume c1", "resume l1", "resume w2", "skip w1 running"]
        );
    }

    #[test]
    fn plan_recreates_a_missing_worktree_from_its_branch_or_says_why_not() {
        let mut ledger = Ledger::default();
        let mut on_branch = e("a", Role::Worker, "2026-12-04T12:00:00Z");
        on_branch.repo = Some("/src/r".into());
        on_branch.branch = Some("track/x".into());
        on_branch.worktree = true;
        let mut detached = e("b", Role::Worker, "2026-12-04T11:00:00Z");
        detached.repo = Some("/src/r".into());
        detached.branch = Some("HEAD".into());
        detached.worktree = true;
        ledger.fold(on_branch);
        ledger.fold(detached);
        let facts = F {
            dirs: ["/src/r".to_owned()].into(),
            live: BTreeSet::new(),
        };
        let steps = plan(&ledger, "wh", &facts, None);
        assert!(
            matches!(&steps[0], Step::Worktree { branch, path, wip_ref, .. }
            if branch == "track/x" && path == "/w/a" && wip_ref == "refs/foremain/wip/a")
        );
        assert!(matches!(&steps[1], Step::Resume(x) if x.session_id == "a"));
        assert!(matches!(&steps[2], Step::Skip { why, .. } if why.contains("no pushed branch")));
        assert_eq!(steps.len(), 3);
    }

    #[test]
    fn plan_leaves_closed_entries_and_other_machines() {
        let mut l = Ledger::default();
        let mut c = e("c", Role::Worker, "2026-12-04T12:00:00Z");
        c.close("closed out", "2026-12-04T12:00:01Z");
        l.fold(c);
        let mut o = e("o", Role::Worker, "2026-12-04T12:00:00Z");
        o.machine = "laptop".into();
        l.fold(o);
        let f = F {
            dirs: BTreeSet::new(),
            live: BTreeSet::new(),
        };
        assert_eq!(plan(&l, "wh", &f, None).len(), 0);
        assert_eq!(l.by_machine().keys().collect::<Vec<_>>(), ["laptop"]);
    }

    #[test]
    fn fold_keeps_the_newest_copy() {
        let mut l = Ledger::default();
        let mut new = e("a", Role::Worker, "2026-12-04T12:00:00Z");
        new.next_step = Some("new".into());
        let mut old = e("a", Role::Worker, "2026-12-04T11:00:00Z");
        old.next_step = Some("old".into());
        l.fold(new);
        l.fold(old);
        assert_eq!(
            l.entries.values().next().unwrap().next_step.as_deref(),
            Some("new")
        );
    }

    #[test]
    fn apply_reports_change_reopens_and_clears_with_empty() {
        let mut x = e("a", Role::Worker, "t0");
        x.loop_cadence = Some("20m".into());
        let u = Update {
            loop_cadence: Some(String::new()),
            ..Update::default()
        };
        assert!(x.apply(&u, "t1"));
        assert_eq!(x.loop_cadence, None);
        assert!(!x.apply(&u, "t2"));
        assert_eq!(x.updated, "t1");
        x.close("person ended it", "t3");
        assert!(x.apply(&Update::default(), "t4"));
        assert_eq!(x.state, EntryState::Active);
    }

    #[test]
    fn runs_update_in_place_and_ended_ones_are_trimmed() {
        let mut x = e("a", Role::Worker, "t0");
        x.record_run(
            Run {
                id: "bench-1".into(),
                what: "C1 timed run".into(),
                phase: "boot".into(),
                state: "running".into(),
                ..Run::default()
            },
            "t1",
        );
        x.record_run(
            Run {
                id: "bench-1".into(),
                phase: "measure".into(),
                resume: Some("bench resume bench-1".into()),
                state: "running".into(),
                ..Run::default()
            },
            "t2",
        );
        assert_eq!(x.runs.len(), 1);
        assert_eq!(x.runs[0].what, "C1 timed run");
        assert_eq!(x.runs[0].phase, "measure");
        assert_eq!(x.runs[0].started, "t1");
        for i in 0..7 {
            x.record_run(
                Run {
                    id: format!("j{i}"),
                    state: "done".into(),
                    ..Run::default()
                },
                "t3",
            );
        }
        assert_eq!(x.runs.len(), 6);
        assert_eq!(x.open_runs().count(), 1);
    }

    #[test]
    fn preamble_carries_next_step_loop_watchers_and_runs() {
        let mut x = e("abc", Role::Worker, "t0");
        x.next_step = Some("merge #12 on green".into());
        x.loop_cadence = Some("dynamic: /babysit".into());
        x.watchers = vec!["tail -F ~/inbox/x/run.log".into()];
        x.record_run(
            Run {
                id: "job-7".into(),
                what: "founder".into(),
                phase: "phase 19".into(),
                restart: Some("submit job-8".into()),
                state: "running".into(),
                ..Run::default()
            },
            "t1",
        );
        let p = preamble(&x, "2026-12-04T18:00:00Z");
        assert!(p.contains("Your next step: merge #12 on green"));
        assert!(p.contains("re-arm it now"));
        assert!(p.contains("tail -F ~/inbox/x/run.log"));
        assert!(p.contains("job-7 (founder) reached 'phase 19'; restart: submit job-8"));
        assert!(p.contains("refs/foremain/wip/abc"));
    }

    #[test]
    fn reboot_cleared_paths() {
        assert!(reboot_cleared("/tmp/x", Os::Linux, None).is_some());
        assert!(reboot_cleared("/tmp", Os::Linux, None).is_some());
        assert!(reboot_cleared("/tmpfoo/x", Os::Linux, None).is_none());
        assert!(reboot_cleared("/private/tmp/x", Os::Mac, None).is_some());
        assert!(reboot_cleared("/var/folders/ab/T/x", Os::Mac, None).is_some());
        assert!(reboot_cleared("~/.cache/foremain/worktrees/x", Os::Linux, None).is_none());
        assert!(reboot_cleared("/scratch/t/x", Os::Linux, Some("/scratch/t/")).is_some());
        let r = worktree_refusal("/tmp/a/b/wt1", "why");
        assert!(r.contains("fix: put it under ~/.cache/foremain/worktrees/wt1"));
    }

    #[test]
    fn worktree_add_paths_from_command_lines() {
        assert_eq!(
            worktree_adds_in("cd x && git -C /r worktree add -b track/a /tmp/wt origin/main"),
            ["/tmp/wt"]
        );
        assert_eq!(
            worktree_adds_in("git worktree add --detach /tmp/a; git worktree add ~/w HEAD"),
            ["/tmp/a", "~/w"]
        );
        assert_eq!(worktree_adds_in("git worktree list").len(), 0);
        assert_eq!(worktree_adds_in("echo git worktree").len(), 0);
    }

    #[test]
    fn wip_ref_is_a_safe_ref_name() {
        assert_eq!(wip_ref("a b/c"), "refs/foremain/wip/a-b-c");
    }

    #[test]
    fn role_order_and_parse() {
        assert!(Role::Coordinator < Role::Lead && Role::Lead < Role::Worker);
        assert_eq!(Role::parse("Coord"), Some(Role::Coordinator));
        assert_eq!(Role::parse("x"), None);
    }
}
