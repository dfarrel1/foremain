//! `foremain doctor` end to end on a fresh home: each problem it names
//! comes with a fix, and running the fix it names turns the row `ok`. The
//! repository is not adopted and no harness is wired, so both rows warn;
//! `foremain adopt` and `foremain adapter install codex --apply` (the
//! commands doctor names) clear them. A second copy of the binary later on
//! PATH is a warning naming the copy; the same copy first on PATH shadows
//! the running binary, a failure with exit 1; removing it, as the fix says,
//! clears both.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::Value;

/// The caller's PATH without any directory that holds a `foremain`, so an
/// installed copy on the machine running the test is not a second copy.
fn system_path() -> String {
    std::env::var("PATH")
        .unwrap_or_default()
        .split(':')
        .filter(|d| !d.is_empty() && !Path::new(d).join("foremain").exists())
        .collect::<Vec<_>>()
        .join(":")
}

struct Home {
    _dir: tempfile::TempDir,
    root: PathBuf,
    repo: PathBuf,
}

impl Home {
    fn new() -> Home {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let repo = root.join("widgets");
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::create_dir_all(root.join("old")).unwrap();
        fs::create_dir_all(&repo).unwrap();
        std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_foremain"), root.join("bin/foremain"))
            .unwrap();
        let h = Home {
            _dir: dir,
            root,
            repo,
        };
        h.git(&["init", "-q", "-b", "main"]);
        h.git(&[
            "commit",
            "-q",
            "--allow-empty",
            "--no-gpg-sign",
            "-m",
            "init",
        ]);
        h
    }

    fn cmd(&self, program: &Path, path: &str) -> Command {
        let mut c = Command::new(program);
        c.env_clear()
            .env("HOME", &self.root)
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .env("PATH", path)
            .current_dir(&self.repo)
            .stdin(Stdio::null());
        c
    }

    /// `bin` first, then the caller's PATH without other copies.
    fn path(&self) -> String {
        format!("{}:{}", self.root.join("bin").display(), system_path())
    }

    fn git(&self, args: &[&str]) {
        let o = self
            .cmd(Path::new("git"), &self.path())
            .args(args)
            .output()
            .unwrap();
        assert!(o.status.success(), "git {args:?}: {o:?}");
    }

    fn foremain(&self, args: &[&str]) -> Output {
        let o = self
            .cmd(&self.root.join("bin/foremain"), &self.path())
            .args(args)
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "foremain {args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        o
    }

    /// `foremain doctor --json` with `path` as PATH: the exit code and
    /// each check by id.
    fn doctor(&self, path: &str) -> (i32, Vec<Value>) {
        let o = self
            .cmd(&self.root.join("bin/foremain"), path)
            .args(["doctor", "--json"])
            .output()
            .unwrap();
        let v: Value = serde_json::from_slice(&o.stdout).unwrap_or_else(|e| {
            panic!(
                "doctor --json: {e}\n{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            )
        });
        (
            o.status.code().unwrap_or(-1),
            v["checks"].as_array().unwrap().clone(),
        )
    }
}

fn row<'a>(checks: &'a [Value], id: &str) -> &'a Value {
    checks
        .iter()
        .find(|c| c["id"] == id)
        .unwrap_or_else(|| panic!("no {id} row in {checks:?}"))
}

#[test]
fn each_problem_doctor_names_is_cleared_by_the_fix_it_names() {
    let h = Home::new();

    // Fresh: the repository is not adopted and no harness is wired.
    let (code, checks) = h.doctor(&h.path());
    assert_eq!(code, 0, "warnings do not fail: {checks:?}");
    let adopted = row(&checks, "repo.adopted");
    assert_eq!(adopted["status"], "warn", "{adopted}");
    assert!(
        adopted["fix"]
            .as_str()
            .unwrap()
            .starts_with("foremain adopt"),
        "{adopted}"
    );
    let wired = row(&checks, "harness.wired");
    assert_eq!(wired["status"], "warn", "{wired}");
    assert!(
        wired["fix"]
            .as_str()
            .unwrap()
            .contains("foremain adapter install <harness>"),
        "{wired}"
    );
    assert_eq!(row(&checks, "path.foremain")["status"], "ok");

    // The fixes doctor named.
    h.foremain(&["adopt"]);
    assert!(h.repo.join(".foremain.yaml").is_file());
    h.foremain(&["adapter", "install", "codex", "--apply"]);
    let (code, checks) = h.doctor(&h.path());
    assert_eq!(code, 0, "{checks:?}");
    assert_eq!(row(&checks, "repo.adopted")["status"], "ok");
    let wired = row(&checks, "harness.wired");
    assert_eq!(wired["status"], "ok", "{wired}");
    assert_eq!(wired["what"], "wired: codex", "{wired}");

    // A second copy of the binary: later on PATH it is unused and named;
    // first on PATH it shadows the running binary.
    let copy = h.root.join("old/foremain");
    fs::copy(env!("CARGO_BIN_EXE_foremain"), &copy).unwrap();
    let old = h.root.join("old").display().to_string();
    let later = format!("{}:{old}", h.path());
    let (code, checks) = h.doctor(&later);
    let p = row(&checks, "path.foremain");
    assert_eq!((code, p["status"].as_str()), (0, Some("warn")), "{p}");
    assert!(
        p["what"]
            .as_str()
            .unwrap()
            .contains(&format!("unused: {}", copy.display())),
        "{p}"
    );
    let first = format!("{old}:{}", h.path());
    let (code, checks) = h.doctor(&first);
    let p = row(&checks, "path.foremain");
    assert_eq!((code, p["status"].as_str()), (1, Some("fail")), "{p}");
    assert!(
        p["fix"]
            .as_str()
            .unwrap()
            .starts_with(&format!("remove {}", copy.display())),
        "{p}"
    );

    // The fix: remove the copy.
    fs::remove_file(&copy).unwrap();
    for path in [&later, &first] {
        let (code, checks) = h.doctor(path);
        assert_eq!(code, 0, "{checks:?}");
        assert_eq!(row(&checks, "path.foremain")["status"], "ok");
    }
}
