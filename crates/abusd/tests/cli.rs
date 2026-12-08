//! The command line: help and version on stdout with exit 0, and usage
//! errors with exit 2 before any configuration is read.

use std::process::{Command, Output};

/// abusd in an empty home, so a command that read configuration before its
/// arguments would fail on the missing party instead of on usage.
fn abusd(args: &[&str]) -> Output {
    let home = tempfile::tempdir().unwrap();
    Command::new(env!("CARGO_BIN_EXE_abusd"))
        .args(args)
        .env_clear()
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path().join("config"))
        .env("XDG_STATE_HOME", home.path().join("state"))
        .output()
        .unwrap()
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

#[test]
fn help_goes_to_stdout_and_exits_0() {
    for args in [&["--help"][..], &["-h"], &["help"]] {
        let o = abusd(args);
        assert_eq!(o.status.code(), Some(0), "{args:?}: {}", text(&o.stderr));
        let out = text(&o.stdout);
        for cmd in ["keygen", "run", "check", "tls"] {
            assert!(out.contains(cmd), "{args:?} help lists {cmd}: {out}");
        }
        assert!(
            out.contains("exits 2"),
            "check's exit 2 is documented: {out}"
        );
    }
}

#[test]
fn version_prints_name_and_version() {
    let o = abusd(&["--version"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o.stderr));
    assert_eq!(
        text(&o.stdout).trim(),
        format!("abusd {}", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn tls_sign_without_a_request_is_a_usage_error() {
    let o = abusd(&["tls", "sign"]);
    assert_eq!(o.status.code(), Some(2), "{}", text(&o.stderr));
    let err = text(&o.stderr);
    assert!(err.contains("Usage: abusd tls sign"), "{err}");
    assert!(err.contains("<request.csr>"), "{err}");
    assert!(
        !err.contains("party"),
        "arguments are checked before config: {err}"
    );
}

#[test]
fn unknown_or_missing_subcommand_exits_2() {
    for args in [&["bogus"][..], &[], &["tls"], &["run", "extra"]] {
        let o = abusd(args);
        assert_eq!(o.status.code(), Some(2), "{args:?}: {}", text(&o.stderr));
        assert!(o.stdout.is_empty(), "{args:?}: {}", text(&o.stdout));
        assert!(text(&o.stderr).contains("Usage: abusd"), "{args:?}");
    }
}
