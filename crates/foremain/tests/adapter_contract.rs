//! What `foremain adapter` does for every harness, reached through
//! `Harness::ALL` and its spec, never by name: a harness wired through
//! config files fails status before install, changes nothing on a dry run,
//! passes status after install, changes no bytes on a second install, and
//! uninstall puts every file back as it was; a plugin harness's install
//! writes nothing.

mod hook_fixture;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use foremain_adapters::{Harness, Scope, Wiring, spec};
use hook_fixture::{BIN, Fixture};

/// The harnesses `adapter` still wires by name; every other harness is
/// wired through its spec.
const WIRED_BY_NAME: &[&str] = &["pi", "hermes"];

type Tree = BTreeMap<PathBuf, Vec<u8>>;

/// Every file under `dir` with its bytes, leaving out `skip` (the state
/// directory, where backups go) and git's own directories.
fn files_under(dir: &Path, skip: &Path, out: &mut Tree) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p == skip || p.file_name().is_some_and(|n| n == ".git") {
            continue;
        }
        if p.is_dir() {
            files_under(&p, skip, out);
        } else {
            let bytes = std::fs::read(&p).unwrap();
            out.insert(p, bytes);
        }
    }
}

/// The sandbox's files: the home directory, the repositories and the
/// config directory.
fn snapshot(f: &Fixture) -> Tree {
    let mut t = Tree::new();
    files_under(&f.root, &f.state, &mut t);
    t
}

/// The paths added, removed or changed from `a` to `b`.
fn changed(a: &Tree, b: &Tree) -> Vec<PathBuf> {
    let paths: BTreeSet<&PathBuf> = a.keys().chain(b.keys()).collect();
    paths
        .into_iter()
        .filter(|p| a.get(*p) != b.get(*p))
        .cloned()
        .collect()
}

fn adapter(f: &Fixture, verb: &str, h: Harness, scope: Scope, more: &[&str]) -> Output {
    let mut args = vec!["adapter", verb, h.name()];
    if scope == Scope::User {
        args.push("--user");
    }
    args.extend_from_slice(more);
    Command::new(BIN)
        .args(&args)
        .current_dir(&f.repo)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", &f.home)
        .env("XDG_STATE_HOME", &f.state)
        .env("XDG_CONFIG_HOME", f.root.join("config"))
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("run foremain")
}

fn said(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn assert_ok(o: &Output, what: &str) {
    assert!(o.status.success(), "{what}\n{}", said(o));
}

fn check_file_wiring(h: Harness, scope: Scope) {
    let at = format!("{h} {}", scope.name());
    let f = Fixture::for_harness(h.name());
    let before = snapshot(&f);

    let o = adapter(&f, "status", h, scope, &[]);
    assert!(
        !o.status.success(),
        "{at}: status passes before install\n{}",
        said(&o)
    );

    let o = adapter(&f, "install", h, scope, &[]);
    assert_ok(&o, &format!("{at}: dry run"));
    assert_eq!(
        changed(&before, &snapshot(&f)),
        Vec::<PathBuf>::new(),
        "{at}: the dry run changed files"
    );

    let o = adapter(&f, "install", h, scope, &["--apply"]);
    assert_ok(&o, &format!("{at}: install --apply"));
    let installed = snapshot(&f);
    assert_ne!(
        changed(&before, &installed),
        Vec::<PathBuf>::new(),
        "{at}: install --apply wrote nothing"
    );
    let o = adapter(&f, "status", h, scope, &[]);
    assert_ok(&o, &format!("{at}: status after install"));

    let o = adapter(&f, "install", h, scope, &["--apply"]);
    assert_ok(&o, &format!("{at}: second install --apply"));
    assert_eq!(
        changed(&installed, &snapshot(&f)),
        Vec::<PathBuf>::new(),
        "{at}: a second install changed files"
    );

    let o = adapter(&f, "uninstall", h, scope, &["--apply"]);
    assert_ok(&o, &format!("{at}: uninstall --apply"));
    assert_eq!(
        changed(&before, &snapshot(&f)),
        Vec::<PathBuf>::new(),
        "{at}: uninstall left the tree changed"
    );
}

#[test]
fn file_wired_harnesses_install_check_and_uninstall_cleanly() {
    let mut checked = Vec::new();
    for h in Harness::ALL {
        let Wiring::Files(wiring) = spec(h).wiring else {
            continue;
        };
        for scope in wiring.scopes() {
            check_file_wiring(h, scope);
            checked.push(format!("{h} {}", scope.name()));
        }
    }
    assert_ne!(
        checked,
        Vec::<String>::new(),
        "no harness is wired through files"
    );
}

#[test]
fn plugin_harnesses_say_so_and_write_nothing() {
    for h in Harness::ALL {
        let Wiring::Plugin(note) = spec(h).wiring else {
            continue;
        };
        let f = Fixture::for_harness(h.name());
        let before = snapshot(&f);
        for verb in ["install", "uninstall"] {
            let o = adapter(&f, verb, h, Scope::Project, &["--apply"]);
            assert_ok(&o, &format!("{h}: {verb} --apply"));
            assert_eq!(
                String::from_utf8_lossy(&o.stdout),
                format!("{}\n", note(verb))
            );
        }
        assert_eq!(
            changed(&before, &snapshot(&f)),
            Vec::<PathBuf>::new(),
            "{h}: a plugin harness's install wrote files"
        );
    }
}

#[test]
fn only_pi_and_hermes_are_wired_by_name() {
    let by_name: Vec<&str> = Harness::ALL
        .into_iter()
        .filter(|h| matches!(spec(*h).wiring, Wiring::Command))
        .map(Harness::name)
        .collect();
    assert_eq!(by_name, WIRED_BY_NAME);
}
