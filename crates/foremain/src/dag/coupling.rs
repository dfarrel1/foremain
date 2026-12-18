//! Coordination (design 51): what a pass's active nodes share, for the
//! predictions. The model is `foremain_workgraph::coupling`; this module
//! turns the status of every program and each node's pull request into its
//! input. [`step`] is the keeper's observation and update, and [`view`]
//! what `foremain dag coupling` shows.

pub mod block;
pub mod config;
pub mod heads;
pub mod step;
pub mod view;

use std::collections::{BTreeMap, BTreeSet};

use foremain_workgraph::coupling::{Input, Settings, SubKind, Substrate, Window};
use foremain_workgraph::moves::Length;
use foremain_workgraph::observe::Model;
use foremain_workgraph::reconcile::{NodeStatus, Outcome, Status};
use foremain_workgraph::{Node, PrRef, WorkGraph};

use super::gh::Gh;
use crate::sessions::ctx::Ctx;
use config::Config;

/// Read `coupling` from the user config; defaults when absent.
pub fn load_config(ctx: &Ctx) -> Result<Config, String> {
    super::section(ctx, "coupling", Config::parse)
}

/// A node's id over every program, `<program>/<node>`.
pub fn full_id(program: &str, id: &str) -> String {
    if id.strip_prefix(program).is_some_and(|r| r.starts_with('/')) {
        id.to_owned()
    } else {
        format!("{program}/{id}")
    }
}

/// Every program's graph and status as one, because programs share locks,
/// branches and reviewers.
#[derive(Debug, Clone)]
pub struct Merged {
    /// The graph, its node ids by [`full_id`].
    pub graph: WorkGraph,
    /// The status, likewise.
    pub status: Status,
    /// Each node's `quiet`, seconds, under its own program's defaults.
    pub quiet: BTreeMap<String, i64>,
    /// The work left in each node not done, without waits.
    pub lengths: BTreeMap<String, Length>,
    /// Each node's program.
    pub programs: BTreeMap<String, String>,
    /// Each program's goal, when it names one.
    pub goals: BTreeMap<String, String>,
}

/// The work left in a node: its forecast when it is active, else its
/// kind's durations, else its expected length.
#[allow(clippy::cast_precision_loss)]
fn length(g: &WorkGraph, s: &Status, n: &Node, at: &NodeStatus) -> Length {
    let fixed = |secs: i64| Length {
        p50: secs.max(60) as f64,
        p90: secs.max(60) as f64,
    };
    if active(at.outcome) {
        return at.forecast.map_or(fixed(at.finish - s.at), |r| Length {
            p50: (r.p50 - s.at).max(60) as f64,
            p90: (r.p90 - s.at).max(60) as f64,
        });
    }
    let kind = n.kind.as_ref().and_then(|k| s.kinds.get(k));
    kind.map_or(fixed(g.timing(n).expect), |k| Length {
        p50: k.p50.max(60) as f64,
        p90: k.p90.max(60) as f64,
    })
}

/// Merge the programs' passes; `None` when there are none. A node missing
/// from either the graph or the status is left out.
pub fn merge(passes: &[(WorkGraph, Status)]) -> Option<Merged> {
    let mut graph = passes.first()?.0.clone();
    graph.program = "coupling".into();
    graph.goal = None;
    graph.repo = None;
    graph.nodes.clear();
    graph.lanes.clear();
    graph.substrates.clear();
    let mut status = Status::default();
    let mut quiet = BTreeMap::new();
    let mut lengths = BTreeMap::new();
    let mut programs = BTreeMap::new();
    let mut goals = BTreeMap::new();
    for (g, s) in passes {
        status.at = status.at.max(s.at);
        for (lane, members) in &g.lanes {
            let all = graph.lanes.entry(lane.clone()).or_default();
            all.extend(members.iter().cloned());
            all.sort();
            all.dedup();
        }
        for (name, o) in &g.substrates {
            let e = graph
                .substrates
                .entry(name.clone())
                .or_insert_with(|| o.clone());
            // Two programs that disagree: the fewer holders.
            e.capacity = Some(e.capacity.unwrap_or(1).min(o.capacity.unwrap_or(1)));
        }
        for n in &g.nodes {
            let Some(at) = s.nodes.iter().find(|x| x.id == n.id) else {
                continue;
            };
            let id = full_id(&g.program, &n.id);
            quiet.insert(id.clone(), g.timing(n).quiet);
            programs.insert(id.clone(), g.program.clone());
            if at.outcome != Outcome::Done {
                lengths.insert(id.clone(), length(g, s, n, at));
            }
            if g.goal.as_ref() == Some(&n.id) {
                goals.insert(g.program.clone(), id.clone());
            }
            let mut node = n.clone();
            node.id.clone_from(&id);
            node.owner.clone_from(&at.owner);
            node.repo = n.repo.clone().or_else(|| g.repo.clone());
            node.depends_on = n
                .depends_on
                .iter()
                .map(|d| full_id(&g.program, d))
                .collect();
            graph.nodes.push(node);
            let mut now = at.clone();
            now.id = id;
            status.nodes.push(now);
        }
    }
    Some(Merged {
        graph,
        status,
        quiet,
        lengths,
        programs,
        goals,
    })
}

/// What the active nodes' pull requests show.
#[derive(Debug, Default)]
pub struct Found {
    /// Substrates of each open pull request: one `path:<repo>:<file>` per
    /// changed file, the components and schemas the settings find in them,
    /// its base as `branch:<repo>:<base>` and its repository as
    /// `reviewers:<repo>` (51.2).
    pub substrates: BTreeMap<String, Vec<Substrate>>,
    /// The repository of each node's pull request.
    pub repos: BTreeMap<String, String>,
    /// Nodes whose pull request or file list could not be read in full, and
    /// why.
    pub not_read: BTreeMap<String, String>,
}

/// Read each active node's pull request for what it shares.
pub fn found(status: &Status, cfg: &Config, gh: &mut Gh<'_>) -> Found {
    let mut out = Found::default();
    for n in status.nodes.iter().filter(|n| active(n.outcome)) {
        let Some(pr) = n.pr.as_ref() else {
            continue;
        };
        let Some(r) = PrRef::parse(&pr.pr) else {
            continue;
        };
        out.repos.insert(n.id.clone(), r.repo.clone());
        if pr.state.is_empty() {
            // The pass could not read the pull request itself.
            out.not_read
                .insert(n.id.clone(), format!("{}: {}", pr.pr, pr.error));
            continue;
        }
        if pr.state != "OPEN" {
            continue;
        }
        let mut subs = vec![Substrate {
            kind: SubKind::Reviewers,
            name: r.repo.clone(),
        }];
        if !pr.base.is_empty() {
            subs.push(Substrate {
                kind: SubKind::Branch,
                name: format!("{}:{}", r.repo, pr.base),
            });
        }
        match gh.files(&r.repo, r.number, &pr.head) {
            Ok(files) => {
                let named: BTreeSet<Substrate> = files
                    .iter()
                    .flat_map(|f| cfg.found_in(&r.repo, f))
                    .collect();
                subs.extend(named);
                subs.extend(files.into_iter().map(|f| Substrate {
                    kind: SubKind::Path,
                    name: format!("{}:{f}", r.repo),
                }));
            }
            Err(e) => {
                out.not_read.insert(n.id.clone(), format!("{}: {e}", pr.pr));
            }
        }
        out.substrates.insert(n.id.clone(), subs);
    }
    out
}

/// Ready and not done: on track, diverged or silent.
fn active(o: Outcome) -> bool {
    matches!(o, Outcome::OnTrack | Outcome::Diverged | Outcome::Silent)
}

/// The model's input from a status pass. An active node is active from
/// now to its P50 forecast finish, or its planned finish when it has no
/// kind; a node not yet done that others depend on carries its remaining
/// time.
pub fn input<'a>(
    g: &'a WorkGraph,
    status: &Status,
    found: Found,
    settings: Settings,
    model: Model,
) -> Input<'a> {
    let now = status.at;
    let finish = |n: &NodeStatus| n.forecast.map_or(n.finish, |r| r.p50);
    let windows = status
        .nodes
        .iter()
        .filter(|n| active(n.outcome))
        .map(|n| {
            (
                n.id.clone(),
                Window {
                    start: now,
                    finish: finish(n).max(now),
                },
            )
        })
        .collect();
    let depended: BTreeSet<&str> = g
        .nodes
        .iter()
        .flat_map(|n| n.depends_on.iter().map(String::as_str))
        .collect();
    let remaining = status
        .nodes
        .iter()
        .filter(|n| n.outcome != Outcome::Done && depended.contains(n.id.as_str()))
        .map(|n| (n.id.clone(), (finish(n) - now).max(0)))
        .collect();
    Input {
        graph: g,
        active: status
            .nodes
            .iter()
            .filter(|n| active(n.outcome))
            .map(|n| n.id.clone())
            .collect(),
        windows,
        found: found.substrates,
        repos: found.repos,
        not_read: found.not_read,
        remaining,
        now,
        settings,
        model,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dag::gh::{Cache, GhApi};
    use foremain_workgraph::actual::PrFacts;
    use foremain_workgraph::coupling::predict;

    const H: i64 = 3600;
    const T0: i64 = 1_800_000_000;

    #[derive(Debug, Default)]
    struct Canned(BTreeMap<String, Option<String>>);

    impl GhApi for Canned {
        fn call(&mut self, args: &[String]) -> Result<Option<String>, String> {
            self.0
                .get(&args.join(" "))
                .cloned()
                .ok_or_else(|| format!("no canned answer for {}", args.join(" ")))
        }
    }

    fn files_key(n: u64) -> String {
        format!("api repos/acme/app/pulls/{n}/files?per_page=100&page=1 --jq [.[].filename]")
    }

    fn node(id: &str, outcome: Outcome, pr: Option<u64>) -> NodeStatus {
        NodeStatus {
            id: id.into(),
            outcome,
            finish: T0 + 8 * H,
            pr: pr.map(|n| PrFacts {
                pr: format!("acme/app#{n}"),
                state: "OPEN".into(),
                base: "main".into(),
                ..PrFacts::default()
            }),
            ..NodeStatus::default()
        }
    }

    #[test]
    fn pull_request_files_couple_two_nodes_and_a_read_error_is_named() {
        let g = WorkGraph::parse(
            r"
schema_version: 1
program: app
nodes:
  - {id: a, owner: 'session:one'}
  - {id: b, owner: 'session:two'}
  - {id: c, owner: 'session:three'}
  - {id: d, owner: 'session:four', depends_on: [a]}
",
        )
        .unwrap();
        let status = Status {
            at: T0,
            nodes: vec![
                node("a", Outcome::OnTrack, Some(1)),
                node("b", Outcome::Silent, Some(2)),
                node("c", Outcome::OnTrack, Some(3)),
                node("d", Outcome::Waiting, None),
            ],
            ..Status::default()
        };
        let mut api = Canned(BTreeMap::from([
            (files_key(1), Some(r#"["src/lib.rs","README.md"]"#.into())),
            (files_key(2), Some(r#"["src/lib.rs"]"#.into())),
        ]));
        let mut cache = Cache::default();
        let mut gh = Gh::new(&mut api, &mut cache, T0, 300, 10);
        let f = found(&status, &Config::default(), &mut gh);
        assert_eq!(f.not_read.len(), 1, "{:?}", f.not_read);
        assert!(f.not_read["c"].starts_with("acme/app#3: no canned answer"));
        assert!(
            f.substrates["a"]
                .iter()
                .any(|s| s.to_string() == "path:acme/app:src/lib.rs")
        );
        assert!(
            f.substrates["c"]
                .iter()
                .any(|s| s.to_string() == "branch:acme/app:main")
        );
        let inp = input(&g, &status, f, Settings::default(), Model::default());
        assert_eq!(inp.active.len(), 3);
        assert_eq!(inp.remaining.get("a"), Some(&(8 * H)));
        let p = predict(&inp);
        let ab = p.pairs.iter().find(|e| e.a == "a" && e.b == "b").unwrap();
        assert_eq!(ab.parts[0].kind, SubKind::Path);
        assert_eq!(p.depends[0].after, "d");
        // All three wait on one repository's reviewers and one base branch.
        assert!(p.queues.iter().any(|q| q.node == "c"
            && q.substrate.kind == SubKind::Reviewers
            && q.others.len() == 2));
        // c shares nothing known, and its files were not read.
        let c = p.nodes.iter().find(|n| n.id == "c").unwrap();
        assert!(!c.separable && c.not_read.is_some());
    }

    #[test]
    fn an_unreadable_pull_request_is_not_read_and_long_lists_are_read_on() {
        let mut gone = node("a", Outcome::OnTrack, Some(1));
        gone.pr = Some(PrFacts {
            pr: "acme/app#1".into(),
            error: "over the GitHub budget".into(),
            ..PrFacts::default()
        });
        let status = Status {
            at: T0,
            nodes: vec![gone, node("b", Outcome::OnTrack, Some(2))],
            ..Status::default()
        };
        let full: Vec<String> = (0..100).map(|i| format!("docs/{i}.md")).collect();
        let mut api = Canned(BTreeMap::from([
            (files_key(2), Some(serde_json::to_string(&full).unwrap())),
            (
                files_key(2).replace("page=1 ", "page=2 "),
                Some(r#"["src/last.rs"]"#.into()),
            ),
        ]));
        let mut cache = Cache::default();
        let mut gh = Gh::new(&mut api, &mut cache, T0, 300, 10);
        let f = found(&status, &Config::default(), &mut gh);
        assert_eq!(f.not_read["a"], "acme/app#1: over the GitHub budget");
        assert!(!f.not_read.contains_key("b"));
        assert!(
            f.substrates["b"]
                .iter()
                .any(|s| s.to_string() == "path:acme/app:src/last.rs")
        );
    }

    #[test]
    fn programs_merge_under_full_ids_and_the_smaller_capacity() {
        let one = WorkGraph::parse(
            r"
schema_version: 1
program: app
repo: https://github.com/acme/app
defaults: {quiet: 20m}
lanes: {fixers: ['session:w1']}
substrates: {'lock:staging': {capacity: 3}}
nodes:
  - {id: a, owner: unassigned}
  - {id: b, owner: 'session:two', depends_on: [a]}
  - {id: c, owner: 'session:two'}
  - {id: unseen, owner: 'session:two'}
",
        )
        .unwrap();
        let two = WorkGraph::parse(
            r"
schema_version: 1
program: web
goal: a
lanes: {fixers: ['session:w2']}
substrates: {'lock:staging': {}}
nodes:
  - {id: a, owner: 'session:three', repo: https://github.com/acme/web}
",
        )
        .unwrap();
        let mut taken = node("a", Outcome::OnTrack, None);
        taken.owner = "session:one".into();
        let of = |nodes| Status {
            at: T0,
            nodes,
            ..Status::default()
        };
        let m = merge(&[
            (
                one,
                of(vec![
                    taken,
                    node("b", Outcome::Waiting, None),
                    node("c", Outcome::Done, None),
                ]),
            ),
            (two, of(vec![node("a", Outcome::OnTrack, None)])),
        ])
        .unwrap();
        let ids: Vec<&str> = m.graph.nodes.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(ids, ["app/a", "app/b", "app/c", "web/a"]);
        assert_eq!(m.programs["app/c"], "app");
        assert_eq!(m.programs["web/a"], "web");
        assert_eq!(m.goals, BTreeMap::from([("web".into(), "web/a".into())]));
        // An active node's work left runs to its finish; one not started
        // has its expected length; a done node has none.
        let eight = 8.0 * 3600.0;
        assert_eq!(
            (m.lengths["app/a"].p50, m.lengths["app/a"].p90),
            (eight, eight)
        );
        assert!(m.lengths["app/b"].p50 >= 60.0);
        assert!(!m.lengths.contains_key("app/c"));
        // The owner is the one the pass found, not the one in the file.
        assert_eq!(m.graph.nodes[0].owner, "session:one");
        assert_eq!(m.graph.nodes[1].depends_on, ["app/a"]);
        assert_eq!(
            m.graph.nodes[0].repo.as_deref(),
            Some("https://github.com/acme/app")
        );
        assert_eq!(m.graph.substrates["lock:staging"].capacity, Some(1));
        assert_eq!(m.graph.lanes["fixers"], ["session:w1", "session:w2"]);
        assert_eq!((m.quiet["app/a"], m.quiet["web/a"]), (1200, 2700));
        assert!(merge(&[]).is_none());
        assert_eq!(full_id("app", "app/a"), "app/a");
        assert_eq!(full_id("app", "apple"), "app/apple");
    }
}
