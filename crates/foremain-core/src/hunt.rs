//! The zombie hunter's rules (design 49): work that looks alive and is not.
//!
//! Each kind has one rule, a pure function over facts the CLI gathers:
//! session rows and the ledger, terminal windows, recorded processes,
//! claims, leases, lock files and stall notices. A rule returns a
//! [`Finding`] with the facts it matched, its cause, and what a clean would
//! do; the hunter never matches by pattern, so each finding names one
//! session, window, pid, claim, lease, file or record.
//!
//! [`idle`] is the one rule for idle sessions that goldilocks' idle step
//! shares (49.2), so a session is never stopped by one and spared by the
//! other.

use std::collections::{BTreeMap, BTreeSet};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::session_view::{Row, View, ago};
use crate::track_rules::parse_duration;

/// A finding's kind (49.2, 49.3).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// A session's wait ended and it stayed idle since.
    WaitedPastArrival,
    /// An idle session that holds open work.
    IdleWithWork,
    /// An idle session with no wait and no open work.
    IdleUnowned,
    /// A window foremAIn opened that now runs only a shell.
    EmptyWindow,
    /// A process tied to a session that outlived it.
    OrphanProcess,
    /// A claim whose holder session is gone.
    StaleClaim,
    /// A lease whose holder machine shows no session for the lane.
    LeaseWithoutSession,
    /// A lock file whose process is dead.
    DeadLock,
    /// A stall notice or registry record whose session is gone.
    GoneOwnerRow,
}

impl Kind {
    /// Every kind, in the order `hunt` lists them.
    pub const ALL: [Kind; 9] = [
        Kind::WaitedPastArrival,
        Kind::IdleWithWork,
        Kind::IdleUnowned,
        Kind::EmptyWindow,
        Kind::OrphanProcess,
        Kind::StaleClaim,
        Kind::LeaseWithoutSession,
        Kind::DeadLock,
        Kind::GoneOwnerRow,
    ];

    /// Its name, as `--kind` takes it.
    pub fn name(self) -> &'static str {
        match self {
            Kind::WaitedPastArrival => "waited-past-arrival",
            Kind::IdleWithWork => "idle-with-work",
            Kind::IdleUnowned => "idle-unowned",
            Kind::EmptyWindow => "empty-window",
            Kind::OrphanProcess => "orphan-process",
            Kind::StaleClaim => "stale-claim",
            Kind::LeaseWithoutSession => "lease-without-session",
            Kind::DeadLock => "dead-lock",
            Kind::GoneOwnerRow => "gone-owner-row",
        }
    }

    /// The kind a name names.
    pub fn parse(s: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.name() == s.trim())
    }

    /// Goldilocks' card for an idle-session kind (49.2).
    pub fn card(self) -> Option<&'static str> {
        match self {
            Kind::WaitedPastArrival => Some("wake"),
            Kind::IdleWithWork => Some("hand off"),
            Kind::IdleUnowned => Some("stop"),
            _ => None,
        }
    }
}

/// One zombie, with its evidence and its cause (49.4, 49.6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Finding {
    /// Its kind.
    pub kind: Kind,
    /// The one thing it names: a session id, `tmux:<session>:<window>`,
    /// `pid <n>`, a claim key, a lane, a path, a notice key.
    pub subject: String,
    /// The machine it is on.
    pub machine: String,
    /// The facts the rule matched.
    pub evidence: Vec<String>,
    /// The cause's source, normalised ([`source_of`]): the lane, role,
    /// brief, run or track that produced it.
    pub source: String,
    /// What a clean would do (49.4 step 3).
    pub clean: String,
    /// What a clean resets, when anything (49.4 step 4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset: Option<String>,
}

impl Finding {
    /// Its cause: kind and source, as the trend counts it (49.5).
    pub fn cause(&self) -> String {
        format!("{} · {}", self.kind.name(), self.source)
    }
}

/// Section `hunt` of the user config (49.7).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct HuntConfig {
    /// The keeper runs a dry run every 10 minutes.
    pub keeper: bool,
    /// Kinds the keeper cleans without asking.
    pub auto: Vec<String>,
    /// Idle time before a session is considered; `hunger.idle_after` when
    /// unset, else 2h.
    pub idle_after: Option<String>,
    /// Idle time after a wait ended before `waited-past-arrival`.
    pub wake_after: String,
    /// Time an emptied window stays before `empty-window`.
    pub empty_after: String,
    /// Time after its session ended before a process is `orphan-process`.
    pub orphan_after: String,
    /// How long a process record outlives its session.
    pub orphan_keep: String,
    /// Time a claim's holder is gone before `stale-claim`.
    pub gone_after: String,
    /// Time after a lease is taken or transferred in which its lane is
    /// still starting.
    pub start_window: String,
    /// How often a cause recurs in `recur_days` before it is proposed.
    pub recur_count: u32,
    /// The window for `recur_count`, in days.
    pub recur_days: u32,
}

impl Default for HuntConfig {
    fn default() -> Self {
        Self {
            keeper: false,
            auto: Vec::new(),
            idle_after: None,
            wake_after: "15m".into(),
            empty_after: "30m".into(),
            orphan_after: "10m".into(),
            orphan_keep: "7d".into(),
            gone_after: "30m".into(),
            start_window: "15m".into(),
            recur_count: 3,
            recur_days: 7,
        }
    }
}

/// The hunt's durations in seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Times {
    /// `idle_after`.
    pub idle_after: i64,
    /// `wake_after`.
    pub wake_after: i64,
    /// `empty_after`.
    pub empty_after: i64,
    /// `orphan_after`.
    pub orphan_after: i64,
    /// `orphan_keep`.
    pub orphan_keep: i64,
    /// `gone_after`.
    pub gone_after: i64,
    /// `start_window`.
    pub start_window: i64,
}

impl Default for Times {
    fn default() -> Self {
        HuntConfig::default()
            .times(None)
            .expect("the defaults are durations")
    }
}

/// `7d` and the durations [`parse_duration`] reads.
fn secs(s: &str) -> Option<i64> {
    let t = s.trim();
    if let Some(d) = t.strip_suffix('d') {
        return d.parse::<i64>().ok().filter(|n| *n > 0).map(|n| n * 86_400);
    }
    parse_duration(t).filter(|n| *n > 0)
}

impl HuntConfig {
    /// The durations, each checked; `hunger_idle` is `hunger.idle_after`,
    /// used when `idle_after` is unset. The first bad value is named.
    pub fn times(&self, hunger_idle: Option<&str>) -> Result<Times, String> {
        let get = |key: &str, v: &str| {
            secs(v)
                .ok_or_else(|| format!("hunt.{key}: {v:?} is not a duration such as 10m, 2h or 7d"))
        };
        let idle = match (&self.idle_after, hunger_idle) {
            (Some(v), _) => get("idle_after", v)?,
            (None, Some(h)) => secs(h).ok_or_else(|| {
                format!("hunger.idle_after: {h:?} is not a duration such as 45m or 2h")
            })?,
            (None, None) => 7200,
        };
        if let Some(k) = self.auto.iter().find(|k| Kind::parse(k).is_none()) {
            return Err(format!(
                "hunt.auto: {k:?} is not a kind; the kinds are {}",
                Kind::ALL.map(Kind::name).join(", ")
            ));
        }
        Ok(Times {
            idle_after: idle,
            wake_after: get("wake_after", &self.wake_after)?,
            empty_after: get("empty_after", &self.empty_after)?,
            orphan_after: get("orphan_after", &self.orphan_after)?,
            orphan_keep: get("orphan_keep", &self.orphan_keep)?,
            gone_after: get("gone_after", &self.gone_after)?,
            start_window: get("start_window", &self.start_window)?,
        })
    }
}

/// A source without its per-run suffix (49.5): the file stem of a path,
/// then trailing `-` parts that are numbers or ids dropped, so
/// `review-3772` and `briefs/review-3801.md` are both `review`.
pub fn source_of(s: &str) -> String {
    let base = s.trim().rsplit('/').next().unwrap_or("");
    let stem = base
        .strip_suffix(".md")
        .or_else(|| base.strip_suffix(".txt"))
        .unwrap_or(base);
    let mut parts: Vec<&str> = stem.split('-').collect();
    while parts.len() > 1 && parts.last().is_some_and(|p| run_suffix(p)) {
        parts.pop();
    }
    let out = parts.join("-");
    if out.is_empty() {
        "unknown".to_owned()
    } else {
        out
    }
}

fn run_suffix(p: &str) -> bool {
    !p.is_empty()
        && (p.bytes().all(|b| b.is_ascii_digit())
            || (p.len() >= 6
                && p.bytes().all(|b| b.is_ascii_hexdigit())
                && p.bytes().any(|b| b.is_ascii_digit())))
}

/// Shells a pane falls back to when its agent exits.
const SHELLS: &[&str] = &[
    "bash", "sh", "zsh", "dash", "ksh", "mksh", "ash", "fish", "tcsh", "csh", "nu", "login",
];

/// The command is a shell (`-bash` included).
pub fn is_shell(command: &str) -> bool {
    SHELLS.contains(&command.trim().trim_start_matches('-'))
}

// ------------------------------------------------------------ idle sessions

/// What foremAIn knows about one session besides its row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionFacts {
    /// foremAIn started it (49.1): its ledger entry names a brief or an
    /// owner, or a lease names it. The reason, when it is.
    pub started_by: Option<String>,
    /// Its open work besides the row's `holds`: a lease that names it, a
    /// `dag.graphs` node that names it as owner, uncommitted changes.
    pub work: Vec<String>,
    /// Who its work goes to: the ledger's `owner`, else the lane's lead.
    pub owner: Option<String>,
    /// The cause's source, before [`source_of`].
    pub source: String,
}

/// Where an idle session stands under the rule of 49.2.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Idle {
    /// Not considered: busy, asking, a person's own, or not idle long.
    NotConsidered,
    /// A declared wait is still live: left alone.
    Waiting(String),
    /// A finding of one of the three idle kinds.
    Found(Finding),
}

/// The one rule for idle sessions (49.2), shared with goldilocks' idle
/// step. A foremAIn-started session idle at its prompt for `idle_after`
/// is, by the first outcome that matches: left alone while a wait is
/// live; `waited-past-arrival` when a wait ended and it stayed idle
/// `wake_after`; `idle-with-work` when it holds open work; else
/// `idle-unowned`.
pub fn idle(r: &Row, f: &SessionFacts, t: &Times, now: i64) -> Idle {
    if r.state != View::Idle {
        return Idle::NotConsidered;
    }
    let Some(started) = &f.started_by else {
        return Idle::NotConsidered;
    };
    let last = r.active.max(r.spoke);
    if last <= 0 || now - last < t.idle_after {
        return Idle::NotConsidered;
    }
    if let Some(w) = r.waits.iter().find(|w| w.dead.is_none()) {
        return Idle::Waiting(w.on.clone());
    }
    let mut evidence = vec![
        format!("foremAIn started it: {started}"),
        format!(
            "idle at its prompt {} (since {})",
            ago(now, last),
            crate::session::rfc3339(last)
        ),
    ];
    let source = source_of(&f.source);
    let base = |kind: Kind, evidence: Vec<String>, clean: String, reset: Option<String>| {
        Idle::Found(Finding {
            kind,
            subject: r.session_id.clone(),
            machine: r.machine.clone(),
            evidence,
            source: source.clone(),
            clean,
            reset,
        })
    };
    if let Some(w) = r.waits.iter().find(|w| w.dead.is_some())
        && now - last >= t.wake_after
    {
        evidence.push(format!(
            "its wait on {} ended: {}",
            w.on,
            w.dead.as_deref().unwrap_or("")
        ));
        return base(
            Kind::WaitedPastArrival,
            evidence,
            format!(
                "one bus message to session {} naming the wait that ended and its result; the session is not ended",
                r.session_id
            ),
            None,
        );
    }
    let work: Vec<String> = r
        .holds
        .iter()
        .cloned()
        .chain(f.work.iter().cloned())
        .collect();
    if !work.is_empty() {
        evidence.push(format!("open work: {}", work.join("; ")));
        let to = f.owner.as_deref().unwrap_or("its lane's lead");
        return base(
            Kind::IdleWithWork,
            evidence,
            format!(
                "checkpoint its uncommitted work and unpushed commits to refs/foremain/wip/{} and push them, then one bus message to {to} naming the work to pick up; the session is not ended",
                r.session_id
            ),
            None,
        );
    }
    evidence.push("no live or ended wait, no open work".into());
    base(
        Kind::IdleUnowned,
        evidence,
        "end the session (/exit), after reading its open work again just before".into(),
        None,
    )
}

// ------------------------------------------------------------ windows

/// A terminal window and what is known of who opened it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Window {
    /// `tmux:<session>:<window>`.
    pub target: String,
    /// Its foreground command.
    pub command: String,
    /// Its folder.
    pub path: String,
    /// The ledger entry or lane that names it: who opened it. None for a
    /// window foremAIn did not open.
    pub opened_by: Option<String>,
    /// A live session of that entry or lane runs.
    pub session_live: bool,
    /// When that session was last seen (Unix seconds); 0 when unknown.
    pub last_seen: i64,
    /// Open work in its folder.
    pub work: Vec<String>,
    /// The cause's source, before [`source_of`].
    pub source: String,
}

/// `empty-window` (49.3).
pub fn empty_window(w: &Window, machine: &str, t: &Times, now: i64) -> Option<Finding> {
    let by = w.opened_by.as_deref()?;
    if w.session_live || !is_shell(&w.command) || w.last_seen <= 0 {
        return None;
    }
    if now - w.last_seen < t.empty_after {
        return None;
    }
    let mut evidence = vec![
        format!("opened for {by}"),
        format!("runs {} in {}", w.command, w.path),
        format!("its session was last seen {} ago", ago(now, w.last_seen)),
    ];
    let clean = if w.work.is_empty() {
        format!("close window {}", w.target)
    } else {
        evidence.push(format!("open work in its folder: {}", w.work.join("; ")));
        format!(
            "hand off: checkpoint and push the work in {}, then one bus message to its owner; the window stays",
            w.path
        )
    };
    Some(Finding {
        kind: Kind::EmptyWindow,
        subject: w.target.clone(),
        machine: machine.to_owned(),
        evidence,
        source: source_of(&w.source),
        clean,
        reset: None,
    })
}

// ------------------------------------------------------------ processes

/// A process tied to a session, as the keeper recorded it
/// (`hunt/procs.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ProcRecord {
    /// Its pid.
    pub pid: i64,
    /// Its start time, in clock ticks since boot (Linux) or Unix seconds.
    pub start: u64,
    /// Its command line, cut to 200 characters.
    pub command: String,
    /// The session it is tied to.
    pub session: String,
    /// When it was first recorded (Unix seconds).
    pub seen: i64,
    /// When its session was last seen live (Unix seconds).
    pub session_seen: i64,
}

/// The process table file (`hunt/procs.json`): the records by pid.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ProcTable {
    /// Always 1.
    #[serde(default = "one")]
    pub schema_version: u32,
    /// The records, by pid.
    #[serde(default)]
    pub procs: BTreeMap<i64, ProcRecord>,
}

fn one() -> u32 {
    1
}

/// A live process this pass saw, with the session its environment ties it
/// to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveProc {
    /// Its pid.
    pub pid: i64,
    /// Its start time.
    pub start: u64,
    /// Its command line.
    pub command: String,
    /// `FOREMAIN_SESSION` in its environment.
    pub session: String,
}

impl ProcTable {
    /// Fold one pass into the table: add or refresh each tied process,
    /// mark the sessions in `live` seen now, and drop records whose
    /// session was last seen more than `keep` ago or whose pid now belongs
    /// to another process.
    pub fn fold(
        &mut self,
        seen: &[LiveProc],
        live: &dyn Fn(&str) -> bool,
        start_of: &dyn Fn(i64) -> Option<u64>,
        now: i64,
        keep: i64,
    ) {
        for p in seen {
            let e = self.procs.entry(p.pid).or_insert_with(|| ProcRecord {
                pid: p.pid,
                start: p.start,
                command: crate::session_view::clip(&p.command, 200).to_owned(),
                session: p.session.clone(),
                seen: now,
                session_seen: now,
            });
            if e.start != p.start || e.session != p.session {
                *e = ProcRecord {
                    pid: p.pid,
                    start: p.start,
                    command: crate::session_view::clip(&p.command, 200).to_owned(),
                    session: p.session.clone(),
                    seen: now,
                    session_seen: now,
                };
            }
        }
        for r in self.procs.values_mut() {
            if live(&r.session) {
                r.session_seen = now;
            }
        }
        self.procs.retain(|pid, r| {
            now - r.session_seen <= keep && start_of(*pid).is_none_or(|s| s == r.start)
        });
    }
}

/// Why a process is never an orphan, when it is exempt (49.3): foremAIn's
/// own programs; a process whose cgroup leaf is a `.service` unit (a
/// `.scope`, such as a tmux pane's, is not); one the session declared it
/// keeps.
pub fn exempt(command: &str, cgroup: Option<&str>, kept: bool) -> Option<String> {
    if kept {
        return Some("its session declared it keeps it (--keep)".into());
    }
    let prog = command
        .split_whitespace()
        .next()
        .unwrap_or("")
        .rsplit('/')
        .next()
        .unwrap_or("");
    if matches!(prog, "foremain" | "abusd" | "foremain-worker") {
        return Some(format!("{prog} is foremAIn's own"));
    }
    let leaf = cgroup.and_then(cgroup_leaf)?;
    leaf.ends_with(".service")
        .then(|| format!("it runs in service unit {leaf}"))
}

/// The last unit of a `/proc/<pid>/cgroup` text: the leaf of its v2 path
/// (`0::/user.slice/.../app.slice/x.service` is `x.service`).
pub fn cgroup_leaf(text: &str) -> Option<&str> {
    let line = text
        .lines()
        .find(|l| l.starts_with("0::"))
        .or_else(|| text.lines().next())?;
    let path = line.splitn(3, ':').nth(2)?;
    path.trim().rsplit('/').find(|p| !p.is_empty())
}

/// `orphan-process` (49.3): a recorded process alive after its session
/// ended, for `orphan_after`, not exempt. `alive_start` is the pid's start
/// time now, when it lives; `exempt_why` is [`exempt`]'s answer.
pub fn orphan(
    r: &ProcRecord,
    session_live: bool,
    alive_start: Option<u64>,
    exempt_why: Option<&str>,
    machine: &str,
    t: &Times,
    now: i64,
) -> Option<Finding> {
    if session_live || exempt_why.is_some() || alive_start != Some(r.start) {
        return None;
    }
    if now - r.session_seen < t.orphan_after {
        return None;
    }
    Some(Finding {
        kind: Kind::OrphanProcess,
        subject: format!("pid {}", r.pid),
        machine: machine.to_owned(),
        evidence: vec![
            format!("tied to session {} by FOREMAIN_SESSION", r.session),
            format!(
                "its session was last seen live {} ago",
                ago(now, r.session_seen)
            ),
            format!(
                "still running, start time {} as recorded: {}",
                r.start, r.command
            ),
        ],
        source: source_of(r.command.split_whitespace().next().unwrap_or("")),
        clean: format!(
            "SIGTERM pid {}, SIGKILL 10 s later, each only after its start time is read again as {}",
            r.pid, r.start
        ),
        reset: None,
    })
}

// ------------------------------------------------------------ claims

/// A claim and what is known of its holder.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Claim {
    /// The claim's key (`<owner>/<repo>#<n>` or a bus claim's name).
    pub key: String,
    /// Where it lives: the repository and branch, or `bus`.
    pub place: String,
    /// The holder's session id.
    pub session: String,
    /// The holder's machine, from its ledger entry; none when unknown.
    pub machine: Option<String>,
    /// That machine is this one, or its heartbeat is fresh.
    pub machine_fresh: bool,
    /// The machine shows the session now.
    pub session_live: bool,
    /// When the session was last seen (Unix seconds); 0 when never.
    pub last_seen: i64,
    /// The claim's track, the cause's source.
    pub track: String,
}

/// `stale-claim` (49.3). A holder on a machine the hunter cannot see fresh
/// is never judged.
pub fn stale_claim(c: &Claim, t: &Times, now: i64) -> Option<Finding> {
    let machine = c.machine.as_deref()?;
    if !c.machine_fresh || c.session_live || c.last_seen <= 0 {
        return None;
    }
    if now - c.last_seen < t.gone_after {
        return None;
    }
    Some(Finding {
        kind: Kind::StaleClaim,
        subject: c.key.clone(),
        machine: machine.to_owned(),
        evidence: vec![
            format!("claim {} on {}", c.key, c.place),
            format!("held by session {} on {machine}", c.session),
            format!(
                "{machine} has shown no such session for {}",
                ago(now, c.last_seen)
            ),
        ],
        source: source_of(if c.track.is_empty() { &c.key } else { &c.track }),
        clean: format!("release claim {}", c.key),
        reset: Some("the issue or node is unassigned: ready work again".into()),
    })
}

// ------------------------------------------------------------ leases

/// A lease and what its holder machine shows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct LeaseFacts {
    /// The lane.
    pub lane: String,
    /// The holder machine.
    pub owner: String,
    /// The lease is unexpired.
    pub unexpired: bool,
    /// The holder's heartbeat is live.
    pub owner_live: bool,
    /// Heartbeats in a row that showed no session for the lane.
    pub missing_beats: u32,
    /// When it was taken or last transferred (Unix seconds).
    pub taken: i64,
    /// A transfer is pending (48.3).
    pub pending: bool,
    /// The holder's keeper is starting the lane.
    pub starting: bool,
    /// The lane has open work.
    pub work: bool,
}

/// `lease-without-session` (49.3).
pub fn lease_without_session(l: &LeaseFacts, t: &Times, now: i64) -> Option<Finding> {
    if !l.unexpired || !l.owner_live || l.pending || l.starting || l.missing_beats < 2 {
        return None;
    }
    if now - l.taken <= t.start_window {
        return None;
    }
    let clean = if l.work {
        format!(
            "on {}: start lane {} again by placement (48)",
            l.owner, l.lane
        )
    } else {
        format!("on {}: release the lease of lane {}", l.owner, l.lane)
    };
    Some(Finding {
        kind: Kind::LeaseWithoutSession,
        subject: l.lane.clone(),
        machine: l.owner.clone(),
        evidence: vec![
            format!("{} holds lane {}, unexpired", l.owner, l.lane),
            format!(
                "{} heartbeats in a row show no session for it",
                l.missing_beats
            ),
            format!("taken or transferred {} ago", ago(now, l.taken)),
        ],
        source: source_of(&l.lane),
        clean,
        reset: (!l.work).then(|| "the lane's open nodes are unassigned".into()),
    })
}

// ------------------------------------------------------------ lock files

/// A lock file that records a pid.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Lock {
    /// Its path.
    pub path: String,
    /// The pid it records.
    pub pid: i64,
    /// When it says its process started (Unix seconds), when it records
    /// that: a loop lock's second field.
    pub start: Option<u64>,
    /// When the live pid started (Unix seconds), when known.
    pub pid_start: Option<u64>,
    /// The pid lives (signal 0).
    pub pid_alive: bool,
}

/// A process that started this long after its lock says is another
/// process with the same pid (seconds).
pub const LOCK_START_SLACK: u64 = 2;

/// `dead-lock` (49.3): its pid is dead, or the live pid started after the
/// time the lock records, so it is another process now. A lock that
/// records only a pid is judged by the pid alone.
pub fn dead_lock(l: &Lock, machine: &str) -> Option<Finding> {
    let why = if l.pid_alive {
        match (l.start, l.pid_start) {
            (Some(want), Some(now)) if now > want + LOCK_START_SLACK => format!(
                "pid {} is another process now: it started at {now}, after the lock's {want}",
                l.pid
            ),
            _ => return None,
        }
    } else {
        format!("pid {} is not running", l.pid)
    };
    let name = l.path.rsplit('/').next().unwrap_or(&l.path);
    Some(Finding {
        kind: Kind::DeadLock,
        subject: l.path.clone(),
        machine: machine.to_owned(),
        evidence: vec![format!("{} records pid {}", l.path, l.pid), why],
        source: source_of(name.strip_suffix(".lock").unwrap_or(name)),
        clean: format!("remove {}", l.path),
        reset: None,
    })
}

// ------------------------------------------------------------ owner rows

/// `gone-owner-row` (49.3) for one stall notice: `key` is its key in
/// `stalled-notified.json`; `gone` why its session is gone, when it is.
pub fn gone_notice(key: &str, gone: Option<&str>, file: &str, machine: &str) -> Option<Finding> {
    let id = key.strip_prefix("session:")?;
    let why = gone?;
    Some(Finding {
        kind: Kind::GoneOwnerRow,
        subject: key.to_owned(),
        machine: machine.to_owned(),
        evidence: vec![
            format!("{file} has a notice for session {id}"),
            why.to_owned(),
        ],
        source: "stall-notice".into(),
        clean: format!("drop {key} from {file}"),
        reset: None,
    })
}

// ------------------------------------------------------------ the log (49.6)

/// The version of the hunt log's lines (`hunt-finding`).
pub const LOG_SCHEMA_VERSION: u32 = 1;

/// How long a finding a pass saw stays seen: one that is missing from a
/// pass or two, because a source could not be read, is not logged again
/// when it comes back; one gone longer is a new finding.
pub const SEEN_KEEP: i64 = 3600;

/// One line of the hunt log, `hunt-finding.v1` (49.6): a finding the first
/// time a dry run saw it, with when, where and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LogLine {
    /// Always [`LOG_SCHEMA_VERSION`].
    pub schema_version: u32,
    /// When it was seen (Unix seconds).
    pub at: i64,
    /// The finding: its kind, subject, machine, evidence, source and what a
    /// clean would do.
    #[serde(flatten)]
    pub finding: Finding,
    /// Its cause, kind and source, as the trend counts it (49.5).
    pub cause: String,
    /// A dry run saw it: nothing was changed.
    pub dry_run: bool,
}

impl Finding {
    /// The one thing it is, across passes and machines: its kind, machine
    /// and subject.
    pub fn key(&self) -> String {
        format!("{}|{}|{}", self.kind.name(), self.machine, self.subject)
    }
}

/// The lines a dry run at `now` logs (49.6): each finding whose key is not
/// in `seen`, the keys a pass saw with when it last saw them. `seen` comes
/// back with this pass's keys at `now` and keys older than [`SEEN_KEEP`]
/// dropped.
pub fn to_log(found: &[Finding], seen: &mut BTreeMap<String, i64>, now: i64) -> Vec<LogLine> {
    seen.retain(|_, at| now - *at <= SEEN_KEEP);
    let mut out = Vec::new();
    for f in found {
        if seen.insert(f.key(), now).is_none() {
            out.push(LogLine {
                schema_version: LOG_SCHEMA_VERSION,
                at: now,
                finding: f.clone(),
                cause: f.cause(),
                dry_run: true,
            });
        }
    }
    out
}

/// The log lines of one file, with the number of each line that did not
/// parse. A bad line is left out and named: every other line still counts.
pub fn parse_log(text: &str) -> (Vec<LogLine>, Vec<usize>) {
    let mut lines = Vec::new();
    let mut bad = Vec::new();
    for (i, l) in text.lines().enumerate() {
        if l.trim().is_empty() {
            continue;
        }
        match serde_json::from_str::<LogLine>(l) {
            Ok(x) => lines.push(x),
            Err(_) => bad.push(i + 1),
        }
    }
    (lines, bad)
}

/// The Monday 00:00 UTC that starts the week of `t` (Unix seconds).
pub fn week_start(t: i64) -> i64 {
    let d = t.div_euclid(86_400);
    // 1970-01-01 was a Thursday: three days after a Monday.
    (d - (d + 3).rem_euclid(7)) * 86_400
}

/// One week of the trend (49.6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Week {
    /// Its Monday, 00:00 UTC (Unix seconds).
    pub start: i64,
    /// Distinct findings seen in it.
    pub findings: u32,
    /// Distinct findings seen in it, by cause.
    pub by_cause: BTreeMap<String, u32>,
    /// Nodes of the `dag.graphs` programs done in it, when a program is
    /// configured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_nodes: Option<u32>,
}

/// The last `weeks` weeks up to `now`, oldest first: distinct findings per
/// week, overall and by cause, and beside them the `done` times of work
/// graph nodes when there are any. A finding logged twice in one week (by
/// a dry run, then by a clean) counts once.
pub fn trend(lines: &[LogLine], done: Option<&[i64]>, now: i64, weeks: u32) -> Vec<Week> {
    let last = week_start(now);
    let first = last - i64::from(weeks.max(1) - 1) * 7 * 86_400;
    let mut out: Vec<Week> = (0..weeks.max(1))
        .map(|i| Week {
            start: first + i64::from(i) * 7 * 86_400,
            findings: 0,
            by_cause: BTreeMap::new(),
            done_nodes: done.map(|_| 0),
        })
        .collect();
    let index = |t: i64| {
        let w = week_start(t);
        (w >= first && w <= last).then(|| usize::try_from((w - first) / (7 * 86_400)).ok())?
    };
    let mut counted = BTreeSet::new();
    for l in lines {
        let Some(i) = index(l.at) else { continue };
        if counted.insert((i, l.finding.key())) {
            out[i].findings += 1;
            *out[i].by_cause.entry(l.cause.clone()).or_default() += 1;
        }
    }
    for t in done.unwrap_or_default() {
        if let Some(n) = index(*t).and_then(|i| out[i].done_nodes.as_mut()) {
            *n += 1;
        }
    }
    out
}

/// A cause seen at least `count` times in the `days` days up to `now`
/// (49.5), with its findings there, oldest first. Each finding counts once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Recurring {
    /// The cause.
    pub cause: String,
    /// Its distinct findings in the window, oldest first.
    pub findings: Vec<LogLine>,
}

/// Every cause that recurs: seen `count` times or more in `days` days up to
/// `now`, most findings first.
pub fn recurring(lines: &[LogLine], count: u32, days: u32, now: i64) -> Vec<Recurring> {
    let from = now - i64::from(days) * 86_400;
    let mut by: BTreeMap<&str, Vec<&LogLine>> = BTreeMap::new();
    let mut counted = BTreeSet::new();
    let mut sorted: Vec<&LogLine> = lines.iter().filter(|l| l.at > from && l.at <= now).collect();
    sorted.sort_by_key(|l| l.at);
    for l in sorted {
        if counted.insert(l.finding.key()) {
            by.entry(&l.cause).or_default().push(l);
        }
    }
    let mut out: Vec<Recurring> = by
        .into_iter()
        .filter(|(_, v)| v.len() >= usize::try_from(count.max(1)).unwrap_or(usize::MAX))
        .map(|(c, v)| Recurring {
            cause: c.to_owned(),
            findings: v.into_iter().cloned().collect(),
        })
        .collect();
    out.sort_by(|a, b| b.findings.len().cmp(&a.findings.len()).then_with(|| a.cause.cmp(&b.cause)));
    out
}

/// The machine that raises the proposal for a recurring cause: of the
/// machines with a finding of it in the window, the first by name, so a
/// fleet that shares its log raises one ask, not one per machine.
pub fn proposer(r: &Recurring) -> Option<&str> {
    r.findings.iter().map(|l| l.finding.machine.as_str()).min()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_view::Wait;

    const NOW: i64 = 1_800_000_000;
    const H: i64 = 3600;

    fn row(state: View, idle_for: i64) -> Row {
        Row {
            machine: "m1".into(),
            harness: "claude-code".into(),
            session_id: "s1".into(),
            label: "lane".into(),
            state,
            named: false,
            cwd: "/w".into(),
            repo: None,
            active: NOW - idle_for,
            spoke: NOW - idle_for,
            last_prompt: String::new(),
            last_said: String::new(),
            pid: Some(10),
            cpu: 0.0,
            rss: 0,
            waiting_for: None,
            account: None,
            tab: None,
            note: None,
            waits: vec![],
            holds: None,
        }
    }

    fn started() -> SessionFacts {
        SessionFacts {
            started_by: Some("ledger brief briefs/review-3772.md".into()),
            source: "briefs/review-3772.md".into(),
            ..SessionFacts::default()
        }
    }

    fn wait(dead: Option<&str>) -> Wait {
        Wait {
            on: "job j1".into(),
            next: None,
            dead: dead.map(str::to_owned),
            job: Some("j1".into()),
        }
    }

    fn kind(i: &Idle) -> Option<Kind> {
        match i {
            Idle::Found(f) => Some(f.kind),
            _ => None,
        }
    }

    #[test]
    fn a_persons_session_a_busy_one_and_a_recent_one_are_never_considered() {
        let t = Times::default();
        let person = SessionFacts::default();
        assert_eq!(
            idle(&row(View::Idle, 5 * H), &person, &t, NOW),
            Idle::NotConsidered
        );
        assert_eq!(
            idle(&row(View::Busy, 5 * H), &started(), &t, NOW),
            Idle::NotConsidered
        );
        assert_eq!(
            idle(&row(View::Ask, 5 * H), &started(), &t, NOW),
            Idle::NotConsidered
        );
        assert_eq!(
            idle(&row(View::Idle, H), &started(), &t, NOW),
            Idle::NotConsidered
        );
    }

    #[test]
    fn the_first_matching_outcome_applies_live_wait_then_ended_then_work_then_none() {
        let t = Times::default();
        let mut r = row(View::Idle, 3 * H);
        r.waits = vec![wait(Some("job j1 finished 3h ago")), wait(None)];
        r.holds = Some("branch track/x".into());
        assert!(matches!(idle(&r, &started(), &t, NOW), Idle::Waiting(_)));
        r.waits.pop();
        let i = idle(&r, &started(), &t, NOW);
        assert_eq!(kind(&i), Some(Kind::WaitedPastArrival));
        r.waits.clear();
        let Idle::Found(f) = idle(&r, &started(), &t, NOW) else {
            panic!()
        };
        assert_eq!(f.kind, Kind::IdleWithWork);
        assert!(f.evidence.iter().any(|e| e.contains("branch track/x")));
        assert!(f.clean.contains("refs/foremain/wip/s1"), "{}", f.clean);
        assert_eq!(f.source, "review");
        r.holds = None;
        let mut facts = started();
        facts.work = vec!["lease of lane l1".into()];
        assert_eq!(kind(&idle(&r, &facts, &t, NOW)), Some(Kind::IdleWithWork));
        assert_eq!(
            kind(&idle(&r, &started(), &t, NOW)),
            Some(Kind::IdleUnowned)
        );
    }

    #[test]
    fn each_idle_kind_maps_to_its_goldilocks_card() {
        assert_eq!(Kind::WaitedPastArrival.card(), Some("wake"));
        assert_eq!(Kind::IdleWithWork.card(), Some("hand off"));
        assert_eq!(Kind::IdleUnowned.card(), Some("stop"));
        assert_eq!(Kind::DeadLock.card(), None);
    }

    #[test]
    fn sources_lose_their_per_run_suffix() {
        assert_eq!(source_of("review-3772"), "review");
        assert_eq!(source_of("/h/inbox/briefs/review-3801.md"), "review");
        assert_eq!(source_of("fm-drift"), "fm-drift");
        assert_eq!(source_of("gb-rev-cw2"), "gb-rev-cw2");
        assert_eq!(source_of("lane-1729066c"), "lane");
        assert_eq!(source_of(""), "unknown");
    }

    #[test]
    fn config_defaults_and_bad_values_name_their_key() {
        let t = HuntConfig::default().times(None).unwrap();
        assert_eq!(
            (t.idle_after, t.wake_after, t.orphan_keep),
            (7200, 900, 7 * 86_400)
        );
        let t = HuntConfig::default().times(Some("45m")).unwrap();
        assert_eq!(t.idle_after, 2700);
        let c = HuntConfig {
            idle_after: Some("1h".into()),
            ..HuntConfig::default()
        };
        assert_eq!(c.times(Some("45m")).unwrap().idle_after, 3600);
        let bad = HuntConfig {
            gone_after: "soon".into(),
            ..HuntConfig::default()
        };
        assert!(bad.times(None).unwrap_err().contains("hunt.gone_after"));
        let bad = HuntConfig {
            auto: vec!["zombies".into()],
            ..HuntConfig::default()
        };
        assert!(bad.times(None).unwrap_err().contains("hunt.auto"));
    }

    #[test]
    fn an_empty_window_is_only_one_foremain_opened_running_a_shell_past_its_time() {
        let t = Times::default();
        let w = Window {
            target: "tmux:work:lane-a".into(),
            command: "bash".into(),
            path: "/w".into(),
            opened_by: Some("ledger entry s1".into()),
            session_live: false,
            last_seen: NOW - H,
            work: vec![],
            source: "lane-a".into(),
        };
        let f = empty_window(&w, "m1", &t, NOW).unwrap();
        assert_eq!(f.clean, "close window tmux:work:lane-a");
        assert!(
            empty_window(
                &Window {
                    opened_by: None,
                    ..w.clone()
                },
                "m1",
                &t,
                NOW
            )
            .is_none()
        );
        assert!(
            empty_window(
                &Window {
                    command: "claude".into(),
                    ..w.clone()
                },
                "m1",
                &t,
                NOW
            )
            .is_none()
        );
        assert!(
            empty_window(
                &Window {
                    session_live: true,
                    ..w.clone()
                },
                "m1",
                &t,
                NOW
            )
            .is_none()
        );
        assert!(
            empty_window(
                &Window {
                    last_seen: NOW - 60,
                    ..w.clone()
                },
                "m1",
                &t,
                NOW
            )
            .is_none()
        );
        let held = empty_window(
            &Window {
                work: vec!["2 unpushed commits".into()],
                ..w
            },
            "m1",
            &t,
            NOW,
        )
        .unwrap();
        assert!(held.clean.starts_with("hand off"), "{}", held.clean);
    }

    #[test]
    fn the_service_leaf_is_exempt_and_a_scope_is_not() {
        let svc = "0::/user.slice/user-1000.slice/user@1000.service/app.slice/relay.service\n"; // no-personal: allow (a systemd unit name)
        let pane = "0::/user.slice/user-1000.slice/user@1000.service/tmux-spawn-1a2b.scope\n"; // no-personal: allow (a systemd unit name)
        assert_eq!(cgroup_leaf(svc), Some("relay.service"));
        assert!(exempt("python3 serve.py", Some(svc), false).is_some());
        assert!(exempt("python3 serve.py", Some(pane), false).is_none());
        assert!(exempt("/opt/bin/foremain sessions keeper", None, false).is_some());
        assert!(exempt("sleep 999", None, true).is_some());
        assert!(exempt("sleep 999", None, false).is_none());
    }

    #[test]
    fn an_orphan_needs_a_matching_start_time_and_its_session_gone_long_enough() {
        let t = Times::default();
        let r = ProcRecord {
            pid: 42,
            start: 777,
            command: "python3 -m http.server 8080".into(),
            session: "s1".into(),
            seen: NOW - 2 * H,
            session_seen: NOW - H,
        };
        let f = orphan(&r, false, Some(777), None, "m1", &t, NOW).unwrap();
        assert_eq!(f.subject, "pid 42");
        assert_eq!(f.source, "python3");
        assert!(orphan(&r, true, Some(777), None, "m1", &t, NOW).is_none());
        assert!(orphan(&r, false, Some(778), None, "m1", &t, NOW).is_none());
        assert!(orphan(&r, false, None, None, "m1", &t, NOW).is_none());
        assert!(orphan(&r, false, Some(777), Some("service"), "m1", &t, NOW).is_none());
        let fresh = ProcRecord {
            session_seen: NOW - 60,
            ..r
        };
        assert!(orphan(&fresh, false, Some(777), None, "m1", &t, NOW).is_none());
    }

    #[test]
    fn the_table_keeps_records_past_their_session_and_drops_reused_pids() {
        let mut tab = ProcTable::default();
        let p = LiveProc {
            pid: 42,
            start: 777,
            command: "sleep 9".into(),
            session: "s1".into(),
        };
        tab.fold(
            std::slice::from_ref(&p),
            &|_| true,
            &|_| Some(777),
            NOW,
            7 * 86_400,
        );
        tab.fold(&[], &|_| false, &|_| Some(777), NOW + H, 7 * 86_400);
        assert_eq!(tab.procs[&42].session_seen, NOW);
        tab.fold(&[], &|_| false, &|_| Some(999), NOW + 2 * H, 7 * 86_400);
        assert!(tab.procs.is_empty(), "a reused pid is another process");
        tab.fold(&[p], &|_| true, &|_| None, NOW, 7 * 86_400);
        tab.fold(&[], &|_| false, &|_| None, NOW + 8 * 86_400, 7 * 86_400);
        assert!(tab.procs.is_empty(), "kept 7 days after its session");
    }

    #[test]
    fn a_claim_on_a_machine_not_seen_fresh_is_never_judged() {
        let t = Times::default();
        let c = Claim {
            key: "o/r#12".into(),
            place: "o/r foremain/claims".into(),
            session: "s1".into(),
            machine: Some("m1".into()),
            machine_fresh: true,
            session_live: false,
            last_seen: NOW - H,
            track: "fix-12".into(),
        };
        let f = stale_claim(&c, &t, NOW).unwrap();
        assert_eq!((f.source.as_str(), f.reset.is_some()), ("fix", true));
        assert!(
            stale_claim(
                &Claim {
                    machine_fresh: false,
                    ..c.clone()
                },
                &t,
                NOW
            )
            .is_none()
        );
        assert!(
            stale_claim(
                &Claim {
                    machine: None,
                    ..c.clone()
                },
                &t,
                NOW
            )
            .is_none()
        );
        assert!(
            stale_claim(
                &Claim {
                    session_live: true,
                    ..c.clone()
                },
                &t,
                NOW
            )
            .is_none()
        );
        assert!(
            stale_claim(
                &Claim {
                    last_seen: NOW - 60,
                    ..c
                },
                &t,
                NOW
            )
            .is_none()
        );
    }

    #[test]
    fn a_lease_is_judged_after_two_empty_beats_outside_its_start_window() {
        let t = Times::default();
        let l = LeaseFacts {
            lane: "lane-a".into(),
            owner: "m1".into(),
            unexpired: true,
            owner_live: true,
            missing_beats: 2,
            taken: NOW - H,
            pending: false,
            starting: false,
            work: false,
        };
        let f = lease_without_session(&l, &t, NOW).unwrap();
        assert!(f.clean.contains("release the lease"));
        let w = lease_without_session(
            &LeaseFacts {
                work: true,
                ..l.clone()
            },
            &t,
            NOW,
        )
        .unwrap();
        assert!(w.clean.contains("start lane lane-a again"));
        for other in [
            LeaseFacts {
                missing_beats: 1,
                ..l.clone()
            },
            LeaseFacts {
                taken: NOW - 60,
                ..l.clone()
            },
            LeaseFacts {
                pending: true,
                ..l.clone()
            },
            LeaseFacts {
                starting: true,
                ..l.clone()
            },
            LeaseFacts {
                owner_live: false,
                ..l.clone()
            },
            LeaseFacts {
                unexpired: false,
                ..l
            },
        ] {
            assert!(
                lease_without_session(&other, &t, NOW).is_none(),
                "{other:?}"
            );
        }
    }

    #[test]
    fn a_lock_is_dead_when_its_pid_is_or_names_another_process() {
        let l = Lock {
            path: "/s/loops/build.lock".into(),
            pid: 42,
            start: Some(777),
            pid_start: None,
            pid_alive: false,
        };
        assert_eq!(dead_lock(&l, "m1").unwrap().source, "build");
        let reused = Lock {
            pid_alive: true,
            pid_start: Some(900),
            ..l.clone()
        };
        assert!(dead_lock(&reused, "m1").is_some());
        let live = Lock {
            pid_alive: true,
            pid_start: Some(776),
            ..l.clone()
        };
        assert!(dead_lock(&live, "m1").is_none());
        let pid_only = Lock {
            pid_alive: true,
            start: None,
            pid_start: Some(1),
            ..l
        };
        assert!(dead_lock(&pid_only, "m1").is_none());
    }

    #[test]
    fn only_session_notices_with_a_gone_session_are_findings() {
        let f = "stalled-notified.json";
        assert!(gone_notice("session:s1", Some("its ledger entry is closed"), f, "m1").is_some());
        assert!(gone_notice("session:s1", None, f, "m1").is_none());
        assert!(gone_notice("held:m1/j1", Some("x"), f, "m1").is_none());
    }

    #[test]
    fn kinds_round_trip_by_name() {
        for k in Kind::ALL {
            assert_eq!(Kind::parse(k.name()), Some(k));
        }
        assert_eq!(Kind::parse("nope"), None);
    }

    // ------------------------------------------------------------ the log

    fn finding(kind: Kind, subject: &str, machine: &str, source: &str) -> Finding {
        Finding {
            kind,
            subject: subject.into(),
            machine: machine.into(),
            evidence: vec!["seen".into()],
            source: source.into(),
            clean: "stop it".into(),
            reset: None,
        }
    }

    fn at(s: &str) -> i64 {
        crate::time::parse_utc_seconds(s).unwrap()
    }

    #[test]
    fn a_dry_run_logs_a_finding_once_and_again_after_it_was_gone() {
        let f = finding(Kind::OrphanProcess, "pid 42", "m1", "review");
        let mut seen = BTreeMap::new();
        assert_eq!(to_log(std::slice::from_ref(&f), &mut seen, NOW).len(), 1);
        assert!(to_log(std::slice::from_ref(&f), &mut seen, NOW + 600).is_empty());
        // Missing from one pass, back within the hour: still the same one.
        assert!(to_log(&[], &mut seen, NOW + 1200).is_empty());
        assert!(to_log(std::slice::from_ref(&f), &mut seen, NOW + 1800).is_empty());
        // Gone for longer than SEEN_KEEP: a new finding.
        assert!(to_log(&[], &mut seen, NOW + 1800 + SEEN_KEEP + 1).is_empty());
        let again = to_log(&[f], &mut seen, NOW + 1800 + SEEN_KEEP + 2);
        assert_eq!(again.len(), 1);
        assert_eq!(again[0].cause, "orphan-process · review");
        assert!(again[0].dry_run);
    }

    #[test]
    fn a_log_line_round_trips_and_a_bad_line_is_named() {
        let mut seen = BTreeMap::new();
        let l = to_log(
            &[finding(Kind::DeadLock, "/s/x.lock", "m1", "lock")],
            &mut seen,
            NOW,
        );
        let text = format!("{}\nnot json\n", serde_json::to_string(&l[0]).unwrap());
        let (lines, bad) = parse_log(&text);
        assert_eq!(lines, l);
        assert_eq!(bad, vec![2]);
        let v: serde_json::Value = serde_json::to_value(&l[0]).unwrap();
        assert_eq!(v["kind"], "dead-lock");
        assert_eq!(v["schema_version"], 1);
    }

    #[test]
    fn a_week_starts_on_monday_utc() {
        let monday = at("2026-12-14T00:00:00Z");
        assert_eq!(week_start(at("2026-12-18T12:06:31Z")), monday);
        assert_eq!(week_start(monday), monday);
        assert_eq!(
            week_start(at("2026-12-13T23:59:59Z")),
            at("2026-12-07T00:00:00Z")
        );
    }

    #[test]
    fn the_trend_counts_each_finding_once_a_week_with_done_nodes_beside_it() {
        let now = at("2026-12-18T12:00:00Z");
        let mut seen = BTreeMap::new();
        let a = finding(Kind::OrphanProcess, "pid 1", "m1", "review");
        let b = finding(Kind::StaleClaim, "claim x", "m2", "fm-drift");
        let mut lines = to_log(&[a.clone()], &mut seen, at("2026-12-08T10:00:00Z"));
        lines.extend(to_log(&[a.clone(), b], &mut BTreeMap::new(), at("2026-12-15T10:00:00Z")));
        // The same finding again in the same week counts once.
        lines.extend(to_log(&[a], &mut BTreeMap::new(), at("2026-12-16T10:00:00Z")));
        let done = [at("2026-12-09T00:00:00Z"), at("2026-11-01T00:00:00Z")];
        let w = trend(&lines, Some(&done), now, 3);
        assert_eq!(w.len(), 3);
        assert_eq!(w[0].start, at("2026-11-30T00:00:00Z"));
        assert_eq!((w[0].findings, w[0].done_nodes), (0, Some(0)));
        assert_eq!((w[1].findings, w[1].done_nodes), (1, Some(1)));
        assert_eq!(w[2].findings, 2);
        assert_eq!(w[2].by_cause["orphan-process · review"], 1);
        assert_eq!(w[2].by_cause["stale-claim · fm-drift"], 1);
        assert_eq!(trend(&lines, None, now, 1)[0].done_nodes, None);
    }

    #[test]
    fn a_cause_seen_three_times_in_seven_days_recurs_and_one_machine_raises_it() {
        let now = at("2026-12-18T12:00:00Z");
        let mut lines = Vec::new();
        for (i, (m, day)) in [("m2", "11"), ("m1", "14"), ("m2", "17"), ("m3", "01")]
            .into_iter()
            .enumerate()
        {
            let f = finding(Kind::OrphanProcess, &format!("pid {i}"), m, "review");
            lines.extend(to_log(
                &[f],
                &mut BTreeMap::new(),
                at(&format!("2026-12-{day}T13:00:00Z")),
            ));
        }
        // The same finding seen again does not add to the count.
        let dup = lines[0].clone();
        lines.push(LogLine { at: dup.at + 60, ..dup });
        lines.extend(to_log(
            &[finding(Kind::DeadLock, "/x", "m1", "lock")],
            &mut BTreeMap::new(),
            now,
        ));
        let r = recurring(&lines, 3, 7, now);
        assert_eq!(r.len(), 1, "{r:?}");
        assert_eq!(r[0].cause, "orphan-process · review");
        assert_eq!(r[0].findings.len(), 3);
        assert_eq!(proposer(&r[0]), Some("m1"));
        assert!(recurring(&lines, 4, 7, now).is_empty());
    }
}
