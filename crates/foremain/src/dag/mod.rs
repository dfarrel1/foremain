//! `foremain dag`: the work graph and its reconciler (design 43).
//! `validate` checks a graph file; `status` reads and plans without acting;
//! `reconcile` runs a pass and carries out the granted actions; `approve`
//! records a manual node's approval. The keeper runs a pass for each graph
//! in `dag.graphs` every `dag.every`.
//!
//! The decisions are `foremain_workgraph`'s; this module reads (`read`,
//! `gh`), acts (`act`) and keeps the state folder.

pub mod act;
pub mod coupling;
pub mod gh;
pub mod read;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_core::effort_links;
use foremain_workgraph::actual::{Fix, STAGES, StageClaim, Take};
use foremain_workgraph::reconcile::{self, AuditLine, Inputs, State, Status, Worker};
use foremain_workgraph::{Owner, Predicate, WorkGraph, surprise, validate};
use serde::{Deserialize, Serialize};
use sha2::Digest as _;

use crate::sessions::ctx::Ctx;
use crate::status_links::Back;
use act::{Effects, Reach};
use gh::{Cache, Gh, GhApi};
use read::{Sandbox, Sources};

/// `dag` in `${XDG_CONFIG_HOME}/foremain/config.yaml`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Graph files the keeper reconciles.
    pub graphs: Vec<String>,
    /// How often the keeper runs a pass [default `5m`].
    pub every: Option<String>,
    /// The relay's queue folder.
    pub relay_root: Option<String>,
    /// The environment variable holding the GitHub read token
    /// [default `FOREMAIN_DAG_GH_TOKEN`; unset: `gh`'s own login].
    pub token_env: Option<String>,
    /// GitHub calls per pass [default 60].
    pub github_budget: Option<usize>,
    /// How long a GitHub answer is fresh [default `5m`].
    pub cache_ttl: Option<String>,
    /// The bus to post on and read from [default: the repository's].
    pub bus: Option<String>,
}

impl Config {
    fn every(&self) -> i64 {
        self.every
            .as_deref()
            .and_then(foremain_workgraph::secs)
            .unwrap_or(300)
    }
    fn ttl(&self) -> i64 {
        self.cache_ttl
            .as_deref()
            .and_then(foremain_workgraph::secs)
            .unwrap_or(300)
    }
    fn budget(&self) -> usize {
        self.github_budget.unwrap_or(60)
    }
    fn token(&self, env: &foremain_bus::env::Env) -> Option<String> {
        env.get(self.token_env.as_deref().unwrap_or("FOREMAIN_DAG_GH_TOKEN"))
            .filter(|t| !t.is_empty())
            .map(str::to_owned)
    }
}

/// Read `dag` from the user config; defaults when absent.
pub fn load_config(ctx: &Ctx) -> Result<Config, String> {
    section(ctx, "dag", |v| {
        serde_json::from_value(v).map_err(|e| e.to_string())
    })
}

/// One section of the user config, defaults when absent; an error names
/// the file and the section.
fn section<T: Default>(
    ctx: &Ctx,
    name: &str,
    parse: impl Fn(serde_json::Value) -> Result<T, String>,
) -> Result<T, String> {
    let user = ctx.user_config();
    let path = user
        .path
        .as_deref()
        .map_or_else(|| "config.yaml".into(), Path::to_string_lossy)
        .into_owned();
    match user.required()?.section(name) {
        Some(b) => serde_norway::from_value::<serde_json::Value>(b.clone())
            .map_err(|e| e.to_string())
            .and_then(&parse)
            .map_err(|e| format!("{path} {name}: {e}")),
        None => Ok(T::default()),
    }
}

/// A recorded manual approval.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Approval {
    /// The approver's handle.
    pub by: String,
    /// When (Unix seconds).
    pub at: i64,
}

/// The state folder of one program.
pub fn state_dir(state: &Path, program: &str) -> PathBuf {
    state.join("dag").join(program)
}

fn read_json<T: for<'de> Deserialize<'de> + Default>(p: &Path) -> Result<T, String> {
    match std::fs::read_to_string(p) {
        Ok(t) => serde_json::from_str(&t).map_err(|e| format!("{}: {e}", p.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(format!("{}: {e}", p.display())),
    }
}

fn write_json<T: Serialize>(p: &Path, v: &T) -> Result<(), String> {
    let mut t = serde_json::to_string_pretty(v).map_err(|e| e.to_string())?;
    t.push('\n');
    let tmp = p.with_extension("tmp");
    std::fs::write(&tmp, t)
        .and_then(|()| std::fs::rename(&tmp, p))
        .map_err(|e| format!("{}: {e}", p.display()))
}

/// A graph file read and checked.
#[derive(Debug, Clone)]
pub struct Loaded {
    /// The graph.
    pub graph: WorkGraph,
    /// `sha256:` and the first 12 hex digits of the file.
    pub hash: String,
}

/// Read, parse and validate a graph file; every problem on refusal.
pub fn load_graph(p: &Path) -> Result<Loaded, Vec<String>> {
    let text = std::fs::read_to_string(p).map_err(|e| vec![format!("{}: {e}", p.display())])?;
    let graph = WorkGraph::parse(&text).map_err(|e| vec![e])?;
    let problems = validate::problems(&graph, &text);
    if !problems.is_empty() {
        return Err(problems);
    }
    let hash = sha2::Sha256::digest(text.as_bytes());
    Ok(Loaded {
        graph,
        hash: format!("sha256:{}", &hex::encode(hash)[..12]),
    })
}

/// What a pass reads besides the files.
pub struct World<'a> {
    /// Raw GitHub.
    pub api: &'a mut dyn GhApi,
    /// The relay's queue folder.
    pub relay_root: Option<PathBuf>,
    /// Bus events since the last pass.
    pub bus: Vec<foremain_core::bus::Event>,
    /// Live sessions.
    pub reach: Vec<Reach>,
    /// How commands are contained.
    pub sandbox: Sandbox,
}

impl std::fmt::Debug for World<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "World(relay {:?}, {} sessions)",
            self.relay_root,
            self.reach.len()
        )
    }
}

/// How a pass runs.
#[derive(Debug, Clone)]
pub struct PassOpts {
    /// Now (Unix seconds).
    pub now: i64,
    /// Carry out granted actions.
    pub act: bool,
    /// Write the state, status, cache and audit log.
    pub write: bool,
    /// Evaluate done nodes again.
    pub recheck: bool,
    /// GitHub answers stay fresh this long.
    pub ttl: i64,
    /// GitHub calls this pass.
    pub budget: usize,
    /// `foremain dag@<machine>`.
    pub by: String,
}

/// What a pass did.
#[derive(Debug, Clone)]
pub struct Report {
    /// The status.
    pub status: Status,
    /// Each action and what came of it.
    pub done: Vec<String>,
    /// The actions decided, carried out or not.
    pub planned: Vec<String>,
    /// The audit lines written.
    pub audit: Vec<AuditLine>,
}

/// One pass over a graph file (design 43.3).
#[allow(clippy::too_many_lines, clippy::many_single_char_names)]
pub fn pass(
    file: &Path,
    state_root: &Path,
    w: World<'_>,
    fx: &mut dyn Effects,
    o: &PassOpts,
) -> Result<Report, Vec<String>> {
    let Loaded { graph: g, hash } = load_graph(file)?;
    let dir = state_dir(state_root, &g.program);
    let e1 = |e: String| vec![e];
    let mut st: State = read_json(&dir.join("state.json")).map_err(e1)?;
    if o.recheck {
        for r in st.nodes.values_mut() {
            r.done_at = None;
        }
    }
    let approvals: BTreeMap<String, Approval> =
        read_json(&dir.join("approvals.json")).map_err(e1)?;
    let mut cache = Cache::load(&dir.join("cache.json"));
    cache.prune(o.now);

    let workers: Vec<Worker> = w
        .reach
        .iter()
        .map(|r| Worker {
            names: r.names.clone(),
            state: r.state,
        })
        .collect();
    // Stage claims the owners posted on the bus since the last pass. A
    // message already recorded (a `bus <id>` read in claims.jsonl) is not
    // recorded again, so a bus offset that failed to advance re-reads
    // without duplicating.
    let recorded: std::collections::BTreeSet<String> = claims_text(&dir)
        .map_err(e1)?
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok())
        .filter_map(|v| {
            v.get("read")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        })
        .filter(|r| r.starts_with("bus "))
        .collect();
    let mut posted = read::bus_claims(
        &g,
        &|n| {
            st.nodes
                .get(&n.id)
                .and_then(|r| r.owner.clone())
                .unwrap_or_else(|| n.owner.clone())
        },
        &w.bus,
    );
    posted.retain(|p| !recorded.contains(&p.read));
    let claims = {
        let mut c = read_claims(&dir).map_err(e1)?;
        for p in &posted {
            if c.get(&p.node).is_none_or(|e| e.at <= p.at) {
                c.insert(p.node.clone(), p.clone());
            }
        }
        c
    };
    let (checks, artifacts, probes, history, prs, stage_checks) = {
        let mut src = Sources {
            gh: Gh::new(w.api, &mut cache, o.now, o.ttl, o.budget),
            relay_root: w.relay_root.clone(),
            bus: w.bus,
            sandbox: w.sandbox,
        };
        let done_before: Vec<String> = st
            .nodes
            .iter()
            .filter(|(_, r)| r.done_at.is_some())
            .map(|(k, _)| k.clone())
            .collect();
        // Predicates first, so a node made ready by a dependency done this
        // pass has its artifacts read in the same pass.
        let mut checks = BTreeMap::new();
        for n in &g.nodes {
            if done_before.contains(&n.id) {
                continue;
            }
            if let Some(c) = read::check(&mut src, n) {
                checks.insert(n.id.clone(), c);
            }
        }
        let done_now = |id: &str| {
            done_before.iter().any(|d| d == id)
                || checks
                    .get(id)
                    .is_some_and(|c: &reconcile::Check| c.verdict == reconcile::Verdict::Done)
                || (approvals.contains_key(id)
                    && matches!(
                        g.node(id).and_then(|n| n.done.as_ref()),
                        Some(Predicate::Manual { .. })
                    ))
        };
        let mut artifacts = BTreeMap::new();
        let mut probes = BTreeMap::new();
        for n in &g.nodes {
            if done_now(&n.id) || !n.depends_on.iter().all(|d| done_now(d)) {
                continue;
            }
            if n.probe.is_some()
                && let Some(p) = read::probe(&mut src, n, o.now)
            {
                probes.insert(n.id.clone(), p);
            }
            let owner = st
                .nodes
                .get(&n.id)
                .and_then(|r| r.owner.clone())
                .unwrap_or_else(|| n.owner.clone());
            let name = Owner::parse(&owner).map_or_default(|o| o.name().to_owned());
            artifacts.insert(n.id.clone(), read::artifacts(&mut src, &g, n, &name));
        }
        // The actual layer's pull requests (docs/drift.md): every node
        // whose predicate names one. Merged ones are cached for good, and
        // open ones were read for the predicate this pass.
        let prs = read::pr_facts(&mut src, &g);
        // History last, so predicates and artifacts come first in the
        // GitHub budget.
        let history: BTreeMap<String, Vec<f64>> = g
            .kinds
            .iter()
            .map(|(name, k)| (name.clone(), read::history(&mut src, k)))
            .collect();
        // A `released` or `deployed` claim: the node's predicate for it.
        let stage_checks: BTreeMap<String, reconcile::Check> = claims
            .values()
            .filter_map(|c| {
                let n = g.node(&c.node)?;
                Some((c.node.clone(), read::stage_check(&mut src, n, &c.stage)?))
            })
            .collect();
        (checks, artifacts, probes, history, prs, stage_checks)
    };
    let inputs = Inputs {
        now: o.now,
        checks,
        artifacts,
        workers,
        approvals: approvals
            .iter()
            .map(|(k, a)| (k.clone(), (a.by.clone(), a.at)))
            .collect(),
        history,
        probes,
        prs,
        orders: read_orders(&dir).map_err(e1)?,
        claims,
        stage_checks,
        takes: read_takes(&dir).map_err(e1)?,
        fixes: read_fixes(&dir).map_err(e1)?,
    };
    let p = reconcile::reconcile(&g, &st, &inputs);
    let by = format!("{} {} {hash}", o.by, file.display());
    let mut audit: Vec<AuditLine> = p
        .audit
        .iter()
        .cloned()
        .map(|mut a| {
            a.by.clone_from(&by);
            a
        })
        .collect();
    let mut done = Vec::new();
    let mut orders: Vec<foremain_workgraph::actual::Order> = Vec::new();
    if o.act {
        for a in &p.actions {
            if matches!(a, reconcile::Action::Suggest { .. }) {
                continue;
            }
            let line = match act::execute(fx, &w.reach, &g.lanes, a) {
                Ok(r) => r,
                Err(e) => format!("failed: {e}"),
            };
            if let reconcile::Action::Order {
                node,
                to,
                text,
                remedy,
            } = a
            {
                orders.push(foremain_workgraph::actual::Order {
                    node: node.clone(),
                    claim: "order".into(),
                    to: to.clone(),
                    at: o.now,
                    by: o.by.clone(),
                    text: text.clone(),
                    delivery: line.clone(),
                    remedy: Some(remedy.clone()),
                });
            }
            audit.push(AuditLine {
                at: foremain_core::time::utc_seconds(o.now),
                program: g.program.clone(),
                node: a.node().to_owned(),
                what: "result".into(),
                detail: line.clone(),
                by: by.clone(),
            });
            done.push(format!("{}: {line}", a.node()));
        }
        let changed: Vec<&AuditLine> = p.audit.iter().filter(|a| a.what == "outcome").collect();
        // A graph that grants nothing only reports: its changes stay in the audit
        // log and the status, and no session is told.
        if !changed.is_empty() && !g.grants.is_empty() {
            let summary = format!(
                "[dag {}] {}",
                g.program,
                changed
                    .iter()
                    .map(|a| format!("{} {}", a.node, a.detail))
                    .collect::<Vec<_>>()
                    .join("; ")
            );
            if let Err(e) = fx.post("", &summary) {
                done.push(format!("bus: {e}"));
            }
        }
    }
    if o.write {
        std::fs::create_dir_all(&dir).map_err(|e| vec![format!("{}: {e}", dir.display())])?;
        write_json(&dir.join("state.json"), &p.state).map_err(e1)?;
        write_json(&dir.join("status.json"), &p.status).map_err(e1)?;
        write_json(&dir.join("cache.json"), &cache).map_err(e1)?;
        append_audit(&dir.join("audit.jsonl"), &audit).map_err(e1)?;
        append_jsonl(&dir.join("claims.jsonl"), &orders).map_err(e1)?;
        append_jsonl(&dir.join("claims.jsonl"), &posted).map_err(e1)?;
        if let Some(d) = &p.status.drift {
            append_jsonl(
                &dir.join("drift.jsonl"),
                &[surprise::DriftLine::of(d, o.now)],
            )
            .map_err(e1)?;
        }
    }
    let planned = p
        .actions
        .iter()
        .filter(|a| !matches!(a, reconcile::Action::Suggest { .. }))
        .map(describe)
        .collect();
    Ok(Report {
        status: p.status,
        done,
        planned,
        audit,
    })
}

/// An action in one line.
pub fn describe(a: &reconcile::Action) -> String {
    match a {
        reconcile::Action::Wake { node, to, .. } => format!("{node}: wake {to}"),
        reconcile::Action::Reassign { node, from, to, .. } => {
            format!("{node}: reassign {from} -> {to}")
        }
        reconcile::Action::Raise { node, route, .. } => format!("{node}: raise an ask to {route}"),
        reconcile::Action::Order {
            node, to, remedy, ..
        } => {
            format!("{node}: order {to} ({remedy})")
        }
        reconcile::Action::Suggest { node, text } => format!("{node}: suggest {text}"),
    }
}

fn append_audit(p: &Path, lines: &[AuditLine]) -> Result<(), String> {
    append_jsonl(p, lines)
}

/// The drift lines of a program; a line that does not parse is skipped.
pub fn read_drift_lines(dir: &Path) -> Result<Vec<surprise::DriftLine>, String> {
    let p = dir.join("drift.jsonl");
    match std::fs::read_to_string(&p) {
        Ok(t) => Ok(t
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("{}: {e}", p.display())),
    }
}

/// `claims.jsonl` of a program, empty when there is none.
fn claims_text(dir: &Path) -> Result<String, String> {
    let p = dir.join("claims.jsonl");
    match std::fs::read_to_string(&p) {
        Ok(t) => Ok(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(format!("{}: {e}", p.display())),
    }
}

/// The latest line per node of one claim kind, keyed by node; lines of
/// other kinds are passed over.
fn latest<T: serde::de::DeserializeOwned>(
    text: &str,
    kind: &str,
    key: impl Fn(&T) -> (&str, &str, i64),
) -> BTreeMap<String, T> {
    let mut out: BTreeMap<String, T> = BTreeMap::new();
    for c in text
        .lines()
        .filter_map(|l| serde_json::from_str::<T>(l).ok())
    {
        let (node, claim, at) = key(&c);
        if claim != kind {
            continue;
        }
        if out.get(node).is_none_or(|e| key(e).2 <= at) {
            out.insert(node.to_owned(), c);
        }
    }
    out
}

/// The latest order per node in `claims.jsonl`.
pub fn read_orders(
    dir: &Path,
) -> Result<BTreeMap<String, foremain_workgraph::actual::Order>, String> {
    Ok(latest(
        &claims_text(dir)?,
        "order",
        |o: &foremain_workgraph::actual::Order| (&o.node, &o.claim, o.at),
    ))
}

/// The latest stage claim per node in `claims.jsonl`.
pub fn read_claims(dir: &Path) -> Result<BTreeMap<String, StageClaim>, String> {
    Ok(latest(&claims_text(dir)?, "stage", |c: &StageClaim| {
        (&c.node, &c.claim, c.at)
    }))
}

/// The latest fix per class in `claims.jsonl`.
pub fn read_fixes(dir: &Path) -> Result<BTreeMap<String, Fix>, String> {
    Ok(latest(&claims_text(dir)?, "fix", |f: &Fix| {
        (&f.class, &f.claim, f.at)
    }))
}

/// Close a root-cause item with its fix: a `fix` line in `claims.jsonl` and
/// the audit log. The next pass closes the open item of that class; it is
/// refused when the class has none.
pub fn rootcause_close(
    file: &Path,
    state_root: &Path,
    class: &str,
    fix: &str,
    by: &str,
    now: i64,
) -> Result<Fix, Vec<String>> {
    let Loaded { graph: g, hash } = load_graph(file)?;
    let Some(c) = surprise::Class::parse(class) else {
        return Err(vec![format!(
            "{class} is not a class: one of {}",
            surprise::Class::ALL.map(surprise::Class::word).join(", ")
        )]);
    };
    if fix.trim().is_empty() {
        return Err(vec![
            "--fix names the fix: a pull request, commit or document".into(),
        ]);
    }
    let dir = state_dir(state_root, &g.program);
    let st: State = read_json(&dir.join("state.json")).map_err(|e| vec![e])?;
    if st.rootcause.get(&c).is_none_or(|i| i.fix.is_some()) {
        return Err(vec![format!(
            "{} has no open root-cause item for {class}",
            g.program
        )]);
    }
    let f = Fix {
        claim: "fix".into(),
        class: class.to_owned(),
        fix: fix.to_owned(),
        by: by.to_owned(),
        at: now,
    };
    let line = AuditLine {
        at: foremain_core::time::utc_seconds(now),
        program: g.program.clone(),
        node: format!("rootcause:{class}"),
        what: "fix".into(),
        detail: fix.to_owned(),
        by: format!("{by} {} {hash}", file.display()),
    };
    append_jsonl(&dir.join("claims.jsonl"), std::slice::from_ref(&f))
        .and_then(|()| append_audit(&dir.join("audit.jsonl"), &[line]))
        .map_err(|e| vec![e])?;
    Ok(f)
}

/// The latest take per node in `claims.jsonl`.
pub fn read_takes(dir: &Path) -> Result<BTreeMap<String, Take>, String> {
    Ok(latest(&claims_text(dir)?, "take", |t: &Take| {
        (&t.node, &t.claim, t.at)
    }))
}

/// Record that a person takes a node over, in `claims.jsonl` and the audit
/// log. From the next pass they are its owner and the automatic remedies
/// stop for it.
pub fn take(
    file: &Path,
    state_root: &Path,
    node: &str,
    by: &str,
    now: i64,
) -> Result<Take, Vec<String>> {
    let Loaded { graph: g, hash } = load_graph(file)?;
    if g.node(node).is_none() {
        return Err(vec![format!("{node} is not a node of {}", g.program)]);
    }
    let t = Take {
        node: node.to_owned(),
        claim: "take".into(),
        by: by.to_owned(),
        at: now,
    };
    let dir = state_dir(state_root, &g.program);
    let line = AuditLine {
        at: foremain_core::time::utc_seconds(now),
        program: g.program.clone(),
        node: node.to_owned(),
        what: "take".into(),
        detail: format!("{by} takes it over"),
        by: format!("{by} {} {hash}", file.display()),
    };
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("{}: {e}", dir.display()))
        .and_then(|()| append_jsonl(&dir.join("claims.jsonl"), std::slice::from_ref(&t)))
        .and_then(|()| append_audit(&dir.join("audit.jsonl"), &[line]))
        .map_err(|e| vec![e])?;
    Ok(t)
}

/// Record a stage claim for a node in `claims.jsonl` and the audit log.
/// The next pass checks it against the artifacts: a `done` or `merged`
/// claim they do not bear out counts as `claimed_not_verified`.
pub fn claim(
    file: &Path,
    state_root: &Path,
    node: &str,
    stage: &str,
    by: &str,
    now: i64,
) -> Result<StageClaim, Vec<String>> {
    let Loaded { graph: g, hash } = load_graph(file)?;
    if g.node(node).is_none() {
        return Err(vec![format!("{node} is not a node of {}", g.program)]);
    }
    if !STAGES.contains(&stage) {
        return Err(vec![format!(
            "{stage} is not a stage: one of {}",
            STAGES.join(", ")
        )]);
    }
    let c = StageClaim {
        node: node.to_owned(),
        claim: "stage".into(),
        stage: stage.to_owned(),
        at: now,
        by: by.to_owned(),
        read: "foremain dag claim".into(),
        head: String::new(),
    };
    let dir = state_dir(state_root, &g.program);
    let line = AuditLine {
        at: foremain_core::time::utc_seconds(now),
        program: g.program.clone(),
        node: node.to_owned(),
        what: "claim".into(),
        detail: format!("stage {stage}"),
        by: format!("{by} {} {hash}", file.display()),
    };
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("{}: {e}", dir.display()))
        .and_then(|()| append_jsonl(&dir.join("claims.jsonl"), std::slice::from_ref(&c)))
        .and_then(|()| append_audit(&dir.join("audit.jsonl"), &[line]))
        .map_err(|e| vec![e])?;
    Ok(c)
}

/// Give a node's owner an order (docs/drift.md, claims and orders): deliver
/// it by the wake path and record it, with what delivery reported, in
/// `claims.jsonl` and the audit log. `to` defaults to the node's current
/// owner. A failed delivery is recorded too, and returned as an error.
#[allow(clippy::too_many_arguments)]
pub fn order(
    file: &Path,
    state_root: &Path,
    node: &str,
    to: Option<&str>,
    text: Option<&str>,
    by: &str,
    now: i64,
    reach: &[Reach],
    fx: &mut dyn Effects,
) -> Result<foremain_workgraph::actual::Order, Vec<String>> {
    let Loaded { graph: g, hash } = load_graph(file)?;
    let Some(n) = g.node(node) else {
        return Err(vec![format!("{node} is not a node of {}", g.program)]);
    };
    let dir = state_dir(state_root, &g.program);
    let st: State = read_json(&dir.join("state.json")).map_err(|e| vec![e])?;
    let to = to.map_or_else(
        || {
            st.nodes
                .get(node)
                .and_then(|r| r.owner.clone())
                .unwrap_or_else(|| n.owner.clone())
        },
        str::to_owned,
    );
    if let Err(e) = Owner::parse(&to) {
        return Err(vec![format!("--to {to}: {e}")]);
    }
    let text = text.map_or_else(
        || {
            format!(
                "[dag {}] Order for {node}{}. Acknowledge by naming {node} on the bus.",
                g.program,
                if n.title.is_empty() {
                    String::new()
                } else {
                    format!(": {}", n.title)
                }
            )
        },
        str::to_owned,
    );
    let action = reconcile::Action::Wake {
        node: node.to_owned(),
        to: to.clone(),
        text: text.clone(),
    };
    let delivery = match act::execute(fx, reach, &g.lanes, &action) {
        Ok(r) => r,
        Err(e) => format!("failed: {e}"),
    };
    let o = foremain_workgraph::actual::Order {
        node: node.to_owned(),
        claim: "order".into(),
        to,
        at: now,
        by: by.to_owned(),
        text,
        delivery,
        remedy: None,
    };
    let line = AuditLine {
        at: foremain_core::time::utc_seconds(now),
        program: g.program.clone(),
        node: node.to_owned(),
        what: "order".into(),
        detail: format!("to {}: {}", o.to, o.delivery),
        by: format!("{by} {} {hash}", file.display()),
    };
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("{}: {e}", dir.display()))
        .and_then(|()| append_jsonl(&dir.join("claims.jsonl"), std::slice::from_ref(&o)))
        .and_then(|()| append_audit(&dir.join("audit.jsonl"), &[line]))
        .map_err(|e| vec![e])?;
    if o.delivered() {
        Ok(o)
    } else {
        Err(vec![format!(
            "{node}: order to {} recorded, {}",
            o.to, o.delivery
        )])
    }
}

fn append_jsonl<T: Serialize>(p: &Path, lines: &[T]) -> Result<(), String> {
    use std::io::Write as _;
    if lines.is_empty() {
        return Ok(());
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(p)
        .map_err(|e| format!("{}: {e}", p.display()))?;
    for l in lines {
        let t = serde_json::to_string(l).map_err(|e| e.to_string())?;
        writeln!(f, "{t}").map_err(|e| format!("{}: {e}", p.display()))?;
    }
    Ok(())
}

/// Live sessions on this machine, with their tmux panes from the ledger.
pub fn live_sessions(ctx: &Ctx) -> Vec<Reach> {
    use foremain_core::session_view::{Group, group_of};
    let panes: BTreeMap<String, String> = crate::sessions::ledger::load_all(ctx)
        .into_iter()
        .filter_map(|e| {
            let t = e.terminal.as_deref()?.strip_prefix("tmux:")?.to_owned();
            Some((e.session_id.clone(), t))
        })
        .collect();
    crate::sessions::collect::snapshot(ctx)
        .into_iter()
        .map(|r| {
            let state = match group_of(&r) {
                Group::Done => reconcile::WorkerState::Idle,
                Group::Waiting => reconcile::WorkerState::Waiting,
                Group::Working => reconcile::WorkerState::Working,
                Group::NeedsYou => reconcile::WorkerState::NeedsYou,
                Group::Stalled | Group::Stopped => reconcile::WorkerState::Down,
            };
            let mut names = vec![r.label.clone(), r.session_id.clone()];
            names.extend(r.tab.clone());
            names.retain(|n| !n.is_empty());
            Reach {
                pane: panes.get(&r.session_id).cloned(),
                names,
                state,
            }
        })
        .collect()
}

/// The lens panel (design 43.9): every program's `status.json` under the
/// state folder, as lines.
pub fn lens_lines(ctx: &Ctx) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(ctx.state.join("dag")) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    dirs.sort();
    dirs.iter()
        .filter_map(|d| {
            read_json::<Option<Status>>(&d.join("status.json"))
                .ok()
                .flatten()
        })
        .flat_map(|s| reconcile::lens_lines(&s, ctx.now))
        .collect()
}

/// Bus events on `internal` since the program's last pass (the last day on
/// the first), and the offset to store.
fn bus_events(
    bus: Option<&foremain_bus::ops::Opened>,
    dir: &Path,
    now: i64,
) -> (Vec<foremain_core::bus::Event>, Option<u64>) {
    let Some(b) = bus else {
        return (Vec::new(), None);
    };
    let off: Option<u64> = std::fs::read_to_string(dir.join("bus.offset"))
        .ok()
        .and_then(|s| s.trim().parse().ok());
    match read_bus(b, off, now - 86_400) {
        Ok((events, next)) => (events, Some(next)),
        Err(_) => (Vec::new(), None),
    }
}

/// One page of bus events on `internal` from an offset, or since a time
/// when there is none yet, and the offset of the next.
fn read_bus(
    b: &foremain_bus::ops::Opened,
    off: Option<u64>,
    since: i64,
) -> Result<(Vec<foremain_core::bus::Event>, u64), String> {
    let cutoff = off
        .is_none()
        .then(|| foremain_core::bus::time::format_ts(since));
    foremain_bus::ops::read_page(
        &b.bus,
        "internal",
        off.unwrap_or(0),
        cutoff.as_deref(),
        5000,
        8 << 20,
        |_| true,
    )
    .map(|p| (p.records.into_iter().map(|r| r.event).collect(), p.next))
    .map_err(|e| format!("bus: {e}"))
}

/// What a real pass may do.
#[derive(Debug, Clone, Copy, Default)]
#[allow(clippy::struct_excessive_bools)]
pub struct Mode {
    /// Carry out granted actions.
    pub act: bool,
    /// Write the state folder.
    pub write: bool,
    /// Evaluate done nodes again.
    pub recheck: bool,
    /// Make no GitHub call.
    pub offline: bool,
}

/// One real pass: this machine's sessions, `gh`, the configured relay and
/// bus.
pub fn real_pass(ctx: &Ctx, cfg: &Config, file: &Path, mode: Mode) -> Result<Report, Vec<String>> {
    let Mode {
        act,
        write,
        recheck,
        offline,
    } = mode;
    let program = load_graph(file)?.graph.program;
    let dir = state_dir(&ctx.state, &program);
    let cwd = std::env::current_dir().unwrap_or_else(|_| ctx.home.clone());
    let bus = foremain_bus::ops::open(&ctx.env, &cwd, cfg.bus.as_deref()).ok();
    let (events, next) = bus_events(bus.as_ref(), &dir, ctx.now);
    let mut api = gh::GhCli {
        token: cfg.token(&ctx.env),
    };
    let w = World {
        api: &mut api,
        relay_root: cfg.relay_root.as_ref().map(PathBuf::from),
        bus: events,
        reach: live_sessions(ctx),
        sandbox: Sandbox::detect(ctx.env.vars()),
    };
    let mut fx = act::Real {
        program: program.clone(),
        bus: bus.map(|mut b| {
            b.identity.agent = format!("dag-{program}");
            b
        }),
        asks: ctx.asks(),
        machine: ctx.machine.clone(),
        env: ctx.env.clone(),
        now: ctx.now,
    };
    let o = PassOpts {
        now: ctx.now,
        act,
        write,
        recheck,
        ttl: cfg.ttl(),
        budget: if offline { 0 } else { cfg.budget() },
        by: format!("foremain dag@{}", ctx.machine),
    };
    let mut r = pass(file, &ctx.state, w, &mut fx, &o)?;
    if write
        && let Some(n) = next
        && let Err(e) = std::fs::write(dir.join("bus.offset"), n.to_string())
    {
        r.done
            .push(format!("{}: {e}", dir.join("bus.offset").display()));
    }
    Ok(r)
}

/// The keeper's pass (design 43.9): every `dag.every`, one pass for each
/// graph in `dag.graphs`.
pub fn keeper_pass(ctx: &Ctx, last: &mut Option<Instant>) -> Option<Vec<String>> {
    let cfg = match load_config(ctx) {
        Ok(c) if !c.graphs.is_empty() => c,
        Ok(_) => return None,
        Err(e) => return Some(vec![format!("dag: {e}")]),
    };
    let every = Duration::from_secs(cfg.every().unsigned_abs());
    if last.is_some_and(|t| t.elapsed() < every) {
        return None;
    }
    *last = Some(Instant::now());
    let mut out = Vec::new();
    let mut passes = Vec::new();
    for f in &cfg.graphs {
        match real_pass(
            ctx,
            &cfg,
            Path::new(f),
            Mode {
                act: true,
                write: true,
                ..Mode::default()
            },
        ) {
            Ok(r) => {
                let silent = r
                    .status
                    .nodes
                    .iter()
                    .filter(|n| n.outcome == reconcile::Outcome::Silent)
                    .count();
                out.push(format!(
                    "dag {}: {silent} silent, {} action(s)",
                    r.status.program,
                    r.done.len()
                ));
                out.extend(
                    r.done
                        .iter()
                        .map(|d| format!("dag {}: {d}", r.status.program)),
                );
                // Read again: the pass keeps no graph. One edited since is
                // in the next pass.
                if let Ok(l) = load_graph(Path::new(f)) {
                    passes.push((l.graph, r.status));
                }
            }
            Err(p) => out.push(format!("dag {f}: refused: {}", p.join("; "))),
        }
    }
    out.extend(coupling::step::keeper(ctx, &cfg, &passes));
    Some(out)
}

/// [`keeper_pass`], its lines to standard error as the keeper logs.
pub fn keeper_tick(ctx: &Ctx, last: &mut Option<Instant>) {
    for l in keeper_pass(ctx, last).unwrap_or_default() {
        eprintln!("keeper: {l}");
    }
}

fn file_arg() -> Arg {
    Arg::new("file")
        .required(true)
        .help("The graph file (work-graph.v1, YAML or JSON)")
}

fn json_arg() -> Arg {
    crate::output::json_flag().help("Print the status as JSON (work-graph-status.v1)")
}

/// The `dag` command tree.
pub fn command() -> Command {
    Command::new("dag")
        .about("The work graph: expected work as data, reconciled against what can be observed (design 43)")
        .subcommand_required(true)
        .subcommand(Command::new("validate").about("Check a graph file; exit 1 naming each problem").arg(file_arg()))
        .subcommand(
            Command::new("status")
                .about("Read and plan without acting or writing: done, on track, diverged, silent, waiting; the critical path")
                .arg(file_arg())
                .arg(json_arg())
                .arg(Arg::new("offline").long("offline").action(ArgAction::SetTrue).help("Make no GitHub call: read the cache only")),
        )
        .subcommand(
            Command::new("drift")
                .about("Drift and the differences worst first, each kind's calibration and the daily trend; exit 0 when nothing differs, 2 when something does (docs/drift.md)")
                .arg(file_arg())
                .arg(Arg::new("json").long("json").action(ArgAction::SetTrue).help("Print the report as JSON (work-graph-drift.v1)"))
                .arg(Arg::new("node").long("node").value_name("ID").help("Explain one node: the plan, what was read, its surprise"))
                .arg(Arg::new("days").long("days").value_name("N").value_parser(clap::value_parser!(i64).range(1..=366)).default_value("28").help("Days of trend"))
                .arg(Arg::new("offline").long("offline").action(ArgAction::SetTrue).help("Make no GitHub call: read the cache only")),
        )
        .subcommand(
            Command::new("coupling")
                .about("What active nodes share, how likely each is to wait on another or on a shared queue and for how long, the exchanges expected between owners, and the work that needs no coordination (design 51)")
                .arg(file_arg())
                .arg(Arg::new("json").long("json").action(ArgAction::SetTrue).help("Print the predictions as JSON"))
                .arg(Arg::new("node").long("node").value_name("ID").help("Explain one node: what it shares and each estimate with its counts and interval"))
                .arg(Arg::new("top").long("top").value_name("N").value_parser(clap::value_parser!(usize)).default_value("10").help("Edges and owner pairs to list"))
                .arg(Arg::new("offline").long("offline").action(ArgAction::SetTrue).help("Make no GitHub call: read the cache only")),
        )
        .subcommand(
            Command::new("reconcile")
                .about("Run passes: read, decide, carry out the granted actions, write the state and audit log")
                .arg(file_arg())
                .arg(Arg::new("once").long("once").action(ArgAction::SetTrue).help("One pass, then exit"))
                .arg(Arg::new("dry-run").long("dry-run").action(ArgAction::SetTrue).help("Print the actions; carry out and write nothing"))
                .arg(Arg::new("recheck").long("recheck").action(ArgAction::SetTrue).help("Evaluate done nodes again"))
                .arg(json_arg()),
        )
        .subcommand(
            Command::new("order")
                .about("Give a node's owner an order: deliver it by the wake path and record it in claims.jsonl; a pass counts it as order_unacked when nothing for the node follows within ack_within")
                .arg(file_arg())
                .arg(Arg::new("node").required(true))
                .arg(Arg::new("to").long("to").value_name("OWNER").help("session:<name>, lane:<name> or person:<handle>; default the node's current owner"))
                .arg(Arg::new("text").long("text").value_name("TEXT").help("The order; default names the node and asks for the acknowledgement")),
        )
        .subcommand(
            Command::new("claim")
                .about("Record that a node reached a stage; a pass counts a done or merged claim the artifacts do not bear out as claimed_not_verified")
                .arg(file_arg())
                .arg(Arg::new("node").required(true))
                .arg(Arg::new("stage").required(true).value_parser(clap::builder::PossibleValuesParser::new(STAGES))),
        )
        .subcommand(
            Command::new("take")
                .about("Take a node over: you become its owner and the automatic remedies (wake, reassign, raise, orders) stop for it")
                .arg(file_arg())
                .arg(Arg::new("node").required(true)),
        )
        .subcommand(
            Command::new("rootcause")
                .about("Root-cause items: a class that opened 3 differences in 7 days")
                .subcommand_required(true)
                .subcommand(
                    Command::new("close")
                        .about("Close a class's open root-cause item with its fix; dag drift then shows the class's drift against its baseline")
                        .arg(file_arg())
                        .arg(Arg::new("class").required(true))
                        .arg(Arg::new("fix").long("fix").required(true).value_name("REF").help("The fix: a pull request, commit or document")),
                ),
        )
        .subcommand(
            Command::new("approve")
                .about("Record a manual node's approval by the person running this; refused unless they are its approver")
                .arg(file_arg())
                .arg(Arg::new("node").required(true)),
        )
}

fn ctx_or_exit(sys: &crate::repo::Ctx, err: &mut dyn std::io::Write) -> Result<(Ctx, Config), u8> {
    let ctx = Ctx::from_repo(sys).map_err(|e| {
        crate::say!(err, "dag: {e}");
        1
    })?;
    let cfg = load_config(&ctx).map_err(|e| {
        crate::say!(err, "dag: {e}");
        1
    })?;
    Ok((ctx, cfg))
}

fn print(r: &Report, json: bool, back: Option<&Back>, io: &mut crate::repo::Io<'_>) {
    if json {
        let text = match back {
            None => serde_json::to_string_pretty(&r.status),
            Some(_) => serde_json::to_value(&r.status).and_then(|v| {
                serde_json::to_string_pretty(&crate::status_links::with_back(v, back))
            }),
        };
        crate::say!(io.out, "{}", text.unwrap_or_default());
        return;
    }
    let _ = write!(io.out, "{}", reconcile::render(&r.status));
    for d in &r.done {
        crate::say!(io.out, "did: {d}");
    }
    crate::status_links::say_back(back, io);
}

/// Run `foremain dag <verb>`.
pub fn run(m: &ArgMatches, sys: &crate::repo::Ctx, io: &mut crate::repo::Io<'_>) -> u8 {
    let file =
        |sm: &ArgMatches| PathBuf::from(sm.get_one::<String>("file").map_or("", String::as_str));
    match m.subcommand() {
        Some(("validate", sm)) => match load_graph(&file(sm)) {
            Ok(l) => {
                crate::say!(
                    io.out,
                    "{}: valid, {} nodes ({})",
                    l.graph.program,
                    l.graph.nodes.len(),
                    l.hash
                );
                0
            }
            Err(p) => {
                for l in p {
                    crate::say!(io.err, "dag validate: {l}");
                }
                1
            }
        },
        Some(("status", sm)) => status_cmd(sm, &file(sm), sys, io),
        Some(("drift", sm)) => drift_cmd(sm, &file(sm), sys, io),
        Some(("coupling", sm)) => coupling_cmd(sm, &file(sm), sys, io),
        Some(("reconcile", sm)) => {
            let dry = sm.get_flag("dry-run");
            loop {
                let (ctx, cfg) = match ctx_or_exit(sys, io.err) {
                    Ok(c) => c,
                    Err(c) => return c,
                };
                match real_pass(
                    &ctx,
                    &cfg,
                    &file(sm),
                    Mode {
                        act: !dry,
                        write: !dry,
                        recheck: sm.get_flag("recheck"),
                        offline: false,
                    },
                ) {
                    Ok(r) => {
                        print(&r, sm.get_flag("json"), None, io);
                        if dry {
                            for a in &r.planned {
                                crate::say!(io.out, "would: {a}");
                            }
                        }
                    }
                    Err(p) => return refused(io.err, &p),
                }
                if sm.get_flag("once") {
                    return 0;
                }
                std::thread::sleep(Duration::from_secs(cfg.every().unsigned_abs()));
            }
        }
        Some(("order", sm)) => order_cmd(sm, &file(sm), sys, io),
        Some(("claim", sm)) => claim_cmd(sm, &file(sm), sys, io),
        Some(("take", sm)) => take_cmd(sm, &file(sm), sys, io),
        Some(("rootcause", rm)) => match rm.subcommand() {
            Some(("close", sm)) => rootcause_close_cmd(sm, &file(sm), sys, io),
            _ => 2,
        },
        Some(("approve", sm)) => approve(
            &file(sm),
            sm.get_one::<String>("node").map_or("", String::as_str),
            sys,
            io,
        ),
        _ => 2,
    }
}

fn status_cmd(
    sm: &ArgMatches,
    file: &Path,
    sys: &crate::repo::Ctx,
    io: &mut crate::repo::Io<'_>,
) -> u8 {
    let (ctx, cfg) = match ctx_or_exit(sys, io.err) {
        Ok(c) => c,
        Err(c) => return c,
    };
    match real_pass(
        &ctx,
        &cfg,
        file,
        Mode {
            offline: sm.get_flag("offline"),
            ..Mode::default()
        },
    ) {
        Ok(r) => {
            let back = crate::status_links::back(&ctx, |i| {
                r.status
                    .nodes
                    .iter()
                    .map(|n| crate::ask_cmd::node_of(&r.status.program, "", n))
                    .map(|n| (effort_links::node_key(&n), i.of_node(&n)))
                    .collect()
            });
            print(&r, sm.get_flag("json"), back.as_ref(), io);
            0
        }
        Err(p) => refused(io.err, &p),
    }
}

fn drift_cmd(
    sm: &ArgMatches,
    file: &Path,
    sys: &crate::repo::Ctx,
    io: &mut crate::repo::Io<'_>,
) -> u8 {
    let (ctx, cfg) = match ctx_or_exit(sys, io.err) {
        Ok(c) => c,
        Err(c) => return c,
    };
    let r = match real_pass(
        &ctx,
        &cfg,
        file,
        Mode {
            offline: sm.get_flag("offline"),
            ..Mode::default()
        },
    ) {
        Ok(r) => r,
        Err(p) => return refused(io.err, &p),
    };
    if let Some(id) = sm.get_one::<String>("node") {
        return match surprise::explain(&r.status, id) {
            Some(t) => {
                let _ = write!(io.out, "{t}");
                0
            }
            None => refused(io.err, &[format!("no node {id} in {}", r.status.program)]),
        };
    }
    let dir = state_dir(&ctx.state, &r.status.program);
    let lines = match read_drift_lines(&dir) {
        Ok(l) => l,
        Err(e) => return refused(io.err, &[e]),
    };
    let days = sm.get_one::<i64>("days").copied().unwrap_or(28);
    let Some(rep) = surprise::report(&r.status, &lines, days) else {
        return refused(io.err, &["the status carries no drift".to_owned()]);
    };
    if sm.get_flag("json") {
        crate::say!(
            io.out,
            "{}",
            serde_json::to_string_pretty(&rep).unwrap_or_default()
        );
    } else {
        let _ = write!(io.out, "{}", surprise::render_report(&rep));
    }
    if rep.differences.is_empty() { 0 } else { 2 }
}

fn coupling_cmd(
    sm: &ArgMatches,
    file: &Path,
    sys: &crate::repo::Ctx,
    io: &mut crate::repo::Io<'_>,
) -> u8 {
    let (ctx, cfg) = match ctx_or_exit(sys, io.err) {
        Ok(c) => c,
        Err(c) => return c,
    };
    let offline = sm.get_flag("offline");
    let r = match real_pass(
        &ctx,
        &cfg,
        file,
        Mode {
            offline,
            ..Mode::default()
        },
    ) {
        Ok(r) => r,
        Err(p) => return refused(io.err, &p),
    };
    let g = match load_graph(file) {
        Ok(l) => l.graph,
        Err(p) => return refused(io.err, &p),
    };
    let settings = match coupling::load_config(&ctx) {
        Ok(c) => c,
        Err(e) => return refused(io.err, &[e]),
    };
    let program = r.status.program.clone();
    let mut api = gh::GhCli {
        token: cfg.token(&ctx.env),
    };
    let budget = if offline { 0 } else { cfg.budget() };
    let v = match coupling::view::View::read(
        &state_dir(&ctx.state, "coupling"),
        &settings,
        &[(g, r.status)],
        &mut api,
        budget,
        ctx.now,
    ) {
        Ok(v) => v,
        Err(e) => return refused(io.err, &[e]),
    };
    if let Some(id) = sm.get_one::<String>("node") {
        let full = coupling::full_id(&program, id);
        return match v.render_node(&full) {
            Some(t) => {
                let _ = write!(io.out, "{t}");
                0
            }
            None => refused(
                io.err,
                &[format!("{id} is not an active node of {program}")],
            ),
        };
    }
    if sm.get_flag("json") {
        crate::say!(
            io.out,
            "{}",
            serde_json::to_string_pretty(&v).unwrap_or_default()
        );
    } else {
        let top = sm.get_one::<usize>("top").copied().unwrap_or(10);
        let _ = write!(io.out, "{}", v.render(top));
    }
    0
}

fn order_cmd(
    sm: &ArgMatches,
    file: &Path,
    sys: &crate::repo::Ctx,
    io: &mut crate::repo::Io<'_>,
) -> u8 {
    let (ctx, cfg) = match ctx_or_exit(sys, io.err) {
        Ok(c) => c,
        Err(c) => return c,
    };
    let program = match load_graph(file) {
        Ok(l) => l.graph.program,
        Err(p) => return refused(io.err, &p),
    };
    let cwd = sys.cwd.clone();
    let bus = foremain_bus::ops::open(&ctx.env, &cwd, cfg.bus.as_deref()).ok();
    let me = foremain_bus::identity::owner(&ctx.env, &cwd);
    let mut fx = act::Real {
        program: program.clone(),
        bus: bus.map(|mut b| {
            b.identity.agent = format!("dag-{program}");
            b
        }),
        asks: ctx.asks(),
        machine: ctx.machine.clone(),
        env: ctx.env.clone(),
        now: ctx.now,
    };
    match order(
        file,
        &ctx.state,
        sm.get_one::<String>("node").map_or("", String::as_str),
        sm.get_one::<String>("to").map(String::as_str),
        sm.get_one::<String>("text").map(String::as_str),
        &format!("person:{me}"),
        ctx.now,
        &live_sessions(&ctx),
        &mut fx,
    ) {
        Ok(o) => {
            crate::say!(io.out, "{}: order to {}: {}", o.node, o.to, o.delivery);
            0
        }
        Err(p) => refused(io.err, &p),
    }
}

fn claim_cmd(
    sm: &ArgMatches,
    file: &Path,
    sys: &crate::repo::Ctx,
    io: &mut crate::repo::Io<'_>,
) -> u8 {
    let (ctx, _) = match ctx_or_exit(sys, io.err) {
        Ok(c) => c,
        Err(c) => return c,
    };
    let cwd = sys.cwd.clone();
    let me = foremain_bus::identity::owner(&ctx.env, &cwd);
    match claim(
        file,
        &ctx.state,
        sm.get_one::<String>("node").map_or("", String::as_str),
        sm.get_one::<String>("stage").map_or("", String::as_str),
        &format!("person:{me}"),
        ctx.now,
    ) {
        Ok(c) => {
            crate::say!(io.out, "{}: claim stage {} recorded", c.node, c.stage);
            0
        }
        Err(p) => refused(io.err, &p),
    }
}

fn take_cmd(
    sm: &ArgMatches,
    file: &Path,
    sys: &crate::repo::Ctx,
    io: &mut crate::repo::Io<'_>,
) -> u8 {
    let (ctx, _) = match ctx_or_exit(sys, io.err) {
        Ok(c) => c,
        Err(c) => return c,
    };
    let cwd = sys.cwd.clone();
    let me = foremain_bus::identity::owner(&ctx.env, &cwd);
    match take(
        file,
        &ctx.state,
        sm.get_one::<String>("node").map_or("", String::as_str),
        &format!("person:{me}"),
        ctx.now,
    ) {
        Ok(t) => {
            crate::say!(io.out, "{}: taken over by {}", t.node, t.by);
            0
        }
        Err(p) => refused(io.err, &p),
    }
}

fn rootcause_close_cmd(
    sm: &ArgMatches,
    file: &Path,
    sys: &crate::repo::Ctx,
    io: &mut crate::repo::Io<'_>,
) -> u8 {
    let (ctx, _) = match ctx_or_exit(sys, io.err) {
        Ok(c) => c,
        Err(c) => return c,
    };
    let cwd = sys.cwd.clone();
    let me = foremain_bus::identity::owner(&ctx.env, &cwd);
    match rootcause_close(
        file,
        &ctx.state,
        sm.get_one::<String>("class").map_or("", String::as_str),
        sm.get_one::<String>("fix").map_or("", String::as_str),
        &format!("person:{me}"),
        ctx.now,
    ) {
        Ok(f) => {
            crate::say!(io.out, "rootcause:{}: fix {} recorded", f.class, f.fix);
            0
        }
        Err(p) => refused(io.err, &p),
    }
}

fn refused(err: &mut dyn std::io::Write, p: &[String]) -> u8 {
    for l in p {
        crate::say!(err, "dag: {l}");
    }
    1
}

fn approve(file: &Path, node: &str, sys: &crate::repo::Ctx, io: &mut crate::repo::Io<'_>) -> u8 {
    let (ctx, _) = match ctx_or_exit(sys, io.err) {
        Ok(c) => c,
        Err(c) => return c,
    };
    let l = match load_graph(file) {
        Ok(l) => l,
        Err(p) => return refused(io.err, &p),
    };
    let Some(n) = l.graph.node(node) else {
        return refused(
            io.err,
            &[format!("{node} is not a node of {}", l.graph.program)],
        );
    };
    let Some(Predicate::Manual { approver }) = &n.done else {
        return refused(
            io.err,
            &[format!(
                "{node} is not a manual node; its predicate decides it"
            )],
        );
    };
    let cwd = sys.cwd.clone();
    let me = foremain_bus::identity::owner(&ctx.env, &cwd);
    if approver.strip_prefix("person:") != Some(me.as_str()) {
        return refused(
            io.err,
            &[format!(
                "{node} is approved by {approver}; you are person:{me} (the owner handle in your foremain config)"
            )],
        );
    }
    let dir = state_dir(&ctx.state, &l.graph.program);
    let p = dir.join("approvals.json");
    let mut all: BTreeMap<String, Approval> = match read_json(&p) {
        Ok(a) => a,
        Err(e) => return refused(io.err, &[e]),
    };
    all.insert(
        node.to_owned(),
        Approval {
            by: me.clone(),
            at: ctx.now,
        },
    );
    let line = AuditLine {
        at: foremain_core::time::utc_seconds(ctx.now),
        program: l.graph.program.clone(),
        node: node.to_owned(),
        what: "approve".into(),
        detail: format!("approved by person:{me}"),
        by: format!("foremain dag@{} {} {}", ctx.machine, file.display(), l.hash),
    };
    if let Err(e) = std::fs::create_dir_all(&dir)
        .map_err(|e| e.to_string())
        .and_then(|()| write_json(&p, &all))
        .and_then(|()| append_audit(&dir.join("audit.jsonl"), &[line]))
    {
        return refused(io.err, &[e]);
    }
    crate::say!(io.out, "{node}: approved by person:{me}");
    0
}
