//! Hermetic fixtures for the phase 4 parity tests.
//!
//! Every repository, remote, HOME, state directory and temp directory is
//! under one temp directory. The binary runs with a cleared environment and
//! a PATH holding only the tools a test names (git, sh, bash, ps, lsof, sleep, cat), so
//! the real `gh` is never reached; a test that needs `gh` installs a fake
//! one that prints canned JSON.

#![allow(dead_code)]

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// What a run printed.
#[derive(Debug)]
pub struct Ran {
    /// Exit code.
    pub code: Option<i32>,
    /// Standard output.
    pub out: String,
    /// Standard error.
    pub err: String,
}

impl Ran {
    /// Standard output and error together.
    pub fn all(&self) -> String {
        format!("{}{}", self.out, self.err)
    }

    /// A line of the plan that starts with `action` and names `label`.
    pub fn has_row(&self, action: &str, label: &str) -> bool {
        self.out.lines().any(|l| {
            let mut w = l.split_whitespace();
            w.next() == Some(action) && w.next() == Some(label)
        })
    }

    /// The reason text of the plan row for `label`.
    pub fn row(&self, label: &str) -> String {
        self.out
            .lines()
            .find(|l| l.split_whitespace().nth(1) == Some(label))
            .unwrap_or_default()
            .to_owned()
    }
}

/// One hermetic world.
#[derive(Debug)]
pub struct Fx {
    _tmp: tempfile::TempDir,
    /// Canonical root of the world.
    pub root: PathBuf,
    /// `HOME`.
    pub home: PathBuf,
    /// The only directory on `PATH`.
    pub bin: PathBuf,
    /// `GIT_CONFIG_GLOBAL`.
    pub gitconfig: PathBuf,
    /// `XDG_STATE_HOME`.
    pub state: PathBuf,
    /// `XDG_CONFIG_HOME`.
    pub config: PathBuf,
    /// `TMPDIR`.
    pub tmp: PathBuf,
    /// Canned answers of the fake gh.
    pub gh_dir: PathBuf,
}

fn which(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

impl Fx {
    /// A new world with git configured and the tools on PATH.
    pub fn new() -> Self {
        let tmp = tempfile::tempdir().expect("temp dir");
        let root = fs::canonicalize(tmp.path()).expect("canonical");
        let d = |n: &str| {
            let p = root.join(n);
            fs::create_dir_all(&p).expect("mkdir");
            p
        };
        let fx = Self {
            home: d("home"),
            bin: d("bin"),
            state: d("state"),
            config: d("config"),
            tmp: d("tmp"),
            gh_dir: d("gh"),
            gitconfig: root.join("gitconfig"),
            root,
            _tmp: tmp,
        };
        fs::write(
            &fx.gitconfig,
            "[user]\n\temail = t@example.com\n\tname = t\n[init]\n\tdefaultBranch = main\n[commit]\n\tgpgsign = false\n[advice]\n\tdetachedHead = false\n",
        )
        .expect("gitconfig");
        for tool in ["git", "sh", "bash", "ps", "lsof", "sleep", "cat"] {
            if let Some(p) = which(tool) {
                #[cfg(unix)]
                std::os::unix::fs::symlink(p, fx.bin.join(tool)).expect("symlink");
            }
        }
        fx
    }

    /// A path under the root.
    pub fn p(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    fn env(&self, c: &mut Command) {
        c.env_clear()
            .env("PATH", &self.bin)
            .env("HOME", &self.home)
            .env("GIT_CONFIG_GLOBAL", &self.gitconfig)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("XDG_STATE_HOME", &self.state)
            .env("XDG_CONFIG_HOME", &self.config)
            .env("TMPDIR", &self.tmp)
            .env("CLAUDE_CODE_TMPDIR", &self.tmp)
            .env("LANG", "C")
            .env("FOREMAIN_NET_TIMEOUT", "20");
        // The fixtures' remotes are local bare repositories; a test that
        // stands in for GitHub says so, as a person would with
        // `forge: {kind: github}` (design 21.3).
        if self.gh_dir.join("forge-is-github").exists() {
            c.env("FOREMAIN_FORGE", "github");
        }
    }

    /// Run git; panic with its output when it fails.
    pub fn git(&self, dir: &Path, args: &[&str]) -> String {
        self.git_env(dir, args, &[])
    }

    /// Run git with extra environment; panic when it fails.
    pub fn git_env(&self, dir: &Path, args: &[&str], envs: &[(&str, &str)]) -> String {
        let mut c = Command::new(self.bin.join("git"));
        self.env(&mut c);
        let o = c
            .args(args)
            .envs(envs.iter().copied())
            .current_dir(dir)
            .output()
            .expect("git");
        assert!(
            o.status.success(),
            "git {args:?} in {}: {}",
            dir.display(),
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    /// Whether a git command succeeds.
    pub fn git_ok(&self, dir: &Path, args: &[&str]) -> bool {
        let mut c = Command::new(self.bin.join("git"));
        self.env(&mut c);
        c.args(args)
            .current_dir(dir)
            .output()
            .is_ok_and(|o| o.status.success())
    }

    /// Run foremain in `dir`.
    pub fn run(&self, dir: &Path, args: &[&str]) -> Ran {
        self.run_full(dir, args, &[], None)
    }

    /// foremain as a command not yet started, in this world's environment.
    pub fn command(&self, dir: &Path, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_foremain"));
        self.env(&mut c);
        c.args(args).current_dir(dir);
        c
    }

    /// `sh -c script` in this world's environment.
    pub fn shell(&self, dir: &Path, script: &str) -> Command {
        let mut c = Command::new("sh");
        self.env(&mut c);
        c.args(["-c", script]).current_dir(dir);
        c
    }

    /// Run foremain with extra environment.
    pub fn run_env(&self, dir: &Path, args: &[&str], envs: &[(&str, &str)]) -> Ran {
        self.run_full(dir, args, envs, None)
    }

    /// Run foremain with standard input.
    pub fn run_stdin(&self, dir: &Path, args: &[&str], input: &str) -> Ran {
        self.run_full(dir, args, &[], Some(input))
    }

    /// Run foremain with extra environment and standard input.
    pub fn run_env_stdin(
        &self,
        dir: &Path,
        args: &[&str],
        envs: &[(&str, &str)],
        input: &str,
    ) -> Ran {
        self.run_full(dir, args, envs, Some(input))
    }

    fn run_full(
        &self,
        dir: &Path,
        args: &[&str],
        envs: &[(&str, &str)],
        input: Option<&str>,
    ) -> Ran {
        let mut c = Command::new(env!("CARGO_BIN_EXE_foremain"));
        self.env(&mut c);
        c.args(args)
            .envs(envs.iter().copied())
            .current_dir(dir)
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = c.spawn().expect("run foremain");
        if let Some(i) = input {
            child
                .stdin
                .take()
                .expect("stdin")
                .write_all(i.as_bytes())
                .expect("write stdin");
        }
        let o = child.wait_with_output().expect("wait");
        Ran {
            code: o.status.code(),
            out: String::from_utf8_lossy(&o.stdout).into_owned(),
            err: String::from_utf8_lossy(&o.stderr).into_owned(),
        }
    }

    /// A repository with one commit and a bare `origin` beside it
    /// (`<name>.origin.git`), pushed and fetched.
    pub fn newrepo(&self, name: &str) -> PathBuf {
        let r = self.p(name);
        fs::create_dir_all(&r).expect("mkdir");
        self.git(&r, &["init", "-q"]);
        self.git(&r, &["commit", "-q", "--allow-empty", "-m", "init"]);
        let origin = self.p(&format!("{name}.origin.git"));
        self.git(
            &self.root,
            &["init", "-q", "--bare", origin.to_str().unwrap()],
        );
        self.git(&r, &["remote", "add", "origin", origin.to_str().unwrap()]);
        self.git(&r, &["push", "-q", "origin", "main"]);
        self.git(&r, &["fetch", "-q", "origin"]);
        r
    }

    /// Write `content` to `dir/file`, stage and commit it.
    pub fn commit(&self, dir: &Path, file: &str, content: &str, msg: &str) {
        let p = dir.join(file);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).expect("mkdir");
        }
        fs::write(&p, content).expect("write");
        self.git(dir, &["add", file]);
        self.git(dir, &["commit", "-q", "-m", msg]);
    }

    /// Treat the fixture's remotes as GitHub repositories (without
    /// installing a fake `gh`).
    pub fn forge_is_github(&self) {
        fs::write(self.gh_dir.join("forge-is-github"), "").expect("write");
    }

    /// Install a fake `gh` whose `pr list` answers come from
    /// `gh/{merged,open,all}.json` (empty list when absent), and treat the
    /// fixture's remotes as GitHub repositories.
    pub fn fake_gh(&self) {
        self.forge_is_github();
        let g = self.gh_dir.display();
        let script = format!(
            "#!/bin/sh\ncase \"$*\" in\n  --version) echo 'gh version 0.0.0-test' ;;\n  *'--state merged'*) cat '{g}/merged.json' 2>/dev/null || echo '[]' ;;\n  *'--state open'*) cat '{g}/open.json' 2>/dev/null || echo '[]' ;;\n  *'--state all'*) cat '{g}/all.json' 2>/dev/null || echo '[]' ;;\n  *) echo \"fake gh: unexpected: $*\" >&2; exit 1 ;;\nesac\n"
        );
        let p = self.bin.join("gh");
        fs::write(&p, script).expect("write gh");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).expect("chmod");
        }
    }

    /// Set a canned gh answer.
    pub fn gh_answer(&self, state: &str, json: &str) {
        fs::write(self.gh_dir.join(format!("{state}.json")), json).expect("write");
    }
}

/// Set every file and directory under `dir` to an old modification time.
pub fn age(dir: &Path) {
    let ok = Command::new("find")
        .arg(dir)
        .args(["-exec", "touch", "-h", "-t", "202601010000", "{}", "+"])
        .status()
        .is_ok_and(|s| s.success());
    assert!(ok, "could not age {}", dir.display());
}

/// Whether the tests run as root (permission tests mean nothing then).
#[cfg(unix)]
pub fn is_root() -> bool {
    rustix::process::geteuid().is_root()
}
