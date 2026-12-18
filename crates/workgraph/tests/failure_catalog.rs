//! docs/failure-catalog.md and docs/failure-catalog.yaml describe the same
//! 42 failure modes: the page's tables and the data must agree, and every
//! F-number either cites must be a row of docs/workgraph-failure-modes.md.

use std::collections::{BTreeMap, BTreeSet};

use regex::Regex;
use serde_norway::Value;

const PAGE: &str = include_str!("../../../docs/failure-catalog.md");
const DATA: &str = include_str!("../../../docs/failure-catalog.yaml");
const ROWS: &str = include_str!("../../../docs/workgraph-failure-modes.md");

/// One mode as the page's tables show it.
#[derive(Debug)]
struct Mode {
    name: String,
    section: String,
    seen: u64,
    related: Vec<String>,
    status: String,
}

fn cells(line: &str) -> Vec<String> {
    line.trim()
        .trim_matches('|')
        .split('|')
        .map(|c| c.trim().to_owned())
        .collect()
}

/// The modes of the page's mode tables, by id, and the counts table.
fn page() -> (BTreeMap<String, Mode>, BTreeMap<String, u64>) {
    let fnum = Regex::new(r"\bF\d+\b").unwrap();
    let (mut modes, mut counts) = (BTreeMap::new(), BTreeMap::new());
    let mut section = String::new();
    for line in PAGE.lines() {
        if let Some(h) = line.strip_prefix("## ") {
            h.clone_into(&mut section);
            continue;
        }
        if section == "Counts by mechanism" && line.starts_with("| ") {
            let c = cells(line);
            if let Ok(n) = c[2].trim_matches('*').parse::<u64>() {
                counts.insert(c[0].clone(), n);
            }
            continue;
        }
        let Some(rest) = line.strip_prefix("| FM-") else {
            continue;
        };
        if section == "The five that cost the most" {
            continue;
        }
        let c = cells(line);
        assert_eq!(c.len(), 6, "{line}");
        let (num, name) = rest.split_once(' ').unwrap();
        let seen = c[2].split([',', ' ']).next().unwrap();
        let id = format!("FM-{num}");
        let mode = Mode {
            name: name.split(" |").next().unwrap().to_owned(),
            section: section.clone(),
            seen: seen
                .parse()
                .unwrap_or_else(|_| panic!("{id}: seen {}", c[2])),
            related: fnum
                .find_iter(&c[2])
                .map(|m| m.as_str().to_owned())
                .collect(),
            status: c[5].clone(),
        };
        assert!(modes.insert(id.clone(), mode).is_none(), "{id} twice");
    }
    (modes, counts)
}

fn text(v: &Value, key: &str) -> String {
    v[key]
        .as_str()
        .unwrap_or_else(|| panic!("{key}: {v:?}"))
        .to_owned()
}

#[test]
fn the_page_and_the_data_describe_the_same_modes() {
    let data: Value = serde_norway::from_str(DATA).expect("the YAML parses");
    let (modes, counts) = page();
    let entries = data["modes"].as_sequence().expect("modes");
    let ids: BTreeSet<String> = entries.iter().map(|m| text(m, "id")).collect();
    assert_eq!(ids.len(), entries.len(), "ids are unique");
    assert_eq!(ids, modes.keys().cloned().collect(), "the same ids");
    for m in entries {
        let id = text(m, "id");
        let row = &modes[&id];
        let mechanism = text(m, "mechanism").replace('/', " and ");
        let status = format!(
            "{} / {}",
            text(&m["status"], "detection"),
            text(&m["status"], "prevention")
        );
        let related: BTreeSet<String> = m["related"]
            .as_sequence()
            .unwrap_or_else(|| panic!("{id}: related"))
            .iter()
            .map(|f| f.as_str().unwrap().to_owned())
            .collect();
        assert_eq!(row.name, text(m, "name"), "{id} name");
        assert_eq!(Some(row.seen), m["seen_count"].as_u64(), "{id} seen");
        let cited: BTreeSet<String> = row.related.iter().cloned().collect();
        assert_eq!(cited, related, "{id} F-numbers");
        assert_eq!(row.status, status, "{id} status");
        assert!(
            row.section.to_lowercase().starts_with(&mechanism),
            "{id}: {mechanism} under {}",
            row.section
        );
    }
    // The counts table: one line per section, and the total.
    for (name, n) in &counts {
        if name == "**Total**" {
            assert_eq!(Ok(*n), u64::try_from(modes.len()), "total");
            continue;
        }
        let under = modes
            .values()
            .filter(|m| name.starts_with(&m.section))
            .count();
        assert_eq!(u64::try_from(under), Ok(*n), "{name}");
    }
}

#[test]
fn every_cited_f_number_is_a_row_of_the_failure_log() {
    // A row that merges two failures carries both numbers (`F28+F29`).
    let fnum = Regex::new(r"F\d+").unwrap();
    let known: BTreeSet<String> = ROWS
        .lines()
        .filter(|l| l.starts_with("| F"))
        .flat_map(|l| {
            fnum.find_iter(&cells(l)[0])
                .map(|m| m.as_str().to_owned())
                .collect::<Vec<_>>()
        })
        .collect();
    assert!(known.len() > 100, "{} rows read", known.len());
    let (modes, _) = page();
    for (id, m) in &modes {
        for f in &m.related {
            assert!(known.contains(f), "{id} cites {f}, not a row");
        }
    }
}
