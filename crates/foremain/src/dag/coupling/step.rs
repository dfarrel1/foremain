//! The keeper's coordination step (design 51.4, 51.5): after every
//! program's pass, read what happened since the last one, match it to the
//! predicted edges, add it to the model and score the windows that are a
//! day old.
//!
//! State is in `<state>/dag/coupling/`: `events.jsonl` is appended to
//! first and `model.json` written last, so a step that fails is done again
//! by the next one.

use std::collections::{BTreeMap, HashSet};
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use foremain_workgraph::WorkGraph;
use foremain_workgraph::coupling::{Prediction, SubKind, predict};
use foremain_workgraph::observe::{Blind, Event, MODEL_VERSION, Mark, Model, hours_between};
use foremain_workgraph::reconcile::Status;
use foremain_workgraph::signals::{Msg, Surprises, View, waiting_in};

use super::config::{Config, LockSource};
use super::{block, found, heads, input, merge};
use crate::dag::gh::{Cache, Commit, Gh, GhApi, GhCli};
use crate::dag::{append_jsonl, read_bus, state_dir, write_json};
use crate::sessions::ctx::Ctx;

/// GitHub is not asked again after this long in one step (51.10).
pub const TIME_LIMIT: Duration = Duration::from_secs(20);
/// Bytes of one feed read in one step.
const FEED_BYTES: u64 = 8 << 20;
/// Hours between two steps within which a block is still noticed.
const NOTICED_WITHIN: i64 = 3600;

/// Bus messages from an offset, or since a time when there is none, and
/// the next offset; `None` when there is no bus.
pub type BusReader<'a> = dyn Fn(Option<u64>, i64) -> Result<Option<(Vec<Msg>, u64)>, String> + 'a;

/// What a step reads besides its own files.
pub struct World<'a> {
    /// Raw GitHub.
    pub api: &'a mut dyn GhApi,
    /// GitHub calls.
    pub budget: usize,
    /// When GitHub is no longer asked.
    pub limit: Duration,
    /// The bus.
    pub bus: &'a BusReader<'a>,
    /// The names each live session goes by.
    pub sessions: Vec<Vec<String>>,
    /// The GitHub read token.
    pub token: Option<String>,
    /// Starts a merge of pull-request heads beside the pass.
    pub merge: &'a dyn Fn(heads::Job),
    /// Seconds between passes.
    pub every: i64,
    /// Now (Unix seconds).
    pub now: i64,
}

impl std::fmt::Debug for World<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "World({} sessions, at {})",
            self.sessions.len(),
            self.now
        )
    }
}

/// GitHub until the step's time is up.
struct Timed<'a> {
    api: &'a mut dyn GhApi,
    until: Instant,
    limit: Duration,
}

impl GhApi for Timed<'_> {
    fn call(&mut self, args: &[String]) -> Result<Option<String>, String> {
        if Instant::now() >= self.until {
            return Err(format!(
                "over the coupling step's {} s",
                self.limit.as_secs()
            ));
        }
        self.api.call(args)
    }
}

/// The model as stored, or as its events give it.
#[derive(Debug)]
pub struct Learned {
    /// The model.
    pub model: Model,
    /// What happened up to then is already counted: a source with no
    /// stored offset is read from after it.
    pub floor: i64,
    /// Nothing was ever observed.
    pub fresh: bool,
    /// What was wrong with the files.
    pub lines: Vec<String>,
}

/// Read `model.json`, or rebuild it from `events.jsonl` (51.10). Writes
/// nothing.
pub fn learned(dir: &Path, now: i64) -> Result<Learned, String> {
    let file = dir.join("model.json");
    let mut lines = Vec::new();
    match std::fs::read_to_string(&file) {
        Ok(t) => match serde_json::from_str::<Model>(&t) {
            Ok(model) if model.schema_version == MODEL_VERSION => {
                return Ok(Learned {
                    floor: model.updated,
                    model,
                    fresh: false,
                    lines,
                });
            }
            Ok(m) => lines.push(format!(
                "model.json is version {}, not {MODEL_VERSION}",
                m.schema_version
            )),
            Err(e) => lines.push(format!("model.json: {e}")),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("{}: {e}", file.display())),
    }
    let (events, bad) = read_events(dir)?;
    lines.extend(bad);
    let Some(last) = events.iter().map(Event::at).max() else {
        return Ok(Learned {
            model: Model::new(now),
            floor: now,
            fresh: true,
            lines,
        });
    };
    lines.push(format!("model rebuilt from {} events", events.len()));
    Ok(Learned {
        model: Model::rebuild(&events, now),
        floor: last.min(now),
        fresh: false,
        lines,
    })
}

/// The events of `events.jsonl`, and a line for each that does not parse.
/// A step that failed after adding its events is done again and adds them
/// again, so each is taken once.
pub fn read_events(dir: &Path) -> Result<(Vec<Event>, Vec<String>), String> {
    let file = dir.join("events.jsonl");
    let text = match std::fs::read_to_string(&file) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Default::default()),
        Err(e) => return Err(format!("{}: {e}", file.display())),
    };
    let (mut events, mut bad) = (Vec::new(), Vec::new());
    let mut had = HashSet::new();
    for (i, l) in text.lines().enumerate() {
        match serde_json::from_str(l) {
            Ok(e) => {
                if had.insert(identity(&e)) {
                    events.push(e);
                }
            }
            Err(e) => bad.push(format!("events.jsonl line {} skipped: {e}", i + 1)),
        }
    }
    Ok((events, bad))
}

/// What makes an event the same one when it is written again. A window that
/// is scored again may end later, so its start stands for it.
fn identity(e: &Event) -> (&'static str, i64, String) {
    match e {
        Event::Block {
            at,
            edge,
            mark: Mark::Start,
            ..
        } => ("start", *at, edge.clone()),
        Event::Block { at, edge, .. } => ("end", *at, edge.clone()),
        Event::Exchange { at, pair, .. } => ("exchange", *at, pair.clone()),
        Event::Scored(s) => ("scored", s.from, s.key.clone()),
    }
}

/// What the sources showed.
#[derive(Debug, Default)]
struct Seen {
    events: Vec<Event>,
    blind: Blind,
    lines: Vec<String>,
}

impl Seen {
    /// Every edge of a kind could not be seen.
    fn blind_kind(&mut self, p: &Prediction, kind: SubKind) {
        let of = p.trials().into_iter().filter(|t| t.kind == kind);
        self.blind.edges.extend(of.map(|t| t.key));
    }
}

/// One step: the lines for the keeper's output. An error leaves the model
/// as it was.
pub fn step(
    dir: &Path,
    cfg: &Config,
    passes: &[(WorkGraph, Status)],
    w: &mut World<'_>,
) -> Result<Vec<String>, String> {
    let Some(merged) = merge(passes) else {
        return Ok(Vec::new());
    };
    foremain_sys::fsx::ensure_private_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let Learned {
        mut model,
        floor,
        fresh,
        lines,
    } = learned(dir, w.now)?;
    let mut seen = Seen {
        lines,
        ..Seen::default()
    };
    let cache_file = dir.join("cache.json");
    let mut cache = Cache::load(&cache_file);
    cache.prune(w.now);
    let mut api = Timed {
        api: &mut *w.api,
        until: Instant::now() + w.limit,
        limit: w.limit,
    };
    let mut gh = Gh::new(&mut api, &mut cache, w.now, 0, w.budget);
    // One call each, so before the file lists, which may use up the time.
    let locks: Vec<_> = cfg
        .locks
        .iter()
        .map(|l| (l, lock_commits(l, &mut gh)))
        .collect();
    let found = found(&merged.status, cfg, &mut gh);
    let unread = found.not_read.clone();
    let changes = found.substrates.clone();
    let p = predict(&input(
        &merged.graph,
        &merged.status,
        found,
        cfg.settings(),
        model.clone(),
    ));
    let aliases = |name: &str| -> Vec<String> {
        w.sessions
            .iter()
            .filter(|names| names.iter().any(|n| n == name))
            .flatten()
            .cloned()
            .collect()
    };
    let view = View::new(&merged.graph, &merged.status, &p, &aliases);

    not_read(&unread, &p, &mut seen);
    pull_requests(dir, &view, &merged.quiet, &mut model, w, &mut seen);
    bus(&view, &mut model, floor, w, &mut seen);
    lock_histories(locks, &view, &p, &mut model, floor, &mut seen);
    for f in &cfg.events {
        feed(f, &view, &mut model, floor, &mut seen);
    }
    let left = view.left(&model, &seen.events);
    seen.events.extend(left);

    long_gap(model.updated, w, &mut seen);
    seen.events.sort_by_key(Event::at);
    let hours = hours_between(model.updated, w.now);
    let scored = model.add(
        w.now,
        hours,
        &seen.blind,
        &p.trials(),
        &p.live(),
        &seen.events,
    );
    if fresh {
        model.baseline();
    }
    let scored: Vec<Event> = scored.into_iter().map(Event::Scored).collect();
    seen.lines.extend(
        Surprises::since(&scored, i64::MIN)
            .lines()
            .into_iter()
            .map(|l| format!("surprise: {l}")),
    );
    seen.events.extend(scored);
    append_jsonl(&dir.join("events.jsonl"), &seen.events)?;
    write_json(&dir.join("model.json"), &model)?;
    // Only a cache: without it the next step asks again.
    if let Err(e) = write_json(&cache_file, &cache) {
        seen.lines.push(e);
    }
    seen.lines.extend(block::lines(
        dir,
        cfg,
        &block::From {
            passes,
            merged: &merged,
            prediction: &p,
            model: &model,
            changes: &changes,
            now: w.now,
        },
    ));
    Ok(seen.lines)
}

/// After a long gap between steps, its hours are not counted: a block may
/// have come and gone in them.
fn long_gap(last: i64, w: &World<'_>, seen: &mut Seen) {
    if w.now - last > NOTICED_WITHIN.max(2 * w.every) {
        seen.blind.all = true;
        seen.lines.push(format!(
            "no step for {:.1} h; those hours are not counted",
            hours_between(last, w.now)
        ));
    }
}

/// Every edge of a node whose pull request or files were not read is
/// blind: what it shares is not known.
fn not_read(unread: &BTreeMap<String, String>, p: &Prediction, seen: &mut Seen) {
    let Some((id, why)) = unread.first_key_value() else {
        return;
    };
    let is = |id: &str| unread.contains_key(id);
    for e in p.pairs.iter().filter(|e| is(&e.a) || is(&e.b)) {
        for part in &e.parts {
            seen.blind.edges.insert(part.ab.key.clone());
            seen.blind.edges.insert(part.ba.key.clone());
        }
    }
    let queues = p.queues.iter().filter(|q| is(&q.node));
    seen.blind.edges.extend(queues.map(|q| q.key.clone()));
    let more = match unread.len() {
        1 => String::new(),
        n => format!(" (and {} more)", n - 1),
    };
    seen.lines.push(format!("not read: {id}: {why}{more}"));
}

/// Pull requests against each other, their base and their reviews.
fn pull_requests(
    dir: &Path,
    view: &View<'_>,
    quiet: &BTreeMap<String, i64>,
    m: &mut Model,
    w: &World<'_>,
    seen: &mut Seen,
) {
    let pairs = view.path_pairs();
    let (conflicts, jobs, errors) = heads::known(&dir.join("git"), &pairs, w.token.as_deref());
    seen.lines.extend(errors);
    for j in jobs {
        (w.merge)(j);
    }
    let quiet = |id: &str| quiet.get(id).copied().unwrap_or(0);
    let (events, blind) = view.pr_events(&conflicts, &quiet, m, w.now);
    seen.events.extend(events);
    seen.blind.edges.extend(blind);
}

fn bus(view: &View<'_>, m: &mut Model, floor: i64, w: &World<'_>, seen: &mut Seen) {
    match (w.bus)(m.readers.bus_next, floor + 1) {
        Ok(Some((msgs, next))) => {
            let events = view.bus_events(&msgs, m);
            seen.events.extend(events);
            m.readers.bus_next = Some(next);
        }
        Ok(None) => {}
        Err(e) => {
            seen.lines.push(e);
            seen.blind.all = true;
        }
    }
}

/// The newest 100 commits of a lock history, newest first.
fn lock_commits(l: &LockSource, gh: &mut Gh<'_>) -> Result<Vec<Commit>, String> {
    let Some(folder) = l.folder() else {
        return gh.log(&l.repo, &l.branch);
    };
    let o = Command::new("git")
        .arg("-C")
        .arg(folder)
        .args(["log", "-n", "100", "--format=%H%x09%ct%x09%s"])
        .args(["--end-of-options", &l.branch, "--"])
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("git: {e}"))?;
    if !o.status.success() {
        let err = String::from_utf8_lossy(&o.stderr);
        return Err(err.lines().next().unwrap_or("git log failed").to_owned());
    }
    Ok(String::from_utf8_lossy(&o.stdout)
        .lines()
        .filter_map(|line| {
            let mut f = line.splitn(3, '\t');
            Some(Commit {
                sha: f.next()?.to_owned(),
                at: f.next()?.parse().ok()?,
                subject: f.next()?.to_owned(),
            })
        })
        .collect())
}

fn lock_histories(
    locks: Vec<(&LockSource, Result<Vec<Commit>, String>)>,
    view: &View<'_>,
    p: &Prediction,
    m: &mut Model,
    floor: i64,
    seen: &mut Seen,
) {
    for (l, commits) in locks {
        let key = l.key();
        let read = commits
            .map_err(|e| format!("{key}: {e}"))
            .and_then(|c| Ok((c, l.rule()?)));
        let (commits, rule) = match read {
            Ok(r) => r,
            Err(e) => {
                seen.lines.push(format!("locks: {e}"));
                seen.blind_kind(p, SubKind::Lock);
                continue;
            }
        };
        let last = m.readers.locks.get(&key);
        let known = last.and_then(|sha| commits.iter().position(|c| c.sha == *sha));
        // With the last one read not among them, whatever came after the
        // last step.
        let mut new: Vec<(i64, String)> = match known {
            Some(i) => commits[..i].iter().collect::<Vec<_>>(),
            None => commits.iter().filter(|c| c.at > floor).collect(),
        }
        .into_iter()
        .map(|c| (c.at, c.subject.clone()))
        .collect();
        new.reverse();
        seen.events.extend(view.lock_events(&new, &rule));
        if let Some(c) = commits.first() {
            m.readers.locks.insert(key, c.sha.clone());
        }
    }
}

/// The lines added to a feed since the last step. A last line still being
/// written is left for the next one.
fn feed(path: &str, view: &View<'_>, m: &mut Model, floor: i64, seen: &mut Seen) {
    let known = m.readers.feeds.get(path).copied();
    let (lines, from) = match read_from(path, known.unwrap_or(0)) {
        Ok(r) => r,
        Err(e) => {
            seen.lines.push(format!("events: {path}: {e}"));
            seen.blind.all = true;
            return;
        }
    };
    // A feed first read now may hold what is already counted.
    let after = if known.is_none() { floor } else { i64::MIN };
    let mut bad = Vec::new();
    for line in lines.split(|b| *b == b'\n') {
        let Ok(line) = std::str::from_utf8(line) else {
            bad.push("not UTF-8".to_owned());
            continue;
        };
        if line.trim().is_empty() {
            continue;
        }
        match view.feed_event(line) {
            Ok(Some(e)) if e.at() > after => seen.events.push(e),
            Ok(_) => {}
            Err(e) => bad.push(e),
        }
    }
    if let Some(first) = bad.first() {
        seen.lines.push(format!(
            "events: {path}: {} lines skipped, the first: {first}",
            bad.len()
        ));
    }
    m.readers
        .feeds
        .insert(path.to_owned(), from + lines.len() as u64);
}

/// Whole lines of a file from an offset, and the offset they start at: 0
/// again when the file is now shorter than that. A line too long to read in
/// one step is an error, since nothing after it would ever be read.
fn read_from(path: &str, offset: u64) -> Result<(Vec<u8>, u64), String> {
    let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let len = f.metadata().map_err(|e| e.to_string())?.len();
    let from = if offset > len { 0 } else { offset };
    f.seek(SeekFrom::Start(from)).map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    f.take(FEED_BYTES)
        .read_to_end(&mut buf)
        .map_err(|e| e.to_string())?;
    let end = buf.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
    if end == 0 && buf.len() as u64 == FEED_BYTES {
        return Err(format!(
            "the line at byte {from} is over {} MiB",
            FEED_BYTES >> 20
        ));
    }
    buf.truncate(end);
    Ok((buf, from))
}

/// The other node of a pair edge, when the key is one.
pub fn other_in(key: &str) -> Option<&str> {
    let rest = key.strip_prefix(waiting_in(key))?.strip_prefix(" > ")?;
    rest.rsplit_once(' ').map(|(other, _)| other)
}

/// A bus event as the readers need it.
fn msg(e: foremain_core::bus::Event) -> Option<Msg> {
    Some(Msg {
        at: foremain_core::bus::time::parse_ts(&e.ts)?,
        from: [e.agent, e.session_id, e.track]
            .into_iter()
            .filter(|n| !n.is_empty())
            .collect(),
        to: e
            .to
            .iter()
            .map(|t| t.split_once(':').map_or(t.as_str(), |(_, n)| n).to_owned())
            .collect(),
        topic: e.topic,
        text: e.msg,
    })
}

/// The step after a keeper pass over every graph in `dag.graphs`. A
/// failure is a line and changes nothing else.
pub fn keeper(
    ctx: &Ctx,
    dag: &super::super::Config,
    passes: &[(WorkGraph, Status)],
) -> Vec<String> {
    let cfg = match super::load_config(ctx) {
        Ok(c) if c.enabled() => c,
        Ok(_) => return Vec::new(),
        Err(e) => return vec![e],
    };
    if passes.len() < dag.graphs.len() {
        // Without its nodes, a program's open blocks would look ended.
        return vec!["coupling: no step, since a graph was refused".into()];
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| ctx.home.clone());
    let opened = foremain_bus::ops::open(&ctx.env, &cwd, dag.bus.as_deref());
    let bus = |off: Option<u64>, since: i64| match &opened {
        Ok(b) => read_bus(b, off, since)
            .map(|(events, next)| Some((events.into_iter().filter_map(msg).collect(), next))),
        // Only a bus that is named is missed.
        Err(e) if dag.bus.is_some() => Err(format!("bus: {e}")),
        Err(_) => Ok(None),
    };
    let token = dag.token(&ctx.env);
    let mut api = GhCli {
        token: token.clone(),
    };
    let mut w = World {
        api: &mut api,
        budget: dag.budget(),
        limit: TIME_LIMIT,
        bus: &bus,
        sessions: crate::dag::live_sessions(ctx)
            .into_iter()
            .map(|r| r.names)
            .collect(),
        token,
        merge: &heads::start,
        every: dag.every(),
        now: ctx.now,
    };
    let lines = step(&state_dir(&ctx.state, "coupling"), &cfg, passes, &mut w);
    lines
        .unwrap_or_else(|e| vec![e])
        .into_iter()
        .map(|l| format!("coupling: {l}"))
        .collect()
}

#[cfg(test)]
mod tests;
