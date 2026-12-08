//! The foremain integration tests, linked into one binary.
//!
//! Each file in this directory is a module of this binary, under its own
//! name, so `cargo test -p foremain --test it <file>::` runs one file's
//! tests. `forge_live` and `forge_github_live` talk to live forges and are
//! their own targets in `Cargo.toml`.

mod common;
mod hook_fixture;
mod inproc;

#[path = "ascii_art_corpus.rs"]
mod ascii_art_corpus;
#[path = "audit.rs"]
mod audit;
#[path = "automerge_cli.rs"]
mod automerge_cli;
#[path = "build_placement.rs"]
mod build_placement;
#[path = "bus_cli.rs"]
mod bus_cli;
#[path = "ci_gates_pr_overlap.rs"]
mod ci_gates_pr_overlap;
#[path = "cli.rs"]
mod cli;
#[path = "closeout_corrections.rs"]
mod closeout_corrections;
#[path = "closeout_next_id_memory.rs"]
mod closeout_next_id_memory;
#[path = "code_claims.rs"]
mod code_claims;
#[path = "codex_git_fallback.rs"]
mod codex_git_fallback;
#[path = "coldstart_scratch.rs"]
mod coldstart_scratch;
#[path = "config.rs"]
mod config;
#[path = "converge.rs"]
mod converge;
#[path = "doctor_home.rs"]
mod doctor_home;
#[path = "drive_e2e.rs"]
mod drive_e2e;
#[path = "forge.rs"]
mod forge;
#[path = "fun_cli.rs"]
mod fun_cli;
#[path = "gemini_antigravity.rs"]
mod gemini_antigravity;
#[path = "guard_home_root.rs"]
mod guard_home_root;
#[path = "guard_worktree_path.rs"]
mod guard_worktree_path;
#[path = "hook_events.rs"]
mod hook_events;
#[path = "hook_wiring.rs"]
mod hook_wiring;
#[path = "inchworm_cli.rs"]
mod inchworm_cli;
#[path = "issue.rs"]
mod issue;
#[path = "lab.rs"]
mod lab;
#[path = "loop_cmd.rs"]
mod loop_cmd;
#[path = "otel_export.rs"]
mod otel_export;
#[path = "otel_hops.rs"]
mod otel_hops;
#[path = "parity_guards.rs"]
mod parity_guards;
#[path = "parity_inchworm.rs"]
mod parity_inchworm;
#[path = "parity_wait_in_turn.rs"]
mod parity_wait_in_turn;
#[path = "pi_hermes.rs"]
mod pi_hermes;
#[path = "redaction_independent.rs"]
mod redaction_independent;
#[path = "retention.rs"]
mod retention;
#[path = "review.rs"]
mod review;
#[path = "scan_cmd.rs"]
mod scan_cmd;
#[path = "secure_defaults.rs"]
mod secure_defaults;
#[path = "serve_cli.rs"]
mod serve_cli;
#[path = "sessions_cli.rs"]
mod sessions_cli;
#[path = "sessions_ledger.rs"]
mod sessions_ledger;
#[path = "sessions_parity.rs"]
mod sessions_parity;
#[path = "skills_commands.rs"]
mod skills_commands;
#[path = "t3code_host.rs"]
mod t3code_host;
#[path = "team_asks_claims.rs"]
mod team_asks_claims;
#[path = "team_e2e.rs"]
mod team_e2e;
#[path = "team_join.rs"]
mod team_join;
#[path = "team_org.rs"]
mod team_org;
#[path = "team_signers.rs"]
mod team_signers;
#[path = "track.rs"]
mod track;
#[path = "track_start.rs"]
mod track_start;
#[path = "verify_check.rs"]
mod verify_check;
#[path = "wait_cli.rs"]
mod wait_cli;
#[path = "work_parity.rs"]
mod work_parity;
#[path = "worktree_reap.rs"]
mod worktree_reap;

/// A file added to `tests/` is compiled only once it is declared here or
/// given its own `[[test]]` target, because `Cargo.toml` sets
/// `autotests = false`.
#[test]
fn every_test_file_is_compiled() {
    use std::collections::BTreeSet;
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let on_disk: BTreeSet<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "rs"))
        .map(|p| p.file_name().unwrap().to_str().unwrap().to_owned())
        .filter(|n| n != "it.rs")
        .collect();
    let root = include_str!("it.rs");
    let manifest = include_str!("../Cargo.toml");
    let declared: BTreeSet<String> = root
        .lines()
        .filter_map(|l| l.strip_prefix("#[path = \"")?.strip_suffix("\"]"))
        .chain(
            manifest
                .lines()
                .filter_map(|l| l.strip_prefix("path = \"tests/")?.strip_suffix('"')),
        )
        .filter(|n| *n != "it.rs")
        .map(str::to_owned)
        .collect();
    assert_eq!(
        on_disk, declared,
        "every tests/*.rs is declared with #[path] in tests/it.rs or has a [[test]] target in Cargo.toml"
    );
}
