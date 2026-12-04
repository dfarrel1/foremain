#![allow(clippy::too_many_lines)] // one scenario, read top to bottom
//! `foremain team`: the two-step join of a teammate (design 20.3), on the
//! built binaries, with a real signed state repo. An admin creates the team
//! and invites; the teammate runs one command (`team join`), which makes
//! their keys and authority, follows the state repo and writes a request;
//! the admin runs one command (`team admit`) and pushes; the teammate's
//! machine converges to a directory that lists them. Removal goes the same
//! way back.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

fn which(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

fn bin(name: &str) -> PathBuf {
    let p = PathBuf::from(env!("CARGO_BIN_EXE_foremain")).with_file_name(name);
    if !p.exists() {
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        assert!(
            Command::new(cargo)
                .args(["build", "-q", "-p", name])
                .status()
                .unwrap()
                .success()
        );
    }
    p
}

/// One person's computer: HOME, XDG directories, git identity and, for the
/// admin, an SSH signing key.
struct Pc {
    root: PathBuf,
    handle: &'static str,
    gitconfig: PathBuf,
}

impl Pc {
    fn new(base: &Path, handle: &'static str, party: &str, key: Option<&Path>) -> Pc {
        let root = base.join(handle);
        let cfg = root.join("config/agent-bus");
        fs::create_dir_all(&cfg).unwrap();
        fs::write(
            cfg.join("config.yaml"),
            format!("party: {party}\nmachine: {handle}-host\n"),
        )
        .unwrap();
        let gitconfig = root.join("gitconfig");
        let mut g = format!("[user]\n\tname = {handle}\n\temail = {handle}@example.com\n");
        if let Some(k) = key {
            g.push_str(&format!(
                "\tsigningkey = {}\n[gpg]\n\tformat = ssh\n",
                k.display()
            ));
        }
        fs::write(&gitconfig, g).unwrap();
        Pc {
            root,
            handle,
            gitconfig,
        }
    }

    fn cmd(&self, program: &Path, args: &[&str]) -> Command {
        let mut c = Command::new(program);
        c.env_clear()
            .args(args)
            .current_dir(&self.root)
            .env("HOME", &self.root)
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("FOREMAIN_OWNER", self.handle)
            .env("GIT_CONFIG_GLOBAL", &self.gitconfig)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("PATH", std::env::var("PATH").unwrap_or_default());
        c
    }

    fn fm(&self, args: &[&str]) -> Output {
        self.cmd(&bin("foremain"), args).output().unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let o = self.fm(args);
        assert!(
            o.status.success(),
            "{} foremain {args:?}:\n{}{}",
            self.handle,
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).into_owned()
    }

    fn git(&self, dir: &Path, args: &[&str]) -> String {
        let o = self
            .cmd(Path::new("git"), args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            o.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).into_owned()
    }
}

#[test]
fn a_teammate_joins_in_two_steps_and_leaves_by_removal() {
    if which("ssh-keygen").is_none() {
        eprintln!("SKIP: ssh-keygen not on PATH; signed state commits need it");
        return;
    }
    let _ = bin("abusd");
    let dir = tempfile::tempdir().unwrap();
    let base = fs::canonicalize(dir.path()).unwrap();
    let key = base.join("admin-key");
    assert!(
        Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-C", "admin-a", "-f"])
            .arg(&key)
            .status()
            .unwrap()
            .success()
    );
    let public = fs::read_to_string(key.with_extension("pub")).unwrap();
    let mut parts = public.split_whitespace();
    let signers = format!(
        "admin-a@example.com {} {}\n",
        parts.next().unwrap(),
        parts.next().unwrap()
    );
    let admin = Pc::new(&base, "admin-a", "party-a", Some(&key));
    let mate = Pc::new(&base, "teammate-b", "party-b", None);

    // The team's desired-state repo, as a forge would hold it.
    let remote = base.join("state.git");
    admin.git(
        &base,
        &[
            "init",
            "-q",
            "--bare",
            "-b",
            "main",
            remote.to_str().unwrap(),
        ],
    );
    let state = base.join("admin-state");
    admin.git(
        &base,
        &[
            "clone",
            "-q",
            remote.to_str().unwrap(),
            state.to_str().unwrap(),
        ],
    );
    admin.git(&state, &["checkout", "-q", "-b", "main"]);
    fs::write(
        state.join("foremain.state.yaml"),
        "schema_version: 1\nscope: team\n",
    )
    .unwrap();
    fs::write(state.join("allowed_signers"), &signers).unwrap();
    admin.git(&state, &["add", "-A"]);
    admin.git(&state, &["commit", "-q", "-S", "-m", "state repo"]);

    // The admin: create, push, invite.
    let st = state.to_str().unwrap();
    let out = admin.ok(&[
        "team",
        "create",
        "acme",
        "--state",
        st,
        "--endpoint",
        "tls/127.0.0.1:27448",
    ]);
    assert!(
        out.contains("created team acme with admin admin-a"),
        "{out}"
    );
    admin.git(&state, &["push", "-q", "origin", "main"]);
    let invite = base.join("invite.json");
    admin.ok(&[
        "team",
        "invite",
        "teammate-b",
        "--state",
        st,
        "--out",
        invite.to_str().unwrap(),
    ]);

    // Step 1, the teammate: one command.
    let request = base.join("request.json");
    let out = mate.ok(&[
        "team",
        "join",
        invite.to_str().unwrap(),
        "--endpoint",
        "tls/127.0.0.1:27449",
        "--out",
        request.to_str().unwrap(),
    ]);
    assert!(out.contains("wrote the join request"), "{out}");
    assert!(
        mate.root.join("config/agent-bus/tls/ca.crt").exists(),
        "no authority made"
    );
    assert!(
        mate.root.join("config/agent-bus/tls/machine.crt").exists(),
        "no certificate made"
    );
    let req: Value = serde_json::from_str(&fs::read_to_string(&request).unwrap()).unwrap();
    assert_eq!(req["person"]["party"], "party-b");
    let req_text = fs::read_to_string(&request).unwrap();
    assert!(
        !req_text.contains("PRIVATE KEY"),
        "the request carries a private key"
    );

    // Step 2, the admin: one command, then push.
    let out = admin.ok(&["team", "admit", request.to_str().unwrap(), "--state", st]);
    assert!(out.contains("admitted teammate-b (party party-b)"), "{out}");
    admin.git(&state, &["push", "-q", "origin", "main"]);

    // The teammate's machine converges to the signed directory that lists them.
    mate.ok(&["converge", "--apply"]);
    let status = mate.ok(&["team", "status"]);
    assert!(
        status.contains("this party party-b is a member"),
        "{status}"
    );
    assert!(status.contains("admin-a@party-a (admin)"), "{status}");
    assert!(status.contains("teammate-b@party-b"), "{status}");

    // Removal: the admin's one command; the teammate's machine applies it.
    admin.ok(&["team", "remove", "teammate-b", "--state", st]);
    admin.git(&state, &["push", "-q", "origin", "main"]);
    mate.ok(&["converge", "--apply"]);
    let status = mate.ok(&["team", "status"]);
    assert!(status.contains("is not a member"), "{status}");

    // Without a signing key the change is refused, saying why and how to
    // fix it: members would never apply an unsigned directory.
    let unsigned = Pc::new(&base, "nobody", "party-n", None);
    let other = base.join("other-state");
    unsigned.git(&base, &["init", "-q", other.to_str().unwrap()]);
    let o = unsigned.fm(&["team", "create", "solo", "--state", other.to_str().unwrap()]);
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(!o.status.success(), "{err}");
    assert!(
        err.contains("only from a signed commit") && err.contains("fix:"),
        "{err}"
    );
}
