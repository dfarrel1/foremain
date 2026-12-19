//! `foremain host check` (design 47.6) on a fixture machine: a directory
//! tree with unit files, scripts, a cron table and a role's declaration.

mod inproc;

use std::fs;
use std::os::unix::fs::PermissionsExt as _;

use inproc::{Fixture, Run};
use serde_json::Value;

const HOME: &str = "srv/agent";

fn script(f: &Fixture, rel: &str, text: &str) {
    let p = f.write(rel, text);
    fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap();
}

/// A machine that matches its declaration, with one unit, tool and file.
fn machine() -> Fixture {
    let f = Fixture::new();
    f.write(
        "etc/foremain/work-host.json",
        r#"{"schema_version": 1, "user": "agent", "home": "/srv/agent",
            "user_units": ["abusd.service"], "system_units": [],
            "tools": ["abusd"], "files": ["/etc/example/managed.json"]}"#,
    );
    f.write(
        &format!("{HOME}/.config/systemd/user/abusd.service"),
        "[Unit]\nDescription=agent bus daemon\n[Service]\nExecStart=%h/.local/bin/abusd run\n",
    );
    script(&f, &format!("{HOME}/.local/bin/abusd"), "#!/bin/sh\n");
    f.write("etc/example/managed.json", "{}");
    f
}

fn check(f: &Fixture, more: &[&str]) -> Run {
    let root = f.root.to_str().unwrap();
    let mut args = vec!["host", "check", "--root", root];
    args.extend(more);
    f.run(&args)
}

fn json(f: &Fixture) -> Value {
    let r = check(f, &["--json"]);
    assert_eq!(r.code, 0, "{}", r.err);
    serde_json::from_str(&r.out).unwrap()
}

fn find<'a>(v: &'a Value, list: &str, path: &str) -> &'a Value {
    v[list]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["path"] == path)
        .unwrap_or_else(|| panic!("{path} is not in {list}: {v:#}"))
}

#[test]
fn a_machine_that_matches_its_declaration_is_clean() {
    let f = machine();
    let r = check(&f, &["--strict"]);
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    let v = json(&f);
    assert_eq!(v["schema_version"], 1);
    assert_eq!(v["present"].as_array().unwrap().len(), 3, "{v:#}");
    assert_eq!(v["missing"].as_array().unwrap().len(), 0, "{v:#}");
    assert_eq!(v["undeclared"].as_array().unwrap().len(), 0, "{v:#}");
}

#[test]
fn a_declared_piece_that_is_gone_is_missing() {
    let f = machine();
    fs::remove_file(f.root.join(HOME).join(".local/bin/abusd")).unwrap();
    fs::remove_file(f.root.join("etc/example/managed.json")).unwrap();
    let v = json(&f);
    find(&v, "missing", "/srv/agent/.local/bin/abusd");
    find(&v, "missing", "/etc/example/managed.json");
    assert_eq!(check(&f, &["--strict"]).code, 1);
    assert_eq!(check(&f, &[]).code, 0);
}

#[test]
fn hand_built_pieces_are_listed_with_the_scripts_they_run() {
    let f = machine();
    script(
        &f,
        &format!("{HOME}/notes/rotate.sh"),
        "#!/usr/bin/env bash\n\n# Moves lanes to the next account.\nset -e\n",
    );
    f.write(&format!("{HOME}/notes/watch.py"), "# not executable\n");
    f.write(
        &format!("{HOME}/.config/systemd/user/rotate.service"),
        "[Unit]\nDescription=rotate\n[Service]\nExecStart=/bin/sh -c 'cd / && \\\n  exec %h/notes/rotate.sh'\n",
    );
    f.write(
        &format!("{HOME}/.config/systemd/user/rotate.timer"),
        "[Timer]\nOnCalendar=hourly\n",
    );
    f.write(
        "var/spool/cron/crontabs/agent",
        "# a comment\nMAILTO=x\n*/5 * * * * python3 ~/notes/watch.py --pass hunter2 >> /dev/null\n",
    );
    script(&f, &format!("{HOME}/bin/mine"), "#!/bin/sh\n# Mine.\n");

    let v = json(&f);
    let rotate = find(&v, "undeclared", "/srv/agent/notes/rotate.sh");
    assert_eq!(rotate["purpose"], "Moves lanes to the next account.");
    let unit = find(
        &v,
        "undeclared",
        "/srv/agent/.config/systemd/user/rotate.service",
    );
    assert_eq!(unit["runs"][0], "/srv/agent/notes/rotate.sh");
    let timer = find(
        &v,
        "undeclared",
        "/srv/agent/.config/systemd/user/rotate.timer",
    );
    assert_eq!(timer["schedule"], "OnCalendar=hourly");
    let cron = find(&v, "undeclared", "crontab of agent");
    assert_eq!(cron["schedule"], "*/5 * * * *");
    assert_eq!(cron["runs"][0], "/srv/agent/notes/watch.py");
    find(&v, "undeclared", "/srv/agent/notes/watch.py");
    let mine = find(&v, "undeclared", "/srv/agent/bin/mine");
    assert_eq!(mine["purpose"], "Mine.");
    assert_eq!(v["undeclared"].as_array().unwrap().len(), 6, "{v:#}");

    let text = check(&f, &[]).out;
    assert!(text.contains("present and not declared: 6"), "{text}");
    assert!(!text.contains("hunter2"), "{text}");
    assert!(!v.to_string().contains("hunter2"), "{v:#}");
}

#[test]
fn links_snaps_and_package_files_are_not_hand_built() {
    let f = machine();
    let sys = f.root.join("etc/systemd/system");
    f.write("etc/systemd/system/snap-core-1.mount", "[Mount]\n");
    f.write("etc/systemd/system/packaged.service", "[Service]\n");
    f.write("etc/cron.d/e2scrub_all", "30 3 * * 0 root /sbin/e2scrub\n");
    f.write(
        "var/lib/dpkg/status",
        "Package: x\nConffiles:\n /etc/cron.d/e2scrub_all abc\n /etc/systemd/system/packaged.service def\n",
    );
    std::os::unix::fs::symlink("/usr/lib/systemd/system/x.service", sys.join("x.service")).unwrap();
    assert_eq!(check(&f, &["--strict"]).code, 0, "{}", check(&f, &[]).out);
    f.write("etc/cron.d/mine", "0 1 * * * root /usr/bin/true\n");
    let v = json(&f);
    assert_eq!(
        find(&v, "undeclared", "/etc/cron.d/mine")["schedule"],
        "0 1 * * *"
    );
}

#[test]
fn a_file_under_a_credential_path_is_never_opened() {
    let f = machine();
    script(
        &f,
        &format!("{HOME}/.ssh/helper"),
        "#!/bin/sh\n# key material\n",
    );
    script(
        &f,
        &format!("{HOME}/bin/forge-token"),
        "#!/bin/sh\n# key material\n",
    );
    // A harmless name that leads into a credential directory.
    std::os::unix::fs::symlink(
        f.root.join(HOME).join(".ssh/helper"),
        f.root.join(HOME).join("bin/harmless"),
    )
    .unwrap();
    f.write(
        &format!("{HOME}/.config/systemd/user/h.service"),
        "[Service]\nExecStart=%h/.ssh/helper\n",
    );
    let v = json(&f);
    for p in [".ssh/helper", "bin/forge-token", "bin/harmless"] {
        let piece = find(&v, "undeclared", &format!("/srv/agent/{p}"));
        assert!(piece.get("purpose").is_none(), "{piece:#}");
    }
}

#[test]
fn a_bad_or_absent_declaration_is_refused() {
    let f = Fixture::new();
    let r = check(&f, &[]);
    assert_eq!(r.code, 2);
    assert!(r.err.contains("--declared"), "{}", r.err);
    let p = f.write("d.json", r#"{"schema_version": 1, "surprise": true}"#);
    let r = check(&f, &["--declared", p.to_str().unwrap()]);
    assert_eq!(r.code, 2);
    assert!(r.err.contains("surprise"), "{}", r.err);
}
