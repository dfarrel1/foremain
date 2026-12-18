//! `foremain dag coupling` (design 51.9): the coordination predictions for
//! a graph's active nodes. The model is `foremain_workgraph::coupling`;
//! this module turns a status pass and each node's pull request into its
//! input.

use std::collections::{BTreeMap, BTreeSet};

use foremain_workgraph::coupling::{Input, Settings, SubKind, Substrate, Window};
use foremain_workgraph::reconcile::{Outcome, Status};
use foremain_workgraph::{PrRef, WorkGraph};

use super::gh::Gh;

/// What the active nodes' pull requests show.
#[derive(Debug, Default)]
pub struct Found {
    /// Substrates of each open pull request: one `path:<repo>:<file>` per
    /// changed file, its base as `branch:<repo>:<base>` and its repository
    /// as `reviewers:<repo>` (51.2).
    pub substrates: BTreeMap<String, Vec<Substrate>>,
    /// The repository of each node's pull request.
    pub repos: BTreeMap<String, String>,
    /// Nodes whose pull request or file list could not be read in full, and
    /// why.
    pub not_read: BTreeMap<String, String>,
}

/// Read each active node's pull request for what it shares.
pub fn found(status: &Status, gh: &mut Gh<'_>) -> Found {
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
        match gh.files(&r.repo, r.number) {
            Ok(files) => subs.extend(files.into_iter().map(|f| Substrate {
                kind: SubKind::Path,
                name: format!("{}:{f}", r.repo),
            })),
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
pub fn input<'a>(g: &'a WorkGraph, status: &Status, found: Found, settings: Settings) -> Input<'a> {
    let now = status.at;
    let finish =
        |n: &foremain_workgraph::reconcile::NodeStatus| n.forecast.map_or(n.finish, |r| r.p50);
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dag::gh::{Cache, GhApi};
    use foremain_workgraph::actual::PrFacts;
    use foremain_workgraph::coupling::predict;
    use foremain_workgraph::reconcile::NodeStatus;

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
        let f = found(&status, &mut gh);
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
        let inp = input(&g, &status, f, Settings::default());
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
        let f = found(&status, &mut gh);
        assert_eq!(f.not_read["a"], "acme/app#1: over the GitHub budget");
        assert!(!f.not_read.contains_key("b"));
        assert!(
            f.substrates["b"]
                .iter()
                .any(|s| s.to_string() == "path:acme/app:src/last.rs")
        );
    }
}
