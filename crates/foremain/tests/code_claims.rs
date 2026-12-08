//! `foremain code-claims check` (design 29.5): code claims re-read at a commit,
//! failure counts per claim, and the hold on `foremain asks raise` after a
//! claim fails twice.

use crate::hook_fixture;

use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use hook_fixture::{BIN, git, init_repo};

struct Repo {
    _tmp: tempfile::TempDir,
    dir: std::path::PathBuf,
    state: std::path::PathBuf,
    home: std::path::PathBuf,
}

const AUTH: &str = "fn a() {}\nfn check_token(t: &T) -> bool {\n    t.expires_at > now()\n}\n";

fn commit(dir: &Path, msg: &str) {
    git(dir, &["add", "-A"]);
    git(
        dir,
        &[
            "-c",
            "user.email=t@example.com",
            "-c",
            "user.name=t",
            "commit",
            "-q",
            "-m",
            msg,
        ],
    );
}

fn repo() -> Repo {
    let tmp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(tmp.path()).unwrap();
    let dir = root.join("r");
    init_repo(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/auth.rs"), AUTH).unwrap();
    commit(&dir, "auth");
    let (state, home) = (root.join("state"), root.join("home"));
    std::fs::create_dir_all(&home).unwrap();
    Repo {
        _tmp: tmp,
        dir,
        state,
        home,
    }
}

impl Repo {
    fn run(&self, args: &[&str], stdin: &str) -> Output {
        let mut c = Command::new(BIN)
            .args(args)
            .current_dir(&self.dir)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", &self.home)
            .env("XDG_STATE_HOME", &self.state)
            .env("XDG_CONFIG_HOME", self.home.join(".config"))
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("FOREMAIN_SESSION_ID", "sess-claims")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        c.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
        c.wait_with_output().unwrap()
    }

    fn check(&self, text: &str) -> (Option<i32>, String, String) {
        let o = self.run(&["code-claims", "check"], text);
        (
            o.status.code(),
            String::from_utf8_lossy(&o.stdout).into_owned(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        )
    }

    fn raise(&self) -> Output {
        self.run(
            &["asks", "raise", "Ship it?", "--why", "the claim checks out"],
            "",
        )
    }
}

const CLAIM: &str =
    "Summary.\n- code: src/auth.rs:2-3 `t.expires_at > now()` rejects expired tokens\n";

#[test]
fn a_claim_stands_while_the_cited_lines_say_it() {
    let r = repo();
    let (code, out, _) = r.check(CLAIM);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("stands: code: src/auth.rs:2-3"), "{out}");

    std::fs::write(r.dir.join("src/auth.rs"), format!("// moved\n{AUTH}")).unwrap();
    assert_eq!(
        r.check(CLAIM).0,
        Some(0),
        "uncommitted edits are not the commit"
    );
    commit(&r.dir, "move");
    let (code, out, _) = r.check(CLAIM);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("now at line 4"), "{out}");
    assert!(out.contains("why:") && out.contains("fix:"), "{out}");
}

#[test]
fn malformed_claims_fail_with_the_form() {
    let r = repo();
    let (code, out, _) = r.check("code: src/auth.rs:2 checks tokens\n");
    assert_eq!(code, Some(1));
    assert!(
        out.contains("malformed") && out.contains("backquotes"),
        "{out}"
    );
}

#[test]
fn the_second_failure_means_replan_and_holds_asks_until_it_passes() {
    let r = repo();
    let stale = "code: src/auth.rs:1 `t.expires_at > now()` rejects expired tokens\n";
    let (code, _, err) = r.check(stale);
    assert_eq!(code, Some(1), "first failure: fix and retry is fine: {err}");
    assert!(r.raise().status.success(), "one failure does not hold");

    let (code, _, err) = r.check(stale);
    assert_eq!(code, Some(3), "{err}");
    assert!(
        err.contains("failed 2 times") && err.contains("stop retrying"),
        "{err}"
    );

    let o = r.raise();
    assert_eq!(o.status.code(), Some(1));
    let e = String::from_utf8_lossy(&o.stderr);
    assert!(
        e.contains("refused") && e.contains("why:") && e.contains("fix:"),
        "{e}"
    );
    assert!(e.contains("src/auth.rs:1"), "names the claim: {e}");

    // Re-planned: the claim is rewritten to cite the right lines.
    assert_eq!(r.check(CLAIM).0, Some(0));
    assert!(
        r.raise().status.success(),
        "the hold ends once the claims stand"
    );
}
