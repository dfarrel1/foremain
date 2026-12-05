//! `guard.build-placement` (design 30.9) on commands as the hook parses
//! them.

use foremain_core::guard::build_placement::{Placement, Target, check};
use foremain_core::guard::{GuardContext, GuardId, Refusal};
use regex::Regex;

fn parse(cmd: &str) -> foremain_core::command::ParsedCommand {
    foremain_shell::parse(cmd)
}

fn placement() -> Placement {
    Placement {
        machine: "laptop".into(),
        interactive: true,
        heavy: vec![Regex::new(r"^make\b").unwrap()],
        targets: vec![
            Target {
                machine: "workhorse".into(),
                route: "workhorse".into(),
                load_per_core: Some(0.6),
                disk_free: Some(50_000_000_000),
                age_min: Some(4),
            },
            Target {
                machine: "cloud-workhorse".into(),
                route: "cloud-workhorse".into(),
                load_per_core: Some(0.05),
                disk_free: Some(400_000_000_000),
                age_min: Some(2),
            },
        ],
    }
}

fn ctx() -> GuardContext {
    let mut c = GuardContext::new("/home/p/src/repo");
    c.home = Some("/home/p".into());
    c
}

fn run(cmd: &str, p: &Placement) -> Option<Refusal> {
    check(&parse(cmd), p, &ctx())
}

#[test]
fn a_cargo_build_on_an_interactive_machine_names_the_least_loaded_build_machine() {
    let r = run(
        "cd crates && cargo +nightly -q test --workspace",
        &placement(),
    )
    .unwrap();
    assert_eq!(r.guard, GuardId::BuildPlacement);
    assert_eq!(r.what, "cargo test");
    assert!(
        r.text.contains(
            "Run it on cloud-workhorse (load 0.05 per core, 400 GB free, read 2 min ago)"
        ),
        "{}",
        r.text
    );
    assert!(
        r.text
            .contains("ssh cloud-workhorse 'cd ~/src/repo && cargo +nightly -q test --workspace'"),
        "{}",
        r.text
    );
    assert!(
        r.text.contains("Other build machines: workhorse."),
        "{}",
        r.text
    );
    assert!(run("make -j8 all", &placement()).is_some());
}

#[test]
fn light_commands_build_machines_and_unconfigured_roles_pass() {
    for c in [
        "cargo fmt --all",
        "cargo --version",
        "git status",
        "ssh cloud-workhorse 'cargo test'",
    ] {
        assert_eq!(run(c, &placement()), None, "{c}");
    }
    let mut p = placement();
    p.interactive = false;
    assert_eq!(run("cargo test", &p), None);
    let mut p = placement();
    p.targets.clear();
    assert_eq!(run("cargo test", &p), None);
}

#[test]
fn the_override_needs_a_stated_reason() {
    let p = placement();
    assert!(run("FOREMAIN_ALLOW=build-placement cargo test", &p).is_some());
    assert_eq!(
        run(
            "FOREMAIN_ALLOW=build-placement FOREMAIN_REASON='offline on a plane' cargo test",
            &p
        ),
        None
    );
}

#[test]
fn a_build_machine_with_no_reading_comes_after_those_with_one() {
    let mut p = placement();
    p.targets.insert(
        0,
        Target {
            machine: "spare".into(),
            route: "spare".into(),
            load_per_core: None,
            disk_free: None,
            age_min: None,
        },
    );
    let names: Vec<&str> = p.ranked().iter().map(|t| t.machine.as_str()).collect();
    assert_eq!(names, ["cloud-workhorse", "workhorse", "spare"]);
    p.targets.retain(|t| t.machine == "spare");
    let r = run("cargo build", &p).unwrap();
    assert!(r.text.contains("no recent reading"), "{}", r.text);
}
