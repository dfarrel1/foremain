//! `foremain forge` and the forge each command reaches (design 21.3, 21.4),
//! hermetic: local bare remotes are the plain-git floor; a hosted URL on an
//! unknown host is never guessed.

mod common;

use std::fs;
use std::path::Path;

use common::Fx;

fn which(name: &str) -> Option<std::path::PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

#[test]
fn status_names_the_floor_and_its_degraded_rows() {
    let fx = Fx::new();
    let r = fx.newrepo("st");
    let out = fx.run(&r, &["forge", "status"]);
    assert_eq!(out.code, Some(0), "{}", out.all());
    assert!(
        out.out
            .contains("origin: plain git (remote origin), chosen by local-remote"),
        "{}",
        out.out
    );
    assert!(
        out.out
            .contains("pr.create        degraded: branch push plus a review-request bus event"),
        "{}",
        out.out
    );
    assert!(
        out.out
            .contains("protection.get   unavailable: the SSH access list is the only gate")
    );
    let json = fx.run(&r, &["forge", "status", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&json.out).expect("json");
    assert_eq!(v[0]["kind"], "git");
    assert_eq!(v[0]["by"], "local-remote");
}

#[test]
fn an_unknown_host_is_never_guessed() {
    let fx = Fx::new();
    let r = fx.newrepo("unk");
    fx.git(
        &r,
        &[
            "remote",
            "set-url",
            "origin",
            "git@forge.example.com:team/unk.git",
        ],
    );
    let out = fx.run(&r, &["forge", "status"]);
    assert!(out.out.contains("origin: no forge"), "{}", out.all());
    assert!(out.out.contains("forge: {kind: forgejo"), "{}", out.out);
    // Declared, it is used.
    fx.commit(
        &r,
        ".foremain.yaml",
        "schema_version: 2\nforge: {kind: forgejo, url: 'https://forge.example.com'}\n",
        "declare",
    );
    let out = fx.run(&r, &["forge", "status"]);
    assert!(
        out.out
            .contains("origin: Forgejo (team/unk on https://forge.example.com), chosen by marker"),
        "{}",
        out.out
    );
    assert!(
        out.out.contains("FOREMAIN_FORGE_TOKEN is not set"),
        "no token, no network call that could succeed: {}",
        out.out
    );
}

#[test]
fn closeout_and_overlap_on_plain_git_say_so() {
    let fx = Fx::new();
    let r = fx.newrepo("pg");
    let s = fx.tmp.to_str().unwrap().to_owned();
    let out = fx.run(&r, &["closeout", "check", "--scratch", &s, "--json"]);
    let v: serde_json::Value = serde_json::from_str(&out.out).expect("json");
    let open = v["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "open-prs")
        .unwrap()
        .clone();
    assert_eq!(open["status"], "skipped", "{open}");
    assert_eq!(v["clean"], true, "{}", out.out);
    let out = fx.run(&r, &["pr", "overlap"]);
    assert_eq!(out.code, Some(1));
    assert!(out.err.contains("is plain git"), "{}", out.err);
}

#[test]
fn floor_pr_create_posts_a_review_request_on_the_bus() {
    let fx = Fx::new();
    let r = fx.newrepo("rq");
    fx.git(&r, &["checkout", "-q", "-b", "feat"]);
    fx.commit(&r, "f", "f", "feat: f");
    let out = fx.run(&r, &["forge", "pr", "create", "--title", "add f"]);
    assert_eq!(out.code, Some(1), "not pushed yet: {}", out.all());
    assert!(out.err.contains("fix: git push origin feat"), "{}", out.err);
    fx.git(&r, &["push", "-q", "origin", "feat"]);
    let out = fx.run(&r, &["forge", "pr", "create", "--title", "add f"]);
    assert_eq!(out.code, Some(0), "{}", out.all());
    assert!(
        out.out.starts_with("review requested: feat ("),
        "{}",
        out.out
    );
    assert!(out.err.contains("posted to the bus as"), "{}", out.err);
    let bus = fx.run_env(
        &r,
        &["bus", "read", "--include-own"],
        &[("FOREMAIN_SESSION_ID", "reader")],
    );
    assert!(bus.out.contains("review requested: feat"), "{}", bus.all());
    let list = fx.run(&r, &["forge", "pr", "list"]);
    assert!(list.out.contains("-\topen\t"), "{}", list.out);
    assert!(list.out.contains("feat -> main"), "{}", list.out);
}

/// A user config that does not parse stops `forge pr create` before its
/// lease check: no review request is posted on the defaults.
#[test]
fn pr_create_refuses_a_malformed_user_config() {
    let fx = Fx::new();
    let r = fx.newrepo("bc");
    fx.git(&r, &["checkout", "-q", "-b", "feat"]);
    fx.commit(&r, "f", "f", "feat: f");
    fx.git(&r, &["push", "-q", "origin", "feat"]);
    let file = fx.config.join("foremain/config.yaml");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "team: [unclosed\n").unwrap();
    let out = fx.run(&r, &["forge", "pr", "create", "--title", "add f"]);
    assert_eq!(out.code, Some(1), "{}", out.all());
    assert!(
        out.err.starts_with(&format!(
            "foremain forge pr create: the user config cannot be used: {}: ",
            file.display()
        )),
        "{}",
        out.err
    );
    // On plain git a pull request is a review request on the bus: none was
    // posted.
    assert!(!out.out.contains("review requested"), "{}", out.out);
    let bus = fx.run_env(
        &r,
        &["bus", "read", "--include-own"],
        &[("FOREMAIN_SESSION_ID", "reader")],
    );
    assert_eq!(bus.code, Some(0), "{}", bus.all());
    assert!(!bus.out.contains("review requested: feat"), "{}", bus.all());
}

fn keygen(fx: &Fx, name: &str) -> (std::path::PathBuf, String) {
    let key = fx.p(&format!("{name}_ed25519"));
    let ok = std::process::Command::new(fx.bin.join("ssh-keygen"))
        .args(["-q", "-t", "ed25519", "-N", "", "-C", name, "-f"])
        .arg(&key)
        .status()
        .is_ok_and(|s| s.success());
    assert!(ok, "ssh-keygen");
    let public = fs::read_to_string(key.with_extension("pub")).unwrap();
    (key, public.trim().to_owned())
}

fn signer(fx: &Fx, dir: &Path, name: &str, key: &Path, allowed: &Path) {
    for (k, v) in [
        ("user.email", format!("{name}@example.com")),
        ("user.signingkey", key.display().to_string()),
        ("gpg.format", "ssh".to_owned()),
        ("gpg.ssh.allowedSignersFile", allowed.display().to_string()),
    ] {
        fx.git(dir, &["config", k, &v]);
    }
}

/// Design 21.4 through the CLI: a signed review note and a signed check
/// note from a second clone count; the trailer is shown and not counted.
#[test]
fn floor_signed_notes_through_the_cli() {
    let Some(kg) = which("ssh-keygen") else {
        eprintln!("SKIPPED: ssh-keygen is not installed");
        return;
    };
    let fx = Fx::new();
    #[cfg(unix)]
    std::os::unix::fs::symlink(kg, fx.bin.join("ssh-keygen")).unwrap();
    let r = fx.newrepo("notes");
    let (akey, apub) = keygen(&fx, "alice");
    let (bkey, bpub) = keygen(&fx, "bob");
    let allowed = fx.p("allowed_signers");
    fs::write(
        &allowed,
        format!("alice@example.com {apub}\nbob@example.com {bpub}\n"),
    )
    .unwrap();
    signer(&fx, &r, "alice", &akey, &allowed);
    fx.git(&r, &["checkout", "-q", "-b", "feat"]);
    fx.commit(
        &r,
        "f",
        "f",
        "feat: f\n\nReviewed-by: Carol <carol@example.com>",
    );
    fx.git(&r, &["push", "-q", "origin", "feat"]);

    let b = fx.p("bob");
    fx.git(
        &fx.root,
        &[
            "clone",
            "-q",
            fx.p("notes.origin.git").to_str().unwrap(),
            b.to_str().unwrap(),
        ],
    );
    signer(&fx, &b, "bob", &bkey, &allowed);
    let out = fx.run(
        &b,
        &[
            "forge",
            "note",
            "review",
            "origin/feat",
            "--state",
            "approved",
            "--push",
        ],
    );
    assert_eq!(out.code, Some(0), "{}", out.all());
    assert!(
        out.out.contains("as bob@example.com: approved"),
        "{}",
        out.out
    );
    let out = fx.run(
        &b,
        &[
            "forge",
            "note",
            "check",
            "origin/feat",
            "--name",
            "ci",
            "--state",
            "success",
            "--push",
        ],
    );
    assert_eq!(out.code, Some(0), "{}", out.all());

    let out = fx.run(&r, &["forge", "pr", "reviews", "feat"]);
    assert_eq!(out.code, Some(0), "{}", out.all());
    assert!(
        out.out.contains("approved\tbob@example.com\tsigned-note"),
        "{}",
        out.out
    );
    assert!(
        out.out
            .contains("Carol <carol@example.com>\ttrailer (not counted)"),
        "{}",
        out.out
    );
    assert!(out.out.contains("counted approvals: 1"), "{}", out.out);
    let out = fx.run(&r, &["forge", "pr", "checks", "feat", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&out.out).expect("json");
    assert_eq!(v["checks"][0]["name"], "ci");
    assert_eq!(v["checks"][0]["source"], "signed-note");

    // Without the signing setup, the refusal says how to set it up.
    let out = fx.run_env(
        &r,
        &["forge", "note", "review", "feat", "--state", "approved"],
        &[
            ("GIT_CONFIG_COUNT", "1"),
            ("GIT_CONFIG_KEY_0", "user.signingkey"),
            ("GIT_CONFIG_VALUE_0", ""),
        ],
    );
    assert_eq!(out.code, Some(1), "{}", out.all());
    assert!(out.err.contains("user.signingkey"), "{}", out.err);
}
