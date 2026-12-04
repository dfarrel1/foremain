//! Issue claims without a forge (design 21.5): claim files on the
//! `foremain/claims` branch of a bare repository, written by two clones.
//! Two claims at once race on a fast-forward push; the loser re-reads and
//! sees the winner's claim.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::process::Command;

use foremain_forge::ForgeError;
use foremain_forge::claims::{ClaimsBranch, Written};

fn git(dir: &Path, args: &[&str]) -> String {
    let o = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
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

fn world() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
    let t = tempfile::tempdir().unwrap();
    let root = t.path().to_path_buf();
    let origin = root.join("origin.git");
    git(&root, &["init", "-q", "--bare", origin.to_str().unwrap()]);
    let clone = |name: &str| {
        let c = root.join(name);
        git(
            &root,
            &["clone", "-q", origin.to_str().unwrap(), c.to_str().unwrap()],
        );
        git(
            &c,
            &["config", "user.email", &format!("{name}@example.com")],
        );
        git(&c, &["config", "user.name", name]);
        c
    };
    let a = clone("a");
    let b = clone("b");
    (t, origin, a, b)
}

type Decided = Result<Option<Option<String>>, ForgeError>;

#[test]
fn claims_are_written_read_and_removed_without_touching_any_other_branch() {
    let (_t, origin, a, b) = world();
    let ca = ClaimsBranch::new(&a, "origin");
    let cb = ClaimsBranch::new(&b, "origin");
    assert_eq!(ca.fetch().unwrap(), None, "no claims yet");

    let w = ca
        .update("login-timeout", "claim login-timeout", |cur| -> Decided {
            assert_eq!(cur, None);
            Ok(Some(Some("owner: teammate-a\n".into())))
        })
        .unwrap();
    assert!(matches!(w, Written::Pushed(_)), "{w:?}");

    let tip = cb.fetch().unwrap().expect("a tip");
    assert_eq!(
        cb.read(Some(&tip), "login-timeout").unwrap().as_deref(),
        Some("owner: teammate-a\n")
    );
    assert_eq!(cb.read(Some(&tip), "other").unwrap(), None);

    cb.update("other", "claim other", |_| -> Decided {
        Ok(Some(Some("owner: teammate-b\n".into())))
    })
    .unwrap();
    let tip = ca.fetch().unwrap().unwrap();
    let all = ca.read_all(&tip).unwrap();
    assert_eq!(
        all.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(),
        ["login-timeout", "other"]
    );

    // Nothing to change: nothing is pushed.
    let w = ca
        .update("other", "noop", |_| -> Decided { Ok(None) })
        .unwrap();
    assert_eq!(w, Written::Unchanged);

    // Removing a claim keeps the others.
    ca.update("login-timeout", "release", |_| -> Decided {
        Ok(Some(None))
    })
    .unwrap();
    let tip = cb.fetch().unwrap().unwrap();
    let all = cb.read_all(&tip).unwrap();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].0, "other");

    // Only the claims branch exists on the remote; no trunk was written.
    let heads = git(
        &origin,
        &["for-each-ref", "--format=%(refname)", "refs/heads"],
    );
    assert_eq!(heads.trim(), "refs/heads/foremain/claims");
}

#[test]
fn a_claim_pushed_first_wins_and_the_second_reads_it() {
    let (_t, _origin, a, b) = world();
    let ca = ClaimsBranch::new(&a, "origin");
    let cb = ClaimsBranch::new(&b, "origin");
    ca.update("seed", "seed", |_| -> Decided {
        Ok(Some(Some("owner: x\n".into())))
    })
    .unwrap();

    // Teammate A decides on what it fetched; before A pushes, teammate B
    // pushes a claim for the same issue. A's push is rejected, A re-reads,
    // and A's decision now sees B's claim.
    let calls = Cell::new(0);
    let w = ca
        .update("issue-7", "claim issue-7 by a", |cur| -> Decided {
            calls.set(calls.get() + 1);
            if calls.get() == 1 {
                assert_eq!(cur, None);
                cb.update("issue-7", "claim issue-7 by b", |_| -> Decided {
                    Ok(Some(Some("owner: teammate-b\n".into())))
                })
                .unwrap();
                return Ok(Some(Some("owner: teammate-a\n".into())));
            }
            assert_eq!(cur, Some("owner: teammate-b\n"), "the second read sees B");
            Ok(None)
        })
        .unwrap();
    assert_eq!(calls.get(), 2);
    assert_eq!(w, Written::Unchanged);
    let tip = ca.fetch().unwrap().unwrap();
    assert_eq!(
        ca.read(Some(&tip), "issue-7").unwrap().as_deref(),
        Some("owner: teammate-b\n")
    );
}
