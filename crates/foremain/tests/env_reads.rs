//! Commands read their surroundings from one context
//! (`foremain_sys::ctx`), not from the process environment. This lists the
//! files under `src/` that still read it directly, with how many reads each
//! has. A file may lose reads, never gain them, and no other file may start.
//! When a count falls, lower it here.

use std::collections::BTreeMap;
use std::path::Path;

/// Files that still call `std::env::var` or `std::env::var_os`, and how many
/// times.
const ALLOWED: &[(&str, usize)] = &[
    ("adapter_cmd/codex.rs", 1),
    ("adapter_cmd/doctor.rs", 3),
    ("adapter_cmd/gemini.rs", 1),
    ("adapter_cmd/git.rs", 3),
    ("adapter_cmd/hermes.rs", 2),
    ("adapter_cmd/pi.rs", 2),
    ("adapter_cmd/t3.rs", 1),
    ("bus_status.rs", 1),
    ("canary_cmd.rs", 1),
    ("config_golden.rs", 1),
    ("dag/read.rs", 2),
    ("doctor.rs", 1),
    ("hook/state.rs", 1),
    ("review/collect.rs", 1),
    ("scan_cmd.rs", 4),
    ("sessions/keeper.rs", 1),
    ("skills_install.rs", 2),
    ("team_cmd.rs", 3),
    ("tools/coldstart.rs", 1),
    ("tools/scratch.rs", 2),
    ("track_start.rs", 1),
    ("usage.rs", 1),
];

fn count(dir: &Path, root: &Path, out: &mut BTreeMap<String, usize>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            count(&p, root, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            let n = std::fs::read_to_string(&p)
                .unwrap()
                .matches("std::env::var")
                .count();
            if n > 0 {
                let rel = p.strip_prefix(root).unwrap().to_string_lossy().into_owned();
                out.insert(rel, n);
            }
        }
    }
}

#[test]
fn direct_environment_reads_only_shrink() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found = BTreeMap::new();
    count(&src, &src, &mut found);
    let allowed: BTreeMap<String, usize> =
        ALLOWED.iter().map(|(f, n)| ((*f).to_owned(), *n)).collect();
    let mut wrong = Vec::new();
    for (f, n) in &found {
        match allowed.get(f) {
            None => wrong.push(format!(
                "{f}: {n} new direct read(s); take them from the command's context (foremain_sys::ctx)"
            )),
            Some(a) if n > a => wrong.push(format!(
                "{f}: {n} direct reads, up from {a}; take the new ones from the command's context"
            )),
            Some(a) if n < a => wrong.push(format!(
                "{f}: {n} direct reads, down from {a}; lower its entry in ALLOWED"
            )),
            Some(_) => {}
        }
    }
    for f in allowed.keys().filter(|f| !found.contains_key(*f)) {
        wrong.push(format!(
            "{f}: no direct reads left; remove its entry from ALLOWED"
        ));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
