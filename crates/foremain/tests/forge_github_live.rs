//! The GitHub implementation against a real test repository (design 17,
//! row F0: "the GitHub implementation passes the same suite against a test
//! repo on manual dispatch").
//!
//! Runs only when `FOREMAIN_TEST_GITHUB_REPO` (`owner/name` of a repository
//! kept for this test, with no branch protection on its default branch) and
//! `GH_TOKEN` (a token that may push, open and merge pull requests and
//! create issues there) are set; the `forge-github` workflow job sets them
//! on manual dispatch. Every branch, pull request and issue it makes is
//! merged, deleted or closed before it ends.

#[allow(dead_code)] // this binary uses part of the shared fixtures
mod common;

use std::time::{SystemTime, UNIX_EPOCH};

use common::Fx;
use foremain_forge::github::GitHub;
use foremain_forge::{Created, Forge, NewPr, PrQuery, PrState, StateFilter};

fn which(name: &str) -> Option<std::path::PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|d| d.join(name))
        .find(|p| p.is_file())
}

#[test]
#[allow(clippy::too_many_lines)]
fn github_end_to_end() {
    let v = |k: &str| std::env::var(k).ok().filter(|s| !s.is_empty());
    let (Some(slug), Some(token), Some(gh)) =
        (v("FOREMAIN_TEST_GITHUB_REPO"), v("GH_TOKEN"), which("gh"))
    else {
        eprintln!(
            "SKIPPED: FOREMAIN_TEST_GITHUB_REPO, GH_TOKEN and gh are needed (the forge-github job on manual dispatch)"
        );
        return;
    };
    let fx = Fx::new();
    #[cfg(unix)]
    std::os::unix::fs::symlink(gh, fx.bin.join("gh")).unwrap();
    let env = [("GH_TOKEN", token.as_str())];
    let r = fx.p("work");
    let url = format!("https://x-access-token:{token}@github.com/{slug}.git");
    fx.git(&fx.root, &["clone", "-q", &url, r.to_str().unwrap()]);
    let trunk = fx
        .git(&r, &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"])
        .trim()
        .trim_start_matches("origin/")
        .to_owned();
    assert_eq!(
        trunk, "main",
        "the test repository's default branch must be main (foremAIn's default trunk)"
    );
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let name = format!("fm{nanos}");
    let branch = format!("track/{name}");
    fx.git(
        &r,
        &["checkout", "-q", "-b", &branch, &format!("origin/{trunk}")],
    );
    fx.commit(&r, &format!("{name}-a.txt"), "a\n", "test: a");
    fx.commit(&r, &format!("{name}-b.txt"), "b\n", "test: b");
    fx.git(&r, &["push", "-q", "origin", &branch]);
    let tip = fx.git(&r, &["rev-parse", "HEAD"]).trim().to_owned();

    // The library, through the same gh the CLI uses (GH_TOKEN inherited).
    let f = GitHub::new(&slug, &r);
    let login = f.identity_login().unwrap();
    assert_ne!(login, "", "gh is signed in");
    let Created::Pr(pr) = f
        .pr_create(&NewPr {
            head: branch.clone(),
            base: trunk.clone(),
            title: format!("foremain forge test {name}"),
            body: "Opened and merged by foremain's GitHub forge test.".into(),
        })
        .unwrap()
    else {
        panic!("GitHub returns a pull request");
    };
    assert_eq!(
        (pr.state, pr.head_sha.as_deref()),
        (PrState::Open, Some(tip.as_str()))
    );
    let listed = f
        .pr_list(&PrQuery::new(StateFilter::Open).head(&branch))
        .unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(f.pr_get(pr.number).unwrap().head, branch);
    let protection = f.protection_get(&trunk).unwrap();
    let checks = f.checks_list(&tip, Some(&trunk)).unwrap();
    for req in &protection.required_checks {
        assert!(checks.iter().any(|c| &c.name == req && c.required));
    }
    let _reviews = f.reviews_list(&pr).unwrap();

    // The CLI reads the same pull request.
    let out = fx.run_env(&r, &["forge", "pr", "list", "--head", &branch], &env);
    assert!(
        out.out.contains(&format!("#{}", pr.number)),
        "{}",
        out.all()
    );

    // Not merged yet: `track release` refuses; after a squash merge the
    // forge proves it.
    let pick = fx.run_env(&r, &["track", "pickup", &name], &env);
    assert_eq!(pick.code, Some(0), "{}", pick.all());
    let early = fx.run_env(&r, &["track", "release", &name, "--keep-worktree"], &env);
    assert_ne!(early.code, Some(0), "{}", early.all());
    assert!(f.merged_proof(&branch, Some(&tip)).unwrap().is_none());
    f.gh(&[
        "pr",
        "merge",
        &pr.number.to_string(),
        "--repo",
        &slug,
        "--squash",
        "--delete-branch",
    ])
    .unwrap();
    let proof = f.merged_proof(&branch, Some(&tip)).unwrap().expect("proof");
    assert_eq!(proof.number, pr.number);
    let released = fx.run_env(&r, &["track", "release", &name, "--keep-worktree"], &env);
    assert_eq!(released.code, Some(0), "{}", released.all());
    assert!(
        released.err.contains("has a merged PR"),
        "{}",
        released.all()
    );

    // Issues: open, read, comment, close.
    let url = f
        .gh(&[
            "issue",
            "create",
            "--repo",
            &slug,
            "--title",
            &format!("foremain forge test {name}"),
            "--body",
            "closed by the test",
        ])
        .unwrap();
    let n: u64 = url.trim().rsplit('/').next().unwrap().parse().unwrap();
    assert!(f.issues_get(n).unwrap().title.contains(&name));
    assert!(
        f.issues_list("open", 50)
            .unwrap()
            .iter()
            .any(|i| i.number == n)
    );
    f.issues_comment(n, "noted").unwrap();
    f.gh(&["issue", "close", &n.to_string(), "--repo", &slug])
        .unwrap();
}
