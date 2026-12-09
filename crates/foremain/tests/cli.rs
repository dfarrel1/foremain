//! The command surface, run through the built binary.

use std::process::{Command, Output};

fn foremain(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_foremain"))
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("run foremain")
}

#[test]
fn version_prints_the_crate_version() {
    let o = foremain(&["--version"]);
    assert!(o.status.success());
    assert_eq!(
        String::from_utf8_lossy(&o.stdout).trim(),
        format!("foremain {}", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn every_unbuilt_command_says_so_and_exits_2() {
    let mut count = 0;
    for g in foremain::COMMANDS {
        let mut paths: Vec<Vec<&str>> = Vec::new();
        if g.verbs.is_empty() {
            paths.push(vec![g.name]);
        } else {
            for v in g.verbs {
                paths.push(vec![g.name, v]);
            }
        }
        for p in paths {
            if foremain::is_built(&p) {
                continue;
            }
            let mut args = p.clone();
            args.extend(["--some-flag", "value"]);
            let o = foremain(&args);
            assert_eq!(o.status.code(), Some(2), "{p:?}");
            let err = String::from_utf8_lossy(&o.stderr);
            assert!(
                err.contains(&format!("foremain {}: designed, not built", p.join(" "))),
                "{p:?}: {err}"
            );
            count += 1;
        }
    }
    // Phase 6 built top, map, asks and sessions; phase 7 built `fun` and its
    // six verbs; design 30.4 built `peripheral converge`; phase 8 built `loop`
    // and its five verbs; design 15.8 built `scan`.
    assert!(count >= 5, "surface shrank: {count} stubs");
}

#[test]
fn doctor_json_is_a_report() {
    let o = foremain(&["doctor", "--json"]);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).expect("json");
    assert_eq!(v["schema_version"], 1);
    assert!(
        v["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["id"] == "git")
    );
    assert_eq!(o.status.success(), v["ok"].as_bool().unwrap());
}

#[test]
fn no_personal_exits_1_with_file_line() {
    let t = tempfile::tempdir().unwrap();
    std::fs::write(t.path().join("x.md"), "ok\nssh build01.corp\n").unwrap(); // no-personal: allow
    let root = t.path().to_str().unwrap();
    let cfg = tempfile::tempdir().unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_foremain"))
        .args(["ci", "no-personal", "--root", root])
        .env("XDG_CONFIG_HOME", cfg.path())
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stdout).contains("x.md:2: host name: build01.corp")); // no-personal: allow
}

#[test]
fn no_personal_reads_the_needles_file_from_xdg() {
    let t = tempfile::tempdir().unwrap();
    std::fs::write(t.path().join("x.md"), "plain words\n").unwrap();
    let cfg = tempfile::tempdir().unwrap();
    std::fs::create_dir(cfg.path().join("foremain")).unwrap();
    std::fs::write(cfg.path().join("foremain/needles"), "PLAIN\n").unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_foremain"))
        .args(["ci", "no-personal", "--root", t.path().to_str().unwrap()])
        .env("XDG_CONFIG_HOME", cfg.path())
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(1));
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(out.contains("x.md:1: private string: needle #1"), "{out}");
}

/// Unbuilt command paths below the design surface's group-and-verb depth.
const UNBUILT_DEEPER: &[&[&str]] = &[
    &["converge", "service"],
    &["peripheral", "converge", "service"],
];

/// Every command path that answers "designed, not built".
fn unbuilt_paths() -> Vec<Vec<&'static str>> {
    let mut out: Vec<Vec<&str>> = Vec::new();
    for g in foremain::COMMANDS {
        if g.verbs.is_empty() {
            if !foremain::is_built(&[g.name]) {
                out.push(vec![g.name]);
            }
            continue;
        }
        for v in g.verbs {
            if !foremain::is_built(&[g.name, v]) {
                out.push(vec![g.name, v]);
            }
        }
    }
    out.extend(UNBUILT_DEEPER.iter().map(|p| p.to_vec()));
    out
}

/// Each heading of a `--help` with the first word of every row under it.
fn sections(help: &str) -> Vec<(String, Vec<String>)> {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for l in help.lines() {
        if let Some(h) = l.strip_suffix(':').filter(|h| !h.starts_with(' ')) {
            out.push((h.to_owned(), Vec::new()));
        } else if let (Some(row), Some((_, rows))) = (l.strip_prefix("  "), out.last_mut())
            && !row.starts_with(' ')
        {
            rows.extend(row.split_whitespace().next().map(str::to_owned));
        }
    }
    out
}

/// The command names `--help` lists: the rows of "Commands:" or, in the
/// root help, of each area.
fn listed_commands(help: &str) -> Vec<String> {
    sections(help)
        .into_iter()
        .filter(|(h, _)| !matches!(h.as_str(), "Options" | "Arguments" | "Start here"))
        .flat_map(|(_, rows)| rows)
        .filter(|c| c != "help")
        .collect()
}

fn help_of(parent: &[&str]) -> String {
    let mut args = parent.to_vec();
    args.push("--help");
    let o = foremain(&args);
    assert!(o.status.success(), "{args:?}");
    String::from_utf8_lossy(&o.stdout).into_owned()
}

#[test]
fn help_lists_no_unbuilt_command() {
    let paths = unbuilt_paths();
    assert!(paths.len() >= 6, "unbuilt paths: {paths:?}");
    for p in &paths {
        let (name, parent) = p.split_last().unwrap();
        let listed = listed_commands(&help_of(parent));
        assert!(
            !listed.iter().any(|c| c == name),
            "{p:?} listed: {listed:?}"
        );
    }
    // A group none of whose verbs is built is left out of the root help.
    let root = listed_commands(&help_of(&[]));
    assert!(root.len() > 30, "root help lists {root:?}");
    for g in foremain::COMMANDS {
        let built = if g.verbs.is_empty() {
            foremain::is_built(&[g.name])
        } else {
            g.verbs.iter().any(|v| foremain::is_built(&[g.name, v]))
        };
        assert_eq!(root.iter().any(|c| c == g.name), built, "{}", g.name);
    }
    // `peripheral converge` is `converge` under a second name.
    assert!(!listed_commands(&help_of(&["peripheral"])).contains(&"converge".to_owned()));
    assert!(help_of(&["peripheral"]).contains("`foremain converge`"));
    assert!(!help_of(&["adopt"]).contains("--ci"));
}

#[test]
fn no_visible_command_or_flag_says_not_built() {
    fn walk(c: &clap::Command, path: &str, bad: &mut Vec<String>) {
        for a in c.get_arguments().filter(|a| !a.is_hide_set()) {
            if a.get_help()
                .is_some_and(|h| h.to_string().contains("not built"))
            {
                bad.push(format!("{path} {}", a.get_id()));
            }
        }
        for s in c.get_subcommands().filter(|s| !s.is_hide_set()) {
            let p = format!("{path} {}", s.get_name());
            if s.get_about()
                .is_some_and(|h| h.to_string().contains("not built"))
            {
                bad.push(p.clone());
            }
            walk(s, &p, bad);
        }
    }
    let mut bad = Vec::new();
    walk(&foremain::command(), "foremain", &mut bad);
    assert!(bad.is_empty(), "visible but not built: {bad:?}");
}

#[test]
fn hidden_commands_still_answer() {
    for p in UNBUILT_DEEPER {
        let o = foremain(p);
        assert_eq!(o.status.code(), Some(2), "{p:?}");
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(err.contains("designed, not built"), "{p:?}: {err}");
    }
    let t = tempfile::tempdir().unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_foremain"))
        .args(["adopt", "--ci"])
        .current_dir(t.path())
        .output()
        .unwrap();
    assert_eq!(o.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("foremain adopt --ci: designed, not built")
    );
    // The hidden second name runs the same command as `converge`.
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_foremain"))
            .args(args)
            .env("HOME", t.path())
            .env_remove("XDG_CONFIG_HOME")
            .env_remove("XDG_STATE_HOME")
            .output()
            .unwrap()
    };
    let a = run(&["converge", "status", "--json"]);
    let b = run(&["peripheral", "converge", "status", "--json"]);
    assert_eq!(a.status.code(), b.status.code());
    assert_eq!(a.stdout, b.stdout);
}

#[test]
fn root_help_matches_its_golden_file() {
    let path = format!(
        "{}/tests/fixtures/root-help.txt",
        env!("CARGO_MANIFEST_DIR")
    );
    let got = help_of(&[]);
    if std::env::var_os("FOREMAIN_UPDATE_GOLDEN").is_some() {
        std::fs::write(&path, &got).unwrap();
    }
    let want = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{path}: {e}; run with FOREMAIN_UPDATE_GOLDEN=1"));
    assert_eq!(
        got, want,
        "run with FOREMAIN_UPDATE_GOLDEN=1 to accept a deliberate change"
    );
    // With no command the same help goes to standard error, exit 2.
    let o = foremain(&[]);
    assert_eq!(o.status.code(), Some(2));
    assert_eq!(String::from_utf8_lossy(&o.stderr), got);
}

#[test]
fn root_help_lists_every_command_once_under_its_area() {
    let sections = sections(&help_of(&[]));
    let heads: Vec<&str> = sections.iter().map(|(h, _)| h.as_str()).collect();
    let areas: Vec<&str> = foremain::Area::ALL.iter().map(|a| a.title()).collect();
    assert_eq!(heads, [&areas[..], &["Options", "Start here"]].concat());
    let root = foremain::command();
    let visible: Vec<&str> = root
        .get_subcommands()
        .filter(|c| !c.is_hide_set())
        .map(clap::Command::get_name)
        .collect();
    for name in visible {
        let Some(g) = foremain::COMMANDS.iter().find(|g| g.name == name) else {
            panic!("{name} is not in COMMANDS");
        };
        let under: Vec<&str> = sections
            .iter()
            .filter(|(_, rows)| rows.iter().any(|r| r == name))
            .map(|(h, _)| h.as_str())
            .collect();
        assert_eq!(under, [g.area.title()], "{name}");
    }
    let start = &sections.last().unwrap().1;
    assert!(start.iter().all(|w| w == "foremain"), "{start:?}");
    let help = help_of(&[]);
    for line in [
        "foremain doctor ",
        "foremain adapter install <harness> ",
        "foremain adopt ",
        "foremain track start <name> ",
    ] {
        assert!(help.contains(line), "{line}");
    }
}

#[test]
fn design_references_are_in_long_help_only() {
    fn walk(c: &clap::Command, path: &str, bad: &mut Vec<String>) {
        for s in c.get_subcommands().filter(|s| !s.is_hide_set()) {
            let p = format!("{path} {}", s.get_name());
            if s.get_about()
                .is_some_and(|a| a.to_string().contains("(design "))
            {
                bad.push(p.clone());
            }
            walk(s, &p, bad);
        }
    }
    let mut bad = Vec::new();
    walk(&foremain::command(), "foremain", &mut bad);
    assert!(bad.is_empty(), "design reference in a short about: {bad:?}");
    let o = foremain(&["audit", "--help"]);
    assert!(String::from_utf8_lossy(&o.stdout).contains("(design 35)"));
    assert_eq!(
        foremain::without_design_refs(
            "Read-only review (design 15.2); the daily review (design 15.10)"
        ),
        "Read-only review; the daily review"
    );
    assert_eq!(
        foremain::without_design_refs("Exit 3 (the plain-git floor, design 21.4)"),
        "Exit 3 (the plain-git floor)"
    );
    assert_eq!(
        foremain::without_design_refs("Experiments (docs/experiments.md)"),
        "Experiments"
    );
}

/// One line per visible command path: the path, whether it takes `--json`
/// (`json`, `format` for `--format json`, or `-`), then its arguments.
fn surface_lines(c: &clap::Command, path: &str, out: &mut Vec<String>) {
    let mut json = "-";
    let mut args = Vec::new();
    for a in c.get_arguments() {
        if a.is_hide_set() || matches!(a.get_id().as_str(), "help" | "version") {
            continue;
        }
        let takes = !a.is_positional() && a.get_action().takes_values();
        if a.get_long() == Some("json") {
            json = "json";
        } else if a.get_long() == Some("format")
            && a.get_possible_values()
                .iter()
                .any(|v| v.get_name() == "json")
        {
            json = "format";
        }
        let name = if a.is_positional() {
            let v = a
                .get_value_names()
                .and_then(|v| v.first())
                .map_or_else(|| a.get_id().to_string(), ToString::to_string);
            let many = matches!(a.get_action(), clap::ArgAction::Append)
                || a.get_num_args().is_some_and(|n| n.max_values() > 1);
            format!("<{v}>{}", if many { "..." } else { "" })
        } else {
            let flag = a.get_long().map_or_else(
                || format!("-{}", a.get_short().unwrap_or('?')),
                |l| format!("--{l}"),
            );
            if takes { format!("{flag}=") } else { flag }
        };
        args.push(name);
    }
    out.push(
        format!("{path}  json:{json}  {}", args.join(" "))
            .trim_end()
            .to_owned(),
    );
    for s in c.get_subcommands().filter(|s| !s.is_hide_set()) {
        surface_lines(s, &format!("{path} {}", s.get_name()), out);
    }
}

#[test]
fn command_surface_matches_its_golden_file() {
    let path = format!(
        "{}/tests/fixtures/cli-surface.txt",
        env!("CARGO_MANIFEST_DIR")
    );
    let mut lines = Vec::new();
    surface_lines(&foremain::command(), "foremain", &mut lines);
    let got = lines.join("\n") + "\n";
    if std::env::var_os("FOREMAIN_UPDATE_GOLDEN").is_some() {
        std::fs::write(&path, &got).unwrap();
    }
    let want = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{path}: {e}; run with FOREMAIN_UPDATE_GOLDEN=1"));
    assert_eq!(
        got, want,
        "the command surface changed; run with FOREMAIN_UPDATE_GOLDEN=1 to accept a deliberate change"
    );
    assert!(
        lines.len() > 100,
        "surface walk found {} paths",
        lines.len()
    );
}

#[test]
fn each_command_row_builds_the_command_it_names() {
    let mut names: Vec<&str> = foremain::COMMANDS.iter().map(|g| g.name).collect();
    for g in foremain::COMMANDS {
        assert_eq!((g.command)(g).get_name(), g.name);
    }
    let n = names.len();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), n, "a command name is used twice");
    // A verb with its own verbs counts as built when one of them is.
    assert!(foremain::is_built(&["peripheral", "resources"]));
    assert!(!foremain::is_built(&["converge", "service"]));
}
