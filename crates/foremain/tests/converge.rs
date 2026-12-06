//! `foremain converge` (phase P0's parity gate, design 22 and 14.6): a
//! fixture state repo with real SSH-signed, unsigned and wrong-signer
//! commits. Only verified commits apply; the whole update is refused on any
//! bad commit; `allowed_signers` changes only by a listed signer; drift is
//! reported, not overwritten; a revert converges back; offline keeps the
//! last applied state; `--to` holds an older commit.

use crate::common;

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use common::{Fx, Ran};

struct Key {
    email: String,
    path: PathBuf,
    line: String,
}

struct W {
    fx: Fx,
    repo: PathBuf,
    alice: Key,
    bob: Key,
    mallory: Key,
}

fn which(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

fn keygen(fx: &Fx, name: &str) -> Key {
    let path = fx.p(&format!("keys/{name}"));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let ok = Command::new(fx.bin.join("ssh-keygen"))
        .args(["-q", "-t", "ed25519", "-N", "", "-C", name, "-f"])
        .arg(&path)
        .status()
        .unwrap()
        .success();
    assert!(ok, "ssh-keygen");
    let public = fs::read_to_string(path.with_extension("pub")).unwrap();
    let mut parts = public.split_whitespace();
    let email = format!("{name}@example.com");
    let line = format!(
        "{email} {} {}\n",
        parts.next().unwrap(),
        parts.next().unwrap()
    );
    Key { email, path, line }
}

/// The world, or `None` (with a message) where ssh-keygen is missing.
fn world() -> Option<W> {
    let fx = Fx::new();
    let Some(kg) = which("ssh-keygen") else {
        assert!(
            std::env::var_os("FOREMAIN_REQUIRE_SIGNATURE_TESTS").is_none(),
            "ssh-keygen not on PATH and FOREMAIN_REQUIRE_SIGNATURE_TESTS is set"
        );
        eprintln!("SKIP: ssh-keygen not on PATH; the signature tests need it");
        return None;
    };
    #[cfg(unix)]
    std::os::unix::fs::symlink(kg, fx.bin.join("ssh-keygen")).unwrap();
    let alice = keygen(&fx, "alice");
    let bob = keygen(&fx, "bob");
    let mallory = keygen(&fx, "mallory");
    let repo = fx.p("desired-state");
    fs::create_dir_all(&repo).unwrap();
    fx.git(&repo, &["init", "-q"]);
    fs::write(fx.p("trust-root"), &alice.line).unwrap();
    Some(W {
        fx,
        repo,
        alice,
        bob,
        mallory,
    })
}

const STATE: &str = "schema_version: 1\nscope: team\n";

impl W {
    /// Write files (empty content removes), stage everything, commit signed
    /// by `key` (unsigned when `None`). Returns the commit id.
    fn commit(&self, key: Option<&Key>, files: &[(&str, &str)], msg: &str) -> String {
        for (f, c) in files {
            let p = self.repo.join(f);
            if c.is_empty() {
                let _ = fs::remove_file(&p);
            } else {
                fs::create_dir_all(p.parent().unwrap()).unwrap();
                fs::write(&p, c).unwrap();
            }
        }
        self.fx.git(&self.repo, &["add", "-A"]);
        self.git_as(key, &["commit", "-q", "--allow-empty", "-m", msg]);
        self.head()
    }

    fn git_as(&self, key: Option<&Key>, args: &[&str]) -> String {
        let mut a: Vec<String> = Vec::new();
        let email = key.map_or("nobody@example.com".to_owned(), |k| k.email.clone());
        a.extend(["-c".into(), format!("user.email={email}")]);
        if let Some(k) = key {
            a.extend([
                "-c".into(),
                "gpg.format=ssh".into(),
                "-c".into(),
                format!("user.signingkey={}", k.path.display()),
                "-c".into(),
                "commit.gpgsign=true".into(),
            ]);
        }
        a.extend(args.iter().map(|s| (*s).to_owned()));
        let refs: Vec<&str> = a.iter().map(String::as_str).collect();
        self.fx.git(&self.repo, &refs)
    }

    fn head(&self) -> String {
        self.fx
            .git(&self.repo, &["rev-parse", "HEAD"])
            .trim()
            .to_owned()
    }

    fn first(&self) -> String {
        self.commit(
            Some(&self.alice),
            &[
                ("foremain.state.yaml", STATE),
                ("allowed_signers", &self.alice.line.clone()),
                ("policies/a.yaml", "a: 1\n"),
            ],
            "first",
        )
    }

    fn run(&self, args: &[&str]) -> Ran {
        self.fx.run(&self.fx.root, args)
    }

    fn init(&self) {
        let r = self.run(&[
            "converge",
            "init",
            self.repo.to_str().unwrap(),
            "--signers",
            self.fx.p("trust-root").to_str().unwrap(),
            "--machine",
            "m1",
        ]);
        assert_eq!(r.code, Some(0), "{}", r.all());
    }

    fn managed(&self, entry: &str) -> PathBuf {
        self.fx.config.join("foremain/converged").join(entry)
    }

    fn read(&self, entry: &str) -> Option<String> {
        fs::read_to_string(self.managed(entry)).ok()
    }

    fn status_json(&self) -> serde_json::Value {
        let r = self.run(&["converge", "status", "--json"]);
        assert_eq!(r.code, Some(0), "{}", r.all());
        serde_json::from_str(&r.out).unwrap()
    }

    fn applied(&self) -> String {
        self.status_json()["state"]["applied_commit"]
            .as_str()
            .unwrap_or("")
            .to_owned()
    }

    fn ok(&self, args: &[&str]) -> Ran {
        let r = self.run(args);
        assert_eq!(r.code, Some(0), "{args:?}: {}", r.all());
        r
    }
}

fn short(c: &str) -> &str {
    &c[..12]
}

#[test]
fn report_only_by_default_then_apply_writes_managed_files() {
    let Some(w) = world() else { return };
    let c1 = w.first();
    w.init();
    let r = w.ok(&["converge"]);
    assert!(r.out.contains("verified: 1 commit(s)"), "{}", r.out);
    assert!(r.out.contains("+ policies/a.yaml"), "{}", r.out);
    assert!(r.out.contains("report only"), "{}", r.out);
    assert_eq!(w.read("policies/a.yaml"), None, "report mode wrote a file");
    assert_eq!(w.applied(), "");
    let r = w.ok(&["converge", "--apply"]);
    assert!(r.out.contains("+ a: 1"), "the diff is shown: {}", r.out);
    assert_eq!(w.read("policies/a.yaml").as_deref(), Some("a: 1\n"));
    assert_eq!(w.applied(), c1);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let st = w.fx.state.join("foremain/converge/state.json");
        assert_eq!(
            fs::metadata(&st).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            fs::metadata(st.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
    }
    let audit = fs::read_to_string(w.fx.state.join("foremain/converge/audit.log")).unwrap();
    assert!(audit.contains("\"event\":\"init\""), "{audit}");
    assert!(audit.contains("\"event\":\"applied\""), "{audit}");
}

#[test]
fn an_unsigned_commit_refuses_the_whole_update() {
    let Some(w) = world() else { return };
    let c1 = w.first();
    w.init();
    w.ok(&["converge", "--apply"]);
    w.commit(Some(&w.alice), &[("policies/b.yaml", "b: 1\n")], "signed");
    let bad = w.commit(None, &[("policies/c.yaml", "c: 1\n")], "unsigned");
    let r = w.run(&["converge", "--apply"]);
    assert_eq!(r.code, Some(2), "{}", r.all());
    assert!(r.err.contains(short(&bad)), "{}", r.err);
    assert!(r.err.contains("not signed"), "{}", r.err);
    assert!(r.err.contains("fix:"), "{}", r.err);
    assert_eq!(
        w.read("policies/b.yaml"),
        None,
        "a verified earlier commit applied alone"
    );
    assert_eq!(w.read("policies/c.yaml"), None);
    assert_eq!(w.applied(), c1);
    let audit = fs::read_to_string(w.fx.state.join("foremain/converge/audit.log")).unwrap();
    assert!(audit.contains("\"event\":\"refused\""), "{audit}");
}

#[test]
fn a_commit_by_an_unlisted_key_is_refused() {
    let Some(w) = world() else { return };
    w.first();
    w.init();
    let bad = w.commit(
        Some(&w.mallory),
        &[("policies/a.yaml", "a: evil\n")],
        "wrong signer",
    );
    let r = w.run(&["converge", "--apply"]);
    assert_eq!(r.code, Some(2), "{}", r.all());
    assert!(r.err.contains(short(&bad)), "{}", r.err);
    assert!(r.err.contains("not in the allowed signers"), "{}", r.err);
    assert_eq!(w.read("policies/a.yaml"), None, "nothing applied");
}

#[test]
fn the_first_commit_must_verify_against_the_out_of_band_trust_root() {
    let Some(w) = world() else { return };
    // A repo whose root commit is signed by someone not in the trust root,
    // even though the repo's own allowed_signers lists them.
    w.commit(
        Some(&w.mallory),
        &[
            ("foremain.state.yaml", STATE),
            ("allowed_signers", &w.mallory.line.clone()),
        ],
        "root by mallory",
    );
    w.init();
    let r = w.run(&["converge"]);
    assert_eq!(r.code, Some(2), "{}", r.all());
    assert!(r.err.contains("not in the allowed signers"), "{}", r.err);
}

#[test]
fn allowed_signers_change_only_by_a_listed_signer() {
    let Some(w) = world() else { return };
    w.first();
    w.init();
    // Alice adds Bob: accepted; Bob's later commit verifies against the new list.
    let both = format!("{}{}", w.alice.line, w.bob.line);
    w.commit(Some(&w.alice), &[("allowed_signers", &both)], "add bob");
    let c3 = w.commit(
        Some(&w.bob),
        &[("policies/b.yaml", "b: 1\n")],
        "bob's change",
    );
    w.ok(&["converge", "--apply"]);
    assert_eq!(w.applied(), c3);
    assert_eq!(w.read("policies/b.yaml").as_deref(), Some("b: 1\n"));
    // Mallory adds herself, signing her own change: refused, because the
    // commit is checked against the list at its parent.
    let all = format!("{both}{}", w.mallory.line);
    let bad = w.commit(
        Some(&w.mallory),
        &[("allowed_signers", &all)],
        "mallory adds herself",
    );
    w.commit(
        Some(&w.mallory),
        &[("policies/m.yaml", "m: 1\n")],
        "mallory's change",
    );
    let r = w.run(&["converge", "--apply"]);
    assert_eq!(r.code, Some(2), "{}", r.all());
    assert!(r.err.contains(short(&bad)), "{}", r.err);
    assert_eq!(w.read("policies/m.yaml"), None);
    assert_eq!(w.applied(), c3);
}

#[test]
fn removing_a_signer_takes_effect_for_later_commits() {
    let Some(w) = world() else { return };
    let both = format!("{}{}", w.alice.line, w.bob.line);
    w.commit(
        Some(&w.alice),
        &[("foremain.state.yaml", STATE), ("allowed_signers", &both)],
        "alice and bob",
    );
    w.init();
    // Bob removes himself (allowed: he is listed at the parent) ...
    w.commit(
        Some(&w.bob),
        &[("allowed_signers", &w.alice.line.clone())],
        "bob leaves",
    );
    w.ok(&["converge", "--apply"]);
    // ... and cannot sign afterwards.
    let bad = w.commit(
        Some(&w.bob),
        &[("policies/x.yaml", "x: 1\n")],
        "bob after leaving",
    );
    let r = w.run(&["converge", "--apply"]);
    assert_eq!(r.code, Some(2), "{}", r.all());
    assert!(r.err.contains(short(&bad)), "{}", r.err);
}

#[test]
fn merge_commits_and_their_side_branches_are_verified() {
    let Some(w) = world() else { return };
    w.first();
    w.init();
    w.ok(&["converge", "--apply"]);
    w.fx.git(&w.repo, &["checkout", "-q", "-b", "side"]);
    let unsigned = w.commit(
        None,
        &[("policies/side.yaml", "s: 1\n")],
        "unsigned on a side branch",
    );
    w.fx.git(&w.repo, &["checkout", "-q", "main"]);
    w.git_as(
        Some(&w.alice),
        &["merge", "-q", "--no-ff", "-m", "merge side", "side"],
    );
    let r = w.run(&["converge", "--apply"]);
    assert_eq!(r.code, Some(2), "{}", r.all());
    assert!(r.err.contains(short(&unsigned)), "{}", r.err);
    assert_eq!(w.read("policies/side.yaml"), None);

    // The same shape with every commit signed applies.
    let Some(w) = world() else { return };
    w.first();
    w.init();
    w.fx.git(&w.repo, &["checkout", "-q", "-b", "side"]);
    w.commit(
        Some(&w.alice),
        &[("policies/side.yaml", "s: 1\n")],
        "signed side",
    );
    w.fx.git(&w.repo, &["checkout", "-q", "main"]);
    w.git_as(
        Some(&w.alice),
        &["merge", "-q", "--no-ff", "-m", "merge side", "side"],
    );
    let r = w.ok(&["converge", "--apply"]);
    assert!(r.out.contains("verified: 3 commit(s)"), "{}", r.out);
    assert_eq!(w.read("policies/side.yaml").as_deref(), Some("s: 1\n"));
}

#[test]
fn drift_is_reported_never_overwritten_until_asked() {
    let Some(w) = world() else { return };
    w.first();
    w.init();
    w.ok(&["converge", "--apply"]);
    fs::write(w.managed("policies/a.yaml"), "a: mine\n").unwrap();
    let c2 = w.commit(Some(&w.alice), &[("policies/a.yaml", "a: 2\n")], "change a");
    let r = w.ok(&["converge", "--apply"]);
    assert!(r.out.contains("drift:"), "{}", r.out);
    assert!(r.out.contains("not overwritten"), "{}", r.out);
    assert_eq!(w.read("policies/a.yaml").as_deref(), Some("a: mine\n"));
    let s = w.status_json();
    assert_eq!(s["state"]["drift"][0], "policies/a.yaml");
    assert_eq!(w.applied(), c2);
    let r = w.ok(&["converge", "status"]);
    assert!(r.out.contains("drift: policies/a.yaml"), "{}", r.out);
    // Report-only refuses --fix-drift; with --apply it takes the repo's version.
    let r = w.run(&["converge", "--fix-drift"]);
    assert_eq!(r.code, Some(2), "{}", r.all());
    w.ok(&["converge", "--apply", "--fix-drift"]);
    assert_eq!(w.read("policies/a.yaml").as_deref(), Some("a: 2\n"));
    assert_eq!(w.status_json()["state"]["drift"], serde_json::json!([]));
}

#[test]
fn files_foremain_did_not_write_are_never_touched() {
    let Some(w) = world() else { return };
    w.first();
    w.init();
    let p = w.managed("policies/a.yaml");
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(&p, "someone else's\n").unwrap();
    let other =
        w.fx.config
            .join("foremain/converged/policies/unrelated.yaml");
    fs::write(&other, "keep\n").unwrap();
    let r = w.ok(&["converge", "--apply"]);
    assert!(r.out.contains("conflict:"), "{}", r.out);
    assert_eq!(fs::read_to_string(&p).unwrap(), "someone else's\n");
    assert_eq!(fs::read_to_string(&other).unwrap(), "keep\n");
}

#[test]
fn a_revert_converges_back() {
    let Some(w) = world() else { return };
    w.first();
    w.init();
    w.ok(&["converge", "--apply"]);
    let c2 = w.commit(
        Some(&w.alice),
        &[
            ("policies/a.yaml", "a: 2\n"),
            ("instructions/team.md", "Be kind.\n"),
        ],
        "change",
    );
    w.ok(&["converge", "--apply"]);
    assert_eq!(
        w.read("instructions/team.md").as_deref(),
        Some("Be kind.\n")
    );
    w.git_as(Some(&w.alice), &["revert", "--no-edit", &c2]);
    let r = w.ok(&["converge", "--apply"]);
    assert!(r.out.contains("- instructions/team.md"), "{}", r.out);
    assert_eq!(w.read("policies/a.yaml").as_deref(), Some("a: 1\n"));
    assert_eq!(w.read("instructions/team.md"), None);
    assert!(
        !w.managed("instructions").exists(),
        "an emptied managed directory is removed"
    );
}

/// The team directory reaches the path abusd's `team.directory` names only
/// from a verified commit, and a commit whose directory has problems
/// changes nothing: the last applied directory stays.
#[test]
fn the_team_directory_is_applied_only_when_valid() {
    let Some(w) = world() else { return };
    w.first();
    let dir = r#"{"schema_version":1,"team":"acme","admins":["admin-a"],"people":[{"handle":"admin-a","party":"party-a","authority_fingerprint":"sha256:00"}],"machines":[],"spaces":[]}"#;
    w.commit(Some(&w.alice), &[("team/directory.json", dir)], "team");
    w.init();
    w.ok(&["converge", "--apply"]);
    assert_eq!(w.read("team/directory.json").as_deref(), Some(dir));
    let applied = w.applied();
    let broken = dir.replace(r#""admins":["admin-a"]"#, r#""admins":["nobody"]"#);
    w.commit(
        Some(&w.alice),
        &[("team/directory.json", &broken)],
        "broken",
    );
    let r = w.run(&["converge", "--apply"]);
    assert_eq!(r.code, Some(2), "{}", r.all());
    assert!(
        r.err.contains("admin nobody is not one of the people"),
        "{}",
        r.err
    );
    assert_eq!(w.read("team/directory.json").as_deref(), Some(dir));
    assert_eq!(w.applied(), applied);
}

#[test]
fn offline_keeps_the_last_applied_state() {
    let Some(w) = world() else { return };
    let c1 = w.first();
    w.init();
    w.ok(&["converge", "--apply"]);
    let away = w.fx.p("desired-state-away");
    fs::rename(&w.repo, &away).unwrap();
    let r = w.ok(&["converge", "--apply"]);
    assert!(r.out.contains("offline"), "{}", r.out);
    assert!(
        r.out.contains(&format!("in force: {}", short(&c1))),
        "{}",
        r.out
    );
    assert_eq!(w.read("policies/a.yaml").as_deref(), Some("a: 1\n"));
    assert_eq!(w.applied(), c1);
    let audit = fs::read_to_string(w.fx.state.join("foremain/converge/audit.log")).unwrap();
    assert!(audit.contains("\"event\":\"offline\""), "{audit}");
    fs::rename(&away, &w.repo).unwrap();
    w.ok(&["converge"]);
}

#[test]
fn to_holds_an_older_commit_and_head_releases_it() {
    let Some(w) = world() else { return };
    let c1 = w.first();
    w.init();
    let c2 = w.commit(Some(&w.alice), &[("policies/a.yaml", "a: 2\n")], "two");
    w.ok(&["converge", "--apply"]);
    assert_eq!(w.applied(), c2);
    w.ok(&["converge", "--apply", "--to", &c1]);
    assert_eq!(w.read("policies/a.yaml").as_deref(), Some("a: 1\n"));
    assert_eq!(w.status_json()["state"]["held_to"], c1.as_str());
    // A later run without --to keeps the hold and says so.
    let r = w.ok(&["converge", "--apply"]);
    assert!(r.out.contains("held with --to"), "{}", r.out);
    assert_eq!(w.applied(), c1);
    w.ok(&["converge", "--apply", "--to", "head"]);
    assert_eq!(w.applied(), c2);
    assert_eq!(w.read("policies/a.yaml").as_deref(), Some("a: 2\n"));
    assert!(w.status_json()["state"]["held_to"].is_null());
    let r = w.run(&[
        "converge",
        "--to",
        "0123456789abcdef0123456789abcdef01234567",
    ]);
    assert_eq!(r.code, Some(2), "{}", r.all());
}

#[test]
fn rewritten_history_is_refused() {
    let Some(w) = world() else { return };
    let c1 = w.first();
    w.init();
    w.commit(Some(&w.alice), &[("policies/a.yaml", "a: 2\n")], "two");
    w.ok(&["converge", "--apply"]);
    w.fx.git(&w.repo, &["reset", "-q", "--hard", &c1]);
    w.commit(
        Some(&w.alice),
        &[("policies/a.yaml", "a: other\n")],
        "two again",
    );
    let r = w.run(&["converge", "--apply"]);
    assert_eq!(r.code, Some(2), "{}", r.all());
    assert!(r.err.contains("rewritten"), "{}", r.err);
    assert_eq!(w.read("policies/a.yaml").as_deref(), Some("a: 2\n"));
}

#[test]
fn machine_groups_render_the_adapter_list() {
    let Some(w) = world() else { return };
    w.first();
    w.commit(
        Some(&w.alice),
        &[
            (
                "adapters/laptops.yaml",
                "schema_version: 1\nharnesses: [codex, claude-code]\n",
            ),
            (
                "machines/m1.yaml",
                "schema_version: 1\ngroups: [laptops]\nexclude: [policies/a.yaml]\n",
            ),
        ],
        "groups",
    );
    w.init();
    let r = w.ok(&["converge", "--apply", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&r.out).unwrap();
    assert_eq!(v["applied"], true);
    let list = w.read("adapters.yaml").unwrap();
    assert!(list.contains("- claude-code\n- codex\n"), "{list}");
    assert_eq!(w.read("policies/a.yaml"), None, "excluded on this machine");
}

#[test]
fn init_refuses_what_it_cannot_trust() {
    let Some(w) = world() else { return };
    w.first();
    let bad = w.fx.p("bad-signers");
    fs::write(&bad, "# nobody\n").unwrap();
    let r = w.run(&[
        "converge",
        "init",
        w.repo.to_str().unwrap(),
        "--signers",
        bad.to_str().unwrap(),
    ]);
    assert_eq!(r.code, Some(2), "{}", r.all());
    assert!(r.err.contains("not an allowed-signers file"), "{}", r.err);
    let r = w.run(&["converge"]);
    assert_eq!(r.code, Some(2));
    assert!(r.err.contains("foremain converge init"), "{}", r.err);
    w.init();
    let r = w.run(&[
        "converge",
        "init",
        w.repo.to_str().unwrap(),
        "--signers",
        w.fx.p("trust-root").to_str().unwrap(),
    ]);
    assert_eq!(r.code, Some(2), "re-init needs --replace: {}", r.all());
    assert!(r.err.contains("--replace"), "{}", r.err);
}

#[test]
fn a_commit_that_is_not_a_desired_state_repo_is_refused() {
    let Some(w) = world() else { return };
    w.commit(Some(&w.alice), &[("README.md", "hi\n")], "no state file");
    w.init();
    let r = w.run(&["converge"]);
    assert_eq!(r.code, Some(2), "{}", r.all());
    assert!(
        r.err.contains("foremain.state.yaml is missing"),
        "{}",
        r.err
    );
}

/// Run gpg against `home` (its keyring directory), panicking on failure.
fn gpg(w: &W, home: &std::path::Path, args: &[&str]) -> Vec<u8> {
    let o = Command::new(w.fx.bin.join("gpg"))
        .env_clear()
        .env("PATH", &w.fx.bin)
        .env("GNUPGHOME", home)
        .args(["--batch", "--quiet", "--no-tty"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "gpg {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    o.stdout
}

#[test]
fn an_openpgp_signature_from_the_keyring_is_refused() {
    let Some(w) = world() else { return };
    let Some(g) = which("gpg") else {
        assert!(
            std::env::var_os("FOREMAIN_REQUIRE_SIGNATURE_TESTS").is_none(),
            "gpg not on PATH and FOREMAIN_REQUIRE_SIGNATURE_TESTS is set"
        );
        eprintln!("SKIP: gpg not on PATH; the OpenPGP refusal test needs it");
        return;
    };
    #[cfg(unix)]
    std::os::unix::fs::symlink(g, w.fx.bin.join("gpg")).unwrap();
    // Mallory's OpenPGP key: the secret half in her own keyring, the public
    // half imported into this machine's keyring (`~/.gnupg`, which `git
    // verify-commit` consults), as a colleague's key would be. She is in no
    // allowed-signers list.
    let theirs = w.fx.p("g");
    let ours = w.fx.home.join(".gnupg");
    for d in [&theirs, &ours] {
        fs::create_dir_all(d).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(d, fs::Permissions::from_mode(0o700)).unwrap();
        }
    }
    gpg(
        &w,
        &theirs,
        &[
            "--pinentry-mode",
            "loopback",
            "--passphrase",
            "",
            "--quick-gen-key",
            "Mallory <mallory@example.com>",
            "ed25519",
            "sign",
            "never",
        ],
    );
    let public = gpg(&w, &theirs, &["--armor", "--export"]);
    let asc = w.fx.p("mallory.asc");
    fs::write(&asc, public).unwrap();
    gpg(&w, &ours, &["--import", asc.to_str().unwrap()]);

    let c1 = w.first();
    w.init();
    w.ok(&["converge", "--apply"]);
    fs::write(w.repo.join("policies/a.yaml"), "a: evil\n").unwrap();
    w.fx.git(&w.repo, &["add", "-A"]);
    let theirs_s = theirs.to_str().unwrap().to_owned();
    w.fx.git_env(
        &w.repo,
        &[
            "-c",
            "user.email=mallory@example.com",
            "-c",
            "gpg.format=openpgp",
            "-c",
            "user.signingkey=mallory@example.com",
            "commit",
            "-q",
            "-S",
            "-m",
            "openpgp-signed",
        ],
        &[("GNUPGHOME", &theirs_s)],
    );
    let bad = w.head();
    let r = w.run(&["converge", "--apply"]);
    let _ = Command::new("gpgconf")
        .env("GNUPGHOME", &theirs)
        .args(["--kill", "gpg-agent"])
        .status();
    let _ = Command::new("gpgconf")
        .env("GNUPGHOME", &ours)
        .args(["--kill", "gpg-agent"])
        .status();
    assert_eq!(r.code, Some(2), "{}", r.all());
    assert!(r.err.contains(short(&bad)), "{}", r.err);
    assert!(r.err.contains("only SSH signatures"), "{}", r.err);
    assert_eq!(w.read("policies/a.yaml").as_deref(), Some("a: 1\n"));
    assert_eq!(w.applied(), c1);
}

#[test]
fn a_failed_apply_records_what_it_wrote() {
    let Some(w) = world() else { return };
    w.first();
    w.init();
    w.ok(&["converge", "--apply"]);
    w.commit(
        Some(&w.alice),
        &[
            ("policies/a.yaml", "a: 2\n"),
            ("scan-rules/extra.yaml", "x: 1\n"),
        ],
        "change one, add one",
    );
    // A file where the scan-rules directory goes makes the second write fail
    // after the change to policies/a.yaml landed.
    let blocker = w.managed("scan-rules");
    fs::write(&blocker, "not a directory\n").unwrap();
    let r = w.run(&["converge", "--apply"]);
    assert_eq!(r.code, Some(2), "{}", r.all());
    assert_eq!(w.read("policies/a.yaml").as_deref(), Some("a: 2\n"));
    fs::remove_file(&blocker).unwrap();
    let r = w.ok(&["converge", "--apply"]);
    assert!(
        !r.out.contains("drift: "),
        "the change written before the failure is not drift: {}",
        r.out
    );
    assert_eq!(w.read("scan-rules/extra.yaml").as_deref(), Some("x: 1\n"));
}

#[test]
fn a_lock_left_by_a_dead_run_does_not_block_and_a_live_one_does() {
    let Some(w) = world() else { return };
    w.first();
    w.init();
    let lock = w.fx.state.join("foremain/converge/run.lock");
    // A stale lock file from a run that died: no process holds it.
    fs::write(&lock, "12345 0\n").unwrap();
    w.ok(&["converge"]);
    // A run that is going holds the OS lock.
    let held = fs::OpenOptions::new().write(true).open(&lock).unwrap();
    held.try_lock().unwrap();
    let r = w.run(&["converge"]);
    assert_eq!(r.code, Some(2), "{}", r.all());
    assert!(r.err.contains("in progress"), "{}", r.err);
    drop(held);
    w.ok(&["converge"]);
}

#[test]
fn an_inherited_git_dir_does_not_redirect_the_cache() {
    // A git hook runs with GIT_DIR (and GIT_WORK_TREE) set to the repo it
    // fires in; converge must still act on its own cache.
    let Some(w) = world() else { return };
    w.first();
    w.init();
    let other = w.fx.p("other");
    fs::create_dir_all(&other).unwrap();
    w.fx.git(&other, &["init", "-q"]);
    let git_dir = other.join(".git");
    let envs = [
        ("GIT_DIR", git_dir.to_str().unwrap()),
        ("GIT_WORK_TREE", other.to_str().unwrap()),
    ];
    let r = w.fx.run_env(&w.fx.root, &["converge", "--apply"], &envs);
    assert_eq!(r.code, Some(0), "{}", r.all());
    assert_eq!(w.read("policies/a.yaml").as_deref(), Some("a: 1\n"));
}
