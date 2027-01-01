//! Validation of a work graph (design 43.1). A graph with any problem is
//! refused whole; each problem is one line naming the node and the fix.

use std::collections::{BTreeMap, BTreeSet};

use regex::Regex;

use super::{Owner, PrRef, Predicate, SCHEMA_VERSION, WorkGraph, secs, valid_repo};

/// Every problem with a graph, given its file text (for the credential
/// check). Empty means valid.
#[allow(clippy::too_many_lines)]
pub fn problems(g: &WorkGraph, text: &str) -> Vec<String> {
    let mut out = Vec::new();
    if g.schema_version != SCHEMA_VERSION {
        out.push(format!(
            "schema_version is {}; this foremAIn reads {SCHEMA_VERSION}",
            g.schema_version
        ));
    }
    if g.program.is_empty()
        || !g
            .program
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        out.push(format!(
            "program {:?} must be [a-z0-9-] and not empty",
            g.program
        ));
    }
    if g.program == "coupling" {
        out.push(
            "program \"coupling\": the coordination model keeps its state under that name".into(),
        );
    }
    if g.nodes.is_empty() {
        out.push("the graph has no nodes".into());
    }
    durations(g, &mut out);
    kinds(g, &mut out);
    out.extend(crate::resources::takes::problems(g));
    out.extend(crate::coupling::problems(g));
    route(&g.escalate_to, &mut out);
    if let Some(l) = &g.lead
        && !matches!(Owner::parse(l), Ok(Owner::Session(_)))
    {
        out.push(format!("lead {l:?} is not session:<name>"));
    }
    for (lane, members) in &g.lanes {
        for m in members {
            if !matches!(Owner::parse(m), Ok(Owner::Session(_))) {
                out.push(format!("lane {lane}: member {m:?} is not session:<name>"));
            }
        }
    }

    let mut seen = BTreeSet::new();
    for n in &g.nodes {
        let id = &n.id;
        if id.is_empty()
            || !id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        {
            out.push(format!(
                "node {id:?}: the id must be [A-Za-z0-9._-] and not empty"
            ));
        }
        if !seen.insert(id.as_str()) {
            out.push(format!("node {id}: the id is used twice"));
        }
        match n.owner.trim() {
            "" => out.push(format!(
                "node {id}: no owner; write `owner: unassigned` if nobody holds it"
            )),
            o => match Owner::parse(o) {
                Ok(Owner::Lane(l)) if !g.lanes.contains_key(&l) => {
                    out.push(format!("node {id}: owner lane {l} is not in lanes"));
                }
                Ok(_) => {}
                Err(e) => out.push(format!("node {id}: {e}")),
            },
        }
        if let Some(l) = &n.lane
            && !g.lanes.contains_key(l)
        {
            out.push(format!("node {id}: lane {l} is not in lanes"));
        }
        if n.reassign && n.lane.is_none() && !n.owner.starts_with("lane:") {
            out.push(format!(
                "node {id}: reassign is true but there is no lane to draw a worker from"
            ));
        }
        match &n.done {
            None => out.push(format!("node {id}: no done-predicate")),
            Some(p) => predicate(id, p, &mut out),
        }
        for p in [&n.release, &n.deploy].into_iter().flatten() {
            if matches!(p, Predicate::Manual { .. }) {
                out.push(format!(
                    "node {id}: a release or deploy predicate is read from artifacts, not approved"
                ));
            } else {
                predicate(id, p, &mut out);
            }
        }
        probe(g, n, &mut out);
        for p in &n.watch.prs {
            if PrRef::parse(p).is_none() {
                out.push(format!("node {id}: watch pr {p:?} is not owner/repo#n"));
            }
        }
        for b in &n.watch.branches {
            if !matches!(b.split_once(':'), Some((r, br)) if valid_repo(r) && !br.is_empty()) {
                out.push(format!(
                    "node {id}: watch branch {b:?} is not owner/repo:branch"
                ));
            }
        }
        if n.watch.relay.iter().any(|j| j.trim().is_empty()) {
            out.push(format!("node {id}: an empty watch relay glob"));
        }
    }

    let ids: BTreeSet<&str> = g.nodes.iter().map(|n| n.id.as_str()).collect();
    for n in &g.nodes {
        for d in &n.depends_on {
            if !ids.contains(d.as_str()) {
                out.push(format!("node {}: depends on unknown node {d}", n.id));
            }
            if d == &n.id {
                out.push(format!("node {}: depends on itself", n.id));
            }
        }
    }
    if let Some(c) = cycle(g) {
        out.push(format!("cycle: {}", c.join(" -> ")));
    }
    orphans(g, &ids, &mut out);
    secrets(text, &mut out);
    out
}

fn durations(g: &WorkGraph, out: &mut Vec<String>) {
    let d = &g.defaults;
    for (what, v) in [
        ("defaults.expect", &d.expect),
        ("defaults.quiet", &d.quiet),
        ("defaults.reassign_after", &d.reassign_after),
        ("defaults.raise_after", &d.raise_after),
        ("defaults.ack_within", &d.ack_within),
    ] {
        if let Some(s) = v
            && secs(s).is_none()
        {
            out.push(format!(
                "{what} {s:?} is not a duration (90s, 45m, 2h, 1h30m)"
            ));
        }
    }
    for n in &g.nodes {
        for (what, v) in [("expect", &n.expect), ("quiet", &n.quiet)] {
            if let Some(s) = v
                && secs(s).is_none()
            {
                out.push(format!(
                    "node {}: {what} {s:?} is not a duration (90s, 45m, 2h, 1h30m)",
                    n.id
                ));
            }
        }
    }
}

fn kinds(g: &WorkGraph, out: &mut Vec<String>) {
    for (name, k) in &g.kinds {
        let mut bad = |m: String| out.push(format!("kind {name}: {m}"));
        let median = secs(&k.prior.median);
        let p90 = secs(&k.prior.p90);
        for (what, v, s) in [
            ("median", median, &k.prior.median),
            ("p90", p90, &k.prior.p90),
        ] {
            if v.is_none() {
                bad(format!(
                    "prior {what} {s:?} is not a duration (90s, 45m, 2h, 2d)"
                ));
            }
        }
        if let (Some(m), Some(p)) = (median, p90)
            && p <= m
        {
            bad("prior p90 must be longer than the median".into());
        }
        if let Some(w) = k.prior.weight
            && !(w.is_finite() && w > 0.0)
        {
            bad(format!("prior weight {w} must be above 0"));
        }
        if k.history
            .relay
            .as_deref()
            .is_some_and(|r| r.trim().is_empty())
        {
            bad("history relay is an empty glob".into());
        }
        if let Some(p) = &k.history.prs
            && !valid_repo(&p.repo)
        {
            bad(format!("history prs repo {:?} is not owner/repo", p.repo));
        }
        if let Some(c) = &k.history.ci {
            if !valid_repo(&c.repo) {
                bad(format!("history ci repo {:?} is not owner/repo", c.repo));
            }
            if c.workflow.trim().is_empty() {
                bad("history ci has no workflow".into());
            }
        }
    }
    if let Some(s) = &g.staleness {
        let [w, re, ra] = g.staleness();
        for (what, v) in [
            ("wake", s.wake),
            ("reassign", s.reassign),
            ("raise", s.raise),
        ] {
            if let Some(v) = v
                && !(v > 0.0 && v < 1.0)
            {
                out.push(format!("staleness.{what} {v} must be between 0 and 1"));
            }
        }
        if !(w > re && re > ra) {
            out.push(format!(
                "staleness must be wake > reassign > raise; it is {w} > {re} > {ra}"
            ));
        }
    }
    if let Some(s) = g.inchworm.as_ref().and_then(|i| i.long_after.as_ref())
        && secs(s).is_none()
    {
        out.push(format!("inchworm.long_after {s:?} is not a duration"));
    }
    if g.forecast.as_ref().and_then(|f| f.samples) == Some(0) {
        out.push("forecast.samples must be at least 1".into());
    }
}

/// A node's kind exists; its probe is a machine-checkable predicate; a node
/// of a long run kind (judged on the prior median) names one.
fn probe(g: &WorkGraph, n: &super::Node, out: &mut Vec<String>) {
    let id = &n.id;
    if let Some(p) = &n.probe {
        if matches!(p, Predicate::Manual { .. }) {
            out.push(format!(
                "node {id}: a probe must be machine-checkable, not manual"
            ));
        } else {
            predicate(&format!("{id} probe"), p, out);
        }
    }
    let Some(kind) = &n.kind else {
        return;
    };
    let Some(k) = g.kinds.get(kind) else {
        out.push(format!("node {id}: kind {kind} is not in kinds"));
        return;
    };
    if n.probe.is_none() && k.is_run() && secs(&k.prior.median).is_some_and(|m| m >= g.long_after())
    {
        out.push(format!(
            "node {id}: kind {kind} is a long run (prior median {} >= {}s); name the seconds-long probe that must pass before it starts (`probe:`)",
            k.prior.median,
            g.long_after()
        ));
    }
}

fn route(r: &str, out: &mut Vec<String>) {
    let ok = match r {
        "" | "self" | "team" => true,
        _ => matches!(r.split_once(':'), Some(("person" | "role", n)) if !n.is_empty()),
    };
    if !ok {
        out.push(format!(
            "escalate_to {r:?} is not self, team, person:<handle> or role:<name>"
        ));
    }
}

fn predicate(id: &str, p: &Predicate, out: &mut Vec<String>) {
    let mut bad = |m: String| out.push(format!("node {id}: {m}"));
    match p {
        Predicate::PrMerged { pr } | Predicate::PrGreenApproved { pr } => {
            if PrRef::parse(pr).is_none() {
                bad(format!("pr {pr:?} is not owner/repo#n"));
            }
        }
        Predicate::CiRunSuccess { repo, workflow, .. } => {
            if !valid_repo(repo) {
                bad(format!("repo {repo:?} is not owner/repo"));
            }
            if workflow.trim().is_empty() {
                bad("ci_run_success has no workflow".into());
            }
        }
        Predicate::RelayJobExit0 { job, after } => {
            if job.trim().is_empty() {
                bad("relay_job_exit0 has an empty job glob".into());
            }
            if let Some(a) = after
                && foremain_core::time::Timestamp::parse(a).is_none()
            {
                bad(format!("after {a:?} is not an RFC 3339 time"));
            }
        }
        Predicate::FileContains {
            repo, path, regex, ..
        } => {
            if !valid_repo(repo) && !repo.starts_with('/') {
                bad(format!(
                    "repo {repo:?} is not owner/repo or an absolute path"
                ));
            }
            if path.trim().is_empty() {
                bad("file_contains has no path".into());
            }
            if let Err(e) = Regex::new(regex) {
                bad(format!("regex {regex:?} does not compile: {e}"));
            }
        }
        Predicate::TagExists { repo, tag } => {
            if !valid_repo(repo) && !repo.starts_with('/') {
                bad(format!(
                    "repo {repo:?} is not owner/repo or an absolute path"
                ));
            }
            if tag.trim().is_empty() {
                bad("tag_exists has no tag".into());
            }
        }
        Predicate::CommandExit0 { argv, timeout, .. } => {
            if argv.first().is_none_or(|a| a.trim().is_empty()) {
                bad("command_exit0 has no program".into());
            }
            if let Some(t) = timeout
                && secs(t).is_none()
            {
                bad(format!("timeout {t:?} is not a duration"));
            }
        }
        Predicate::Manual { approver } => {
            if !matches!(Owner::parse(approver), Ok(Owner::Person(_))) {
                bad(format!(
                    "manual approver {approver:?} is not person:<handle>"
                ));
            }
        }
    }
}

fn visit<'a>(
    n: &'a str,
    deps: &BTreeMap<&'a str, Vec<&'a str>>,
    mark: &mut BTreeMap<&'a str, u8>,
    stack: &mut Vec<&'a str>,
) -> Option<Vec<String>> {
    match mark.get(n).copied().unwrap_or(0) {
        1 => {
            let from = stack.iter().position(|s| *s == n).unwrap_or(0);
            let mut path: Vec<String> = stack[from..].iter().map(|s| (*s).to_owned()).collect();
            path.push(n.to_owned());
            return Some(path);
        }
        2 => return None,
        _ => {}
    }
    mark.insert(n, 1);
    stack.push(n);
    for d in deps.get(n).map_or(&[][..], Vec::as_slice) {
        if deps.contains_key(d)
            && let Some(c) = visit(d, deps, mark, stack)
        {
            return Some(c);
        }
    }
    stack.pop();
    mark.insert(n, 2);
    None
}

/// The first cycle found, as a path that starts and ends at the same node.
pub fn cycle(g: &WorkGraph) -> Option<Vec<String>> {
    let deps: BTreeMap<&str, Vec<&str>> = g
        .nodes
        .iter()
        .map(|n| {
            (
                n.id.as_str(),
                n.depends_on.iter().map(String::as_str).collect(),
            )
        })
        .collect();
    // 0 unvisited, 1 on the stack, 2 finished.
    let mut mark: BTreeMap<&str, u8> = BTreeMap::new();
    let mut stack: Vec<&str> = Vec::new();
    for n in &g.nodes {
        if let Some(c) = visit(&n.id, &deps, &mut mark, &mut stack) {
            return Some(c);
        }
    }
    None
}

fn orphans(g: &WorkGraph, ids: &BTreeSet<&str>, out: &mut Vec<String>) {
    if g.nodes.len() < 2 {
        return;
    }
    match &g.goal {
        Some(goal) if !ids.contains(goal.as_str()) => {
            out.push(format!("goal {goal} is not a node"));
        }
        Some(goal) => {
            // Everything the goal depends on, transitively.
            let mut reach: BTreeSet<&str> = BTreeSet::from([goal.as_str()]);
            let mut todo = vec![goal.as_str()];
            while let Some(k) = todo.pop() {
                if let Some(n) = g.node(k) {
                    for d in &n.depends_on {
                        if reach.insert(d.as_str()) {
                            todo.push(d.as_str());
                        }
                    }
                }
            }
            for n in &g.nodes {
                if !reach.contains(n.id.as_str()) {
                    out.push(format!(
                        "node {}: orphan, the goal {goal} does not depend on it",
                        n.id
                    ));
                }
            }
        }
        None => {
            let used: BTreeSet<&str> = g
                .nodes
                .iter()
                .flat_map(|n| n.depends_on.iter().map(String::as_str))
                .collect();
            for n in &g.nodes {
                if n.depends_on.is_empty() && !used.contains(n.id.as_str()) {
                    out.push(format!("node {}: orphan, no edge to any other node", n.id));
                }
            }
        }
    }
}

/// Shapes of credentials that must never be in a graph file.
const SECRET_SHAPES: &[(&str, &str)] = &[
    (r"gh[pousr]_[A-Za-z0-9]{20,}", "a GitHub token"),
    (r"github_pat_[A-Za-z0-9_]{20,}", "a GitHub token"),
    (r"AKIA[0-9A-Z]{16}", "an AWS access key"),
    (r"xox[abprs]-[A-Za-z0-9-]{10,}", "a Slack token"),
    (r"-----BEGIN [A-Z ]*PRIVATE KEY", "a private key"),
    (
        r"(?i)\b(token|password|passwd|secret|api_key|apikey)\s*[=:]\s*['\x22]?[^\s'\x22]{8,}",
        "a credential pair",
    ),
];

fn secrets(text: &str, out: &mut Vec<String>) {
    for (pat, what) in SECRET_SHAPES {
        let re = Regex::new(pat).expect("the credential shapes compile");
        for (i, line) in text.lines().enumerate() {
            if re.is_match(line) {
                out.push(format!(
                    "line {}: looks like {what}; a graph holds no secret, name the environment variable instead",
                    i + 1
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(yaml: &str) -> Vec<String> {
        let g = WorkGraph::parse(yaml).unwrap();
        problems(&g, yaml)
    }

    const HEAD: &str = "schema_version: 1\nprogram: demo\n";

    #[test]
    fn a_good_graph_has_no_problems() {
        let y = format!(
            "{HEAD}goal: b\nescalate_to: person:ana\nlanes: {{l: [\"session:w1\"]}}\nnodes:\n  - {{id: a, owner: \"lane:l\", reassign: true, done: {{kind: pr_merged, pr: acme/app#1}}}}\n  - {{id: b, owner: \"person:ana\", depends_on: [a], done: {{kind: manual, approver: \"person:ana\"}}}}\n"
        );
        assert_eq!(check(&y), Vec::<String>::new());
    }

    #[test]
    fn the_coordination_models_name_is_not_a_program() {
        let y = "schema_version: 1\nprogram: coupling\nnodes:\n  - {id: a, owner: unassigned, done: {kind: manual, approver: \"person:x\"}}\n";
        let p = check(y);
        assert_eq!(p.len(), 1, "{p:?}");
        assert!(p[0].starts_with("program \"coupling\""), "{p:?}");
    }

    #[test]
    fn a_cycle_is_named_as_its_path() {
        let y = format!(
            "{HEAD}nodes:\n  - {{id: a, owner: unassigned, depends_on: [c], done: {{kind: manual, approver: \"person:x\"}}}}\n  - {{id: b, owner: unassigned, depends_on: [a], done: {{kind: manual, approver: \"person:x\"}}}}\n  - {{id: c, owner: unassigned, depends_on: [b], done: {{kind: manual, approver: \"person:x\"}}}}\n"
        );
        let p = check(&y);
        assert!(p.contains(&"cycle: a -> c -> b -> a".to_owned()), "{p:?}");
    }

    #[test]
    fn missing_owner_predicate_and_unknown_dependency_are_each_named() {
        let y = format!(
            "{HEAD}nodes:\n  - {{id: a, done: {{kind: manual, approver: \"person:x\"}}}}\n  - {{id: b, owner: unassigned, depends_on: [a, zz]}}\n"
        );
        let p = check(&y);
        assert!(p.iter().any(|l| l.starts_with("node a: no owner")), "{p:?}");
        assert!(p.contains(&"node b: no done-predicate".to_owned()), "{p:?}");
        assert!(
            p.contains(&"node b: depends on unknown node zz".to_owned()),
            "{p:?}"
        );
    }

    #[test]
    fn orphans_without_and_with_a_goal() {
        let nodes = "nodes:\n  - {id: a, owner: unassigned, done: {kind: manual, approver: \"person:x\"}}\n  - {id: b, owner: unassigned, depends_on: [a], done: {kind: manual, approver: \"person:x\"}}\n  - {id: lone, owner: unassigned, done: {kind: manual, approver: \"person:x\"}}\n";
        let p = check(&format!("{HEAD}{nodes}"));
        assert_eq!(p, ["node lone: orphan, no edge to any other node"]);
        let p = check(&format!("{HEAD}goal: b\n{nodes}"));
        assert_eq!(p, ["node lone: orphan, the goal b does not depend on it"]);
    }

    #[test]
    fn bad_predicates_are_refused() {
        let y = format!(
            "{HEAD}nodes:\n  - {{id: a, owner: unassigned, done: {{kind: pr_merged, pr: \"app#1\"}}}}\n  - {{id: b, owner: unassigned, depends_on: [a], done: {{kind: file_contains, repo: acme/app, path: x, regex: \"(\"}}}}\n  - {{id: c, owner: unassigned, depends_on: [b], done: {{kind: command_exit0, argv: []}}}}\n  - {{id: d, owner: unassigned, depends_on: [c], done: {{kind: manual, approver: \"session:s\"}}}}\n"
        );
        let p = check(&y);
        assert_eq!(p.len(), 4, "{p:?}");
    }

    #[test]
    fn a_credential_in_the_file_is_refused_without_echoing_it() {
        let tok = format!("ghp_{}", "a".repeat(36));
        let y = format!(
            "{HEAD}nodes:\n  - {{id: a, owner: unassigned, step: \"use {tok}\", done: {{kind: manual, approver: \"person:x\"}}}}\n"
        );
        let p = check(&y);
        assert_eq!(p.len(), 1, "{p:?}");
        assert!(p[0].contains("a GitHub token") && !p[0].contains(&tok));
    }

    const KINDS: &str = "kinds:\n  hw: {prior: {median: 3h, p90: 6h}, history: {relay: \"hw-*\"}}\n  review: {prior: {median: 8h, p90: 2d}, history: {prs: {repo: acme/app}}}\n  quick: {prior: {median: 10m, p90: 20m}, run: true}\n";

    #[test]
    fn a_long_run_kind_needs_a_probe_and_a_long_wait_does_not() {
        let node = |extra: &str| {
            format!(
                "{HEAD}{KINDS}nodes:\n  - {{id: a, owner: unassigned, {extra}done: {{kind: relay_job_exit0, job: \"hw-1\"}}}}\n"
            )
        };
        let p = check(&node("kind: hw, "));
        assert_eq!(p.len(), 1, "{p:?}");
        assert!(p[0].starts_with("node a: kind hw is a long run"), "{p:?}");
        assert_eq!(
            check(&node(
                "kind: hw, probe: {kind: relay_job_exit0, job: \"hw-probe-*\"}, "
            )),
            Vec::<String>::new()
        );
        // A merge wait with a long median is not a run: no probe needed.
        assert_eq!(check(&node("kind: review, ")), Vec::<String>::new());
        // A short run needs none either.
        assert_eq!(check(&node("kind: quick, ")), Vec::<String>::new());
        let p = check(&node("kind: nope, "));
        assert_eq!(p, ["node a: kind nope is not in kinds"]);
        let p = check(&node(
            "kind: hw, probe: {kind: manual, approver: \"person:x\"}, ",
        ));
        assert!(p[0].contains("machine-checkable"), "{p:?}");
    }

    #[test]
    fn bad_kinds_and_thresholds_are_refused() {
        let y = format!(
            "{HEAD}kinds:\n  k: {{prior: {{median: 2h, p90: 1h, weight: 0}}, history: {{prs: {{repo: nope}}}}}}\nstaleness: {{wake: 0.01, reassign: 0.02}}\ninchworm: {{long_after: soon}}\nforecast: {{samples: 0}}\nnodes:\n  - {{id: a, owner: unassigned, done: {{kind: manual, approver: \"person:x\"}}}}\n"
        );
        let p = check(&y);
        for want in [
            "kind k: prior p90 must be longer",
            "kind k: prior weight 0",
            "kind k: history prs repo",
            "staleness must be wake > reassign > raise",
            "inchworm.long_after",
            "forecast.samples",
        ] {
            assert!(p.iter().any(|l| l.starts_with(want)), "{want}: {p:?}");
        }
    }

    #[test]
    fn owners_and_lanes_must_resolve() {
        let y = format!(
            "{HEAD}nodes:\n  - {{id: a, owner: \"lane:nope\", done: {{kind: manual, approver: \"person:x\"}}}}\n  - {{id: b, owner: \"session:s\", reassign: true, depends_on: [a], done: {{kind: manual, approver: \"person:x\"}}}}\n"
        );
        let p = check(&y);
        assert!(
            p.contains(&"node a: owner lane nope is not in lanes".to_owned()),
            "{p:?}"
        );
        assert!(
            p.iter().any(|l| l.starts_with("node b: reassign is true")),
            "{p:?}"
        );
    }
}
