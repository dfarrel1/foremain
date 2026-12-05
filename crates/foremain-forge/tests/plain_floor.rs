//! The plain-git floor against a bare repository (design 5.2 "Plain git
//! over SSH" column, 21.4), with real SSH signing keys from `ssh-keygen`.
//!
//! `floor_over_a_local_bare_repo` runs everywhere. `floor_over_ssh` runs the
//! same scenario through a private `sshd` on 127.0.0.1 when
//! `FOREMAIN_TEST_SSHD=1` (set in CI on Linux); otherwise it says why it did
//! not run.

use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use foremain_forge::plain::{NoteKind, PlainGit};
use foremain_forge::{
    CheckState, Created, ErrorKind, Forge, Kind, NewPr, Op, PrQuery, ReviewState, Source,
    StateFilter, Support, mark_required, required_checks_pass,
};

fn have(program: &str) -> bool {
    Command::new(program)
        .arg("-?")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok()
}

fn run(dir: &Path, program: &str, args: &[&str]) -> String {
    let o = Command::new(program)
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap_or_else(|e| panic!("{program}: {e}"));
    assert!(
        o.status.success(),
        "{program} {args:?} in {}: {}",
        dir.display(),
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn git(dir: &Path, args: &[&str]) -> String {
    run(dir, "git", args)
}

/// One person: a key, an address and a clone.
struct Person {
    email: String,
    key: PathBuf,
    clone: PathBuf,
}

fn keygen(root: &Path, name: &str) -> (PathBuf, String) {
    let key = root.join(format!("{name}_ed25519"));
    run(
        root,
        "ssh-keygen",
        &[
            "-q",
            "-t",
            "ed25519",
            "-N",
            "",
            "-C",
            name,
            "-f",
            key.to_str().unwrap(),
        ],
    );
    let public = fs::read_to_string(key.with_extension("pub")).unwrap();
    (key, public.trim().to_owned())
}

struct World {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    allowed: PathBuf,
}

impl World {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        let allowed = root.join("allowed_signers");
        fs::write(&allowed, "").unwrap();
        Self {
            _tmp: tmp,
            root,
            allowed,
        }
    }

    /// A person with a key; listed in `allowed_signers` when `listed`.
    fn person(&self, name: &str, listed: bool) -> Person {
        let (key, public) = keygen(&self.root, name);
        let email = format!("{name}@example.com");
        if listed {
            let mut a = fs::read_to_string(&self.allowed).unwrap();
            a.push_str(&format!("{email} {public}\n"));
            fs::write(&self.allowed, a).unwrap();
        }
        Person {
            email,
            key,
            clone: self.root.join(format!("{name}-clone")),
        }
    }

    fn clone_for(&self, p: &Person, url: &str, ssh_command: Option<&str>) {
        let mut args = vec!["clone", "-q"];
        let cfg;
        if let Some(c) = ssh_command {
            cfg = format!("core.sshCommand={c}");
            args.extend(["-c", &cfg]);
        }
        args.extend([url, p.clone.to_str().unwrap()]);
        git(&self.root, &args);
        for (k, v) in [
            ("user.email", p.email.as_str()),
            ("user.name", p.email.as_str()),
            ("user.signingkey", p.key.to_str().unwrap()),
            ("gpg.format", "ssh"),
            ("gpg.ssh.allowedSignersFile", self.allowed.to_str().unwrap()),
            ("commit.gpgsign", "false"),
        ] {
            git(&p.clone, &["config", k, v]);
        }
    }
}

/// The scenario every floor transport must pass, one step after another.
#[allow(clippy::too_many_lines)]
fn scenario(w: &World, origin_url: &str, ssh_command: Option<&str>) {
    let alice = w.person("alice", true);
    let bob = w.person("bob", true);
    let mallory = w.person("mallory", false);

    // Alice starts the repository and pushes a branch for review.
    w.clone_for(&alice, origin_url, ssh_command);
    let a = &alice.clone;
    git(a, &["checkout", "-q", "-b", "main"]);
    fs::write(a.join("README"), "x\n").unwrap();
    git(a, &["add", "README"]);
    git(a, &["commit", "-q", "-m", "init"]);
    git(a, &["push", "-q", "origin", "main"]);
    git(a, &["checkout", "-q", "-b", "feat"]);
    fs::write(a.join("f"), "f\n").unwrap();
    git(a, &["add", "f"]);
    git(
        a,
        &[
            "commit",
            "-q",
            "-m",
            "feat: f\n\nReviewed-by: Carol <carol@example.com>",
        ],
    );
    git(a, &["push", "-q", "origin", "feat"]);
    git(a, &["fetch", "-q", "origin"]);
    let tip = git(a, &["rev-parse", "feat"]).trim().to_owned();

    let fa = PlainGit::new(a, "origin", "main");
    assert_eq!(fa.kind(), Kind::Git);

    // Degraded rows of design 5.2 are declared as such.
    assert!(matches!(fa.support(Op::PrCreate), Support::Degraded(_)));
    assert!(matches!(fa.support(Op::ReviewsList), Support::Degraded(_)));
    assert!(matches!(fa.support(Op::ChecksList), Support::Degraded(_)));
    assert!(matches!(
        fa.support(Op::ProtectionGet),
        Support::Unavailable(_)
    ));
    assert!(matches!(
        fa.support(Op::MergedProof),
        Support::Unavailable(_)
    ));
    assert_eq!(
        fa.protection_get("main").unwrap_err().kind,
        ErrorKind::Unsupported
    );

    // PRs: a pushed branch plus a review request for the bus.
    let new = |head: &str| NewPr {
        head: head.into(),
        base: "main".into(),
        title: "add f".into(),
        body: String::new(),
    };
    let Created::ReviewRequest(rq) = fa.pr_create(&new("feat")).unwrap() else {
        panic!("plain git returns a review request");
    };
    assert_eq!(rq.head_sha, tip);
    assert!(rq.message().starts_with("review requested: feat ("));
    let e = fa.pr_create(&new("never-pushed")).unwrap_err();
    assert_eq!(e.kind, ErrorKind::NotFound);
    assert_eq!(e.fix, "git push origin never-pushed");
    let open = fa.pr_list(&PrQuery::new(StateFilter::Open)).unwrap();
    assert_eq!(open.len(), 1, "trunk is not a pull request: {open:?}");
    assert_eq!(
        (open[0].head.as_str(), open[0].head_sha.as_deref()),
        ("feat", Some(tip.as_str()))
    );
    assert_eq!(
        fa.pr_list(&PrQuery::new(StateFilter::Merged))
            .unwrap_err()
            .kind,
        ErrorKind::Unsupported,
        "plain git never claims to know what merged"
    );

    // Bob approves and records a passing check; both pushed.
    w.clone_for(&bob, origin_url, ssh_command);
    let fb = PlainGit::new(&bob.clone, "origin", "main");
    git(&bob.clone, &["fetch", "-q", "origin"]);
    fb.add_note(NoteKind::Review, &tip, "", "approved", 100)
        .unwrap();
    fb.push_notes(NoteKind::Review).unwrap();
    fb.add_note(NoteKind::Checks, &tip, "ci", "success", 101)
        .unwrap();
    fb.push_notes(NoteKind::Checks).unwrap();

    // Mallory's key is not listed. Her push races Bob's: the floor merges
    // the remote's notes (line union) and pushes again.
    w.clone_for(&mallory, origin_url, ssh_command);
    let fm = PlainGit::new(&mallory.clone, "origin", "main");
    fm.add_note(NoteKind::Review, &tip, "", "approved", 102)
        .unwrap();
    fm.push_notes(NoteKind::Review).unwrap();
    fm.add_note(NoteKind::Checks, &tip, "lint", "success", 103)
        .unwrap();
    fm.push_notes(NoteKind::Checks).unwrap();

    // Alice reads reviews: the trailer is shown and never counted; Bob's
    // note verifies; Mallory's does not.
    let pr = &open[0];
    let reviews = fa.reviews_list(pr).unwrap();
    let find = |who: &str| {
        reviews
            .iter()
            .find(|r| r.author.contains(who))
            .unwrap_or_else(|| panic!("{who} in {reviews:?}"))
    };
    assert_eq!(find("carol").source, Source::Trailer);
    assert_eq!(find("bob").source, Source::SignedNote);
    assert_eq!(find("bob").state, ReviewState::Approved);
    assert_eq!(find("mallory").source, Source::UnverifiedNote);
    let counted = reviews
        .iter()
        .filter(|r| r.state == ReviewState::Approved && r.source.trusted())
        .count();
    assert_eq!(counted, 1);

    // Checks: Bob's verifies, Mallory's does not count.
    let checks = fa.checks_list(&tip, None).unwrap();
    let ci = checks.iter().find(|c| c.name == "ci").unwrap();
    assert_eq!(
        (ci.state, ci.source),
        (CheckState::Success, Source::SignedNote)
    );
    let lint = checks.iter().find(|c| c.name == "lint").unwrap();
    assert_eq!(lint.source, Source::UnverifiedNote);
    let req = |names: &[&str]| -> Vec<String> { names.iter().map(|s| (*s).to_owned()).collect() };
    assert!(required_checks_pass(&mark_required(
        checks.clone(),
        &req(&["ci"])
    )));
    assert!(
        !required_checks_pass(&mark_required(checks.clone(), &req(&["ci", "lint"]))),
        "an unverified required check is not a pass"
    );
    assert!(!required_checks_pass(&mark_required(
        checks,
        &req(&["ci", "e2e"])
    )));

    // A note line whose text was changed after signing does not verify.
    git(
        a,
        &[
            "fetch",
            "-q",
            "origin",
            "+refs/notes/review:refs/notes/review",
        ],
    );
    let shown = git(a, &["notes", "--ref", "refs/notes/review", "show", &tip]);
    let bobs = shown
        .lines()
        .find(|l| l.contains("bob@example.com"))
        .unwrap()
        .replace("\"approved\"", "\"changes-requested\"")
        .replace("\"at\":100", "\"at\":999");
    git(
        a,
        &[
            "notes",
            "--ref",
            "refs/notes/review",
            "append",
            "-m",
            &bobs,
            &tip,
        ],
    );
    let reviews = PlainGit::new(a, "origin", "main").reviews_list(pr).unwrap();
    let bob_now: Vec<_> = reviews
        .iter()
        .filter(|r| r.author.contains("bob"))
        .collect();
    assert_eq!(bob_now.len(), 1, "{bob_now:?}");
    assert_eq!(
        (bob_now[0].state, bob_now[0].source),
        (ReviewState::Approved, Source::SignedNote),
        "a tampered later line neither verifies nor replaces the signed one"
    );

    // Without an allowed-signers file nothing is counted.
    git(a, &["config", "--unset", "gpg.ssh.allowedSignersFile"]);
    let reviews = PlainGit::new(a, "origin", "main").reviews_list(pr).unwrap();
    assert!(reviews.iter().all(|r| !r.source.trusted()), "{reviews:?}");
}

#[test]
fn floor_over_a_local_bare_repo() {
    if !have("ssh-keygen") {
        eprintln!("SKIPPED: ssh-keygen is not installed (OpenSSH 8.2 or later is needed)");
        return;
    }
    let w = World::new();
    let origin = w.root.join("origin.git");
    git(&w.root, &["init", "-q", "--bare", origin.to_str().unwrap()]);
    scenario(&w, origin.to_str().unwrap(), None);
}

/// A private sshd on a free loopback port, for this user only.
struct Sshd {
    child: Child,
    port: u16,
}

impl Drop for Sshd {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start_sshd(root: &Path, client_pub: &str) -> Sshd {
    let dir = root.join("sshd");
    fs::create_dir_all(&dir).unwrap();
    let (host_key, _) = keygen(&dir, "host");
    let auth = dir.join("authorized_keys");
    fs::write(&auth, format!("{client_pub}\n")).unwrap();
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let cfg = dir.join("sshd_config");
    fs::write(
        &cfg,
        format!(
            "Port {port}\nListenAddress 127.0.0.1\nHostKey {}\nAuthorizedKeysFile {}\nPidFile {}\nPasswordAuthentication no\nKbdInteractiveAuthentication no\nPubkeyAuthentication yes\nUsePAM no\nStrictModes no\nLogLevel ERROR\n",
            host_key.display(),
            auth.display(),
            dir.join("sshd.pid").display()
        ),
    )
    .unwrap();
    let sshd = ["/usr/sbin/sshd", "/usr/bin/sshd"]
        .into_iter()
        .find(|p| Path::new(p).exists())
        .expect("sshd");
    let child = Command::new(sshd)
        .args(["-D", "-e", "-f", cfg.to_str().unwrap()])
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("start sshd");
    let start = Instant::now();
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "sshd did not listen"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    Sshd { child, port }
}

#[test]
fn floor_over_ssh() {
    if std::env::var("FOREMAIN_TEST_SSHD").as_deref() != Ok("1") {
        eprintln!(
            "SKIPPED: set FOREMAIN_TEST_SSHD=1 to run the floor over a private sshd (CI does on Linux)"
        );
        return;
    }
    let w = World::new();
    let origin = w.root.join("origin.git");
    git(&w.root, &["init", "-q", "--bare", origin.to_str().unwrap()]);
    let (client_key, client_pub) = keygen(&w.root, "transport");
    let sshd = start_sshd(&w.root, &client_pub);
    let user = run(&w.root, "id", &["-un"]).trim().to_owned();
    let url = format!("ssh://{user}@127.0.0.1:{}{}", sshd.port, origin.display());
    let ssh = format!(
        "ssh -i {} -o IdentitiesOnly=yes -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR",
        client_key.display()
    );
    scenario(&w, &url, Some(&ssh));
}
