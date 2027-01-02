use super::*;
use crate::resources::learn::learn;
use crate::validate;

const KINDS: &str = "
schema_version: 1
program: site
kinds:
  build:
    prior: {median: 40m, p90: 90m}
    takes:
      disk: {median: 9, p90: 14, rise: 0.8, stays: 1, cleanup: {median: 10m, p90: 1h}}
      memory: {median: 6, p90: 10, rise: 0.2}
nodes:
";

fn graph(nodes: &str) -> (WorkGraph, String) {
    let text = format!("{KINDS}{nodes}");
    (WorkGraph::parse(&text).unwrap(), text)
}

fn done(id: &str, more: &str) -> String {
    format!(
        "  - {{id: {id}, owner: unassigned, done: {{kind: manual, approver: 'person:p'}}{more}}}\n"
    )
}

/// The shape of the graph's first node, from the file alone.
fn stated(g: &WorkGraph, r: resource::Kind) -> Option<Shape> {
    shape(g, &g.nodes[0], r, &learn(g, &[], &BTreeMap::new(), 0))
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6 * b.abs().max(1.0)
}

#[test]
fn a_node_takes_what_its_kind_states_and_the_defaults_for_the_rest() {
    let (g, text) = graph(&done("a", ", kind: build"));
    assert_eq!(validate::problems(&g, &text), Vec::<String>::new());

    let disk = stated(&g, resource::Kind::Disk).unwrap();
    assert!(near(disk.peak.quantile(0.5), 9.0) && near(disk.peak.quantile(0.9), 14.0));
    assert!(near(disk.rise, 0.8) && near(disk.stays, 1.0));
    let c = disk.cleanup.unwrap();
    assert!(near(c.after.quantile(0.5), 600.0) && near(c.after.quantile(0.9), 3600.0));
    assert!(near(c.leaves, 0.0));

    let memory = stated(&g, resource::Kind::Memory).unwrap();
    assert!(near(memory.stays, 0.0), "memory goes with the process");
    assert_eq!(memory.cleanup, None);
    assert_eq!(stated(&g, resource::Kind::Processor), None);
}

#[test]
fn a_node_replaces_its_kind_part_by_part() {
    let more = ", kind: build, takes: {disk: {median: 0.2, p90: 0.5, cleanup: {leaves: 0.25}}}";
    let (g, text) = graph(&done("a", more));
    assert_eq!(validate::problems(&g, &text), Vec::<String>::new());
    let s = stated(&g, resource::Kind::Disk).unwrap();
    // Its own peak, also under one unit, and its own share left.
    assert!(near(s.peak.quantile(0.5), 0.2) && near(s.peak.quantile(0.9), 0.5));
    let c = s.cleanup.unwrap();
    assert!(near(c.leaves, 0.25));
    // The kind's rise and time of the cleanup.
    assert!(near(s.rise, 0.8) && near(c.after.quantile(0.5), 600.0));
}

#[test]
fn a_graph_without_takes_reads_and_writes_as_before() {
    let text = format!(
        "schema_version: 1\nprogram: p\nkinds:\n  k: {{prior: {{median: 1h, p90: 2h}}}}\nnodes:\n{}",
        done("a", ", kind: k")
    );
    let g = WorkGraph::parse(&text).unwrap();
    assert_eq!(validate::problems(&g, &text), Vec::<String>::new());
    assert!(!serde_json::to_string(&g).unwrap().contains("takes"));
    for r in resource::IN_GRAPH {
        assert_eq!(stated(&g, r), None);
    }
}

#[test]
fn each_mistake_is_one_line_with_its_place() {
    for (takes, says) in [
        ("{}", "says nothing"),
        ("{median: 9}", "has a median and no p90"),
        ("{p90: 9}", "has a p90 and no median"),
        ("{median: 9, p90: 9}", "p90 9 must be above the median 9"),
        ("{median: 0, p90: 9}", "median 0 must be a number above 0"),
        ("{median: 1, p90: .inf}", "p90 inf must be a number above 0"),
        ("{rise: 1.5}", "rise 1.5 must be a share from 0 to 1"),
        ("{stays: -1}", "stays -1 must be a share from 0 to 1"),
        ("{rise: .nan}", "rise NaN must be a share from 0 to 1"),
        (
            "{cleanup: {median: 1h, p90: 2h, leaves: 2}}",
            "cleanup leaves 2 must be a share from 0 to 1",
        ),
        (
            "{cleanup: {median: soon, p90: 2h}}",
            "cleanup median \"soon\" is not a duration (90s, 45m, 2h, 2d)",
        ),
        (
            "{cleanup: {median: 2h, p90: 1h}}",
            "cleanup p90 must be longer than the median",
        ),
        ("{cleanup: {median: 2h}}", "cleanup has a median and no p90"),
        (
            "{cleanup: {leaves: 0}}",
            "cleanup does not say when it comes",
        ),
    ] {
        // The node has no kind, so no part comes from elsewhere.
        let (g, text) = graph(&done("a", &format!(", takes: {{memory: {takes}}}")));
        let p = validate::problems(&g, &text);
        assert_eq!(p.len(), 1, "{takes}: {p:?}");
        assert!(
            p[0].starts_with(&format!("node a: takes memory {says}")),
            "{}",
            p[0]
        );
    }
}

#[test]
fn a_mistake_in_a_kind_names_the_kind_and_an_unknown_resource_does_not_parse() {
    let text = KINDS.replace("p90: 14", "p90: 4") + &done("a", "");
    let g = WorkGraph::parse(&text).unwrap();
    assert_eq!(
        validate::problems(&g, &text),
        ["kind build: takes disk p90 4 must be above the median 9"]
    );
    let text = KINDS.to_owned() + &done("a", ", takes: {tape: {median: 1, p90: 2}}");
    let e = WorkGraph::parse(&text).unwrap_err();
    assert!(e.contains("tape") && e.contains("processor"), "{e}");
}

#[test]
fn an_account_is_a_kind_of_resource_with_no_takes_in_a_graph_yet() {
    let text = KINDS.to_owned() + &done("a", ", takes: {account: {median: 1, p90: 2}}");
    let g = WorkGraph::parse(&text).unwrap();
    assert_eq!(
        validate::problems(&g, &text),
        [
            "node a: takes account is not planned: an account has no takes in a graph yet; leave it out"
        ]
    );
}
