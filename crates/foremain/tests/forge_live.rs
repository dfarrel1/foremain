//! Phase F0's gate against a real Forgejo (or Gitea) server (design 17,
//! row F0): create a repository, push a branch, open a pull request, set
//! branch protection with a required check, read checks and reviews, and
//! prove the merge for `foremain track release`.
//!
//! CI starts Forgejo from its official container image, pinned by digest,
//! creates two users and their tokens, and runs this test with:
//!
//! | Variable | Holds |
//! |---|---|
//! | `FOREMAIN_TEST_FORGE_URL` | The server's web address, on loopback |
//! | `FOREMAIN_TEST_FORGE_KIND` | `forgejo` or `gitea` |
//! | `FOREMAIN_TEST_FORGE_OWNER`, `..._OWNER_TOKEN` | The repository owner |
//! | `FOREMAIN_TEST_FORGE_REVIEWER`, `..._REVIEWER_TOKEN` | A second person who reviews |
//!
//! Without them the test says it did not run and passes; nothing here
//! reaches anything but the loopback server.

mod common;

use std::time::{SystemTime, UNIX_EPOCH};

use common::Fx;
use foremain_forge::forgejo::Forgejo;
use foremain_forge::http::{Method, Ureq};
use foremain_forge::{
    CheckState, Created, ErrorKind, Forge, Kind, NewPr, PrQuery, PrState, ReviewState, Source,
    StateFilter, required_checks_pass,
};
use serde_json::json;

struct Server {
    url: String,
    kind: Kind,
    owner: String,
    owner_token: String,
    reviewer: String,
    reviewer_token: String,
}

fn server() -> Option<Server> {
    let v = |k: &str| std::env::var(k).ok().filter(|s| !s.is_empty());
    Some(Server {
        url: v("FOREMAIN_TEST_FORGE_URL")?,
        kind: match v("FOREMAIN_TEST_FORGE_KIND").as_deref() {
            Some("gitea") => Kind::Gitea,
            _ => Kind::Forgejo,
        },
        owner: v("FOREMAIN_TEST_FORGE_OWNER")?,
        owner_token: v("FOREMAIN_TEST_FORGE_OWNER_TOKEN")?,
        reviewer: v("FOREMAIN_TEST_FORGE_REVIEWER")?,
        reviewer_token: v("FOREMAIN_TEST_FORGE_REVIEWER_TOKEN")?,
    })
}

fn client(s: &Server, repo: &str, token: &str) -> Forgejo {
    Forgejo::new(
        s.kind,
        &s.url,
        repo,
        Some(token.to_owned()),
        "FOREMAIN_TEST_FORGE_OWNER_TOKEN",
        Box::new(Ureq::new()),
    )
}

#[test]
#[allow(clippy::too_many_lines, clippy::many_single_char_names)]
fn forgejo_end_to_end() {
    let Some(s) = server() else {
        eprintln!(
            "SKIPPED: FOREMAIN_TEST_FORGE_URL and the user variables are not set (CI's forgejo job sets them)"
        );
        return;
    };
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let name = format!("fm-{nanos}");
    let slug = format!("{}/{name}", s.owner);
    let owner = client(&s, &slug, &s.owner_token);
    let reviewer = client(&s, &slug, &s.reviewer_token);

    // Create the repository; the reviewer may write.
    owner
        .call(
            Method::Post,
            "/user/repos",
            Some(&json!({"name": name, "auto_init": true, "default_branch": "main"})),
        )
        .expect("create repo");
    owner
        .call(
            Method::Put,
            &format!("/repos/{slug}/collaborators/{}", s.reviewer),
            Some(&json!({"permission": "write"})),
        )
        .expect("add collaborator");
    assert_eq!(owner.identity_login().unwrap(), s.owner);

    // Clone over HTTP and declare the forge in the marker, with the token
    // arriving in a named variable.
    let fx = Fx::new();
    let host = s
        .url
        .split_once("://")
        .map_or(s.url.as_str(), |(_, h)| h)
        .trim_end_matches('/');
    let scheme = s.url.split_once("://").map_or("http", |(p, _)| p);
    let clone_url = format!("{scheme}://{}:{}@{host}/{slug}.git", s.owner, s.owner_token);
    let r = fx.p("work");
    fx.git(&fx.root, &["clone", "-q", &clone_url, r.to_str().unwrap()]);
    let kind_word = if s.kind == Kind::Gitea {
        "gitea"
    } else {
        "forgejo"
    };
    fx.commit(
        &r,
        ".foremain.yaml",
        &format!(
            "schema_version: 2\nforge:\n  kind: {kind_word}\n  url: {}\n  repo: {slug}\n  token_env: TEAM_FORGE_TOKEN\n",
            s.url
        ),
        "chore: declare the forge",
    );
    fx.git(&r, &["push", "-q", "origin", "main"]);
    let env = [("TEAM_FORGE_TOKEN", s.owner_token.as_str())];

    let st = fx.run_env(&r, &["forge", "status"], &env);
    assert_eq!(st.code, Some(0), "{}", st.all());
    assert!(
        st.out.contains(&format!("signed in as {}", s.owner)),
        "{}",
        st.out
    );
    assert!(st.out.contains("chosen by marker"), "{}", st.out);
    let st = fx.run(&r, &["forge", "status"]);
    assert!(
        st.out.contains("TEAM_FORGE_TOKEN is not set"),
        "without the variable the API is reported unusable: {}",
        st.out
    );

    // A two-commit branch, so a squash merge defeats the patch-id check
    // and `track release` must ask the forge.
    fx.git(&r, &["checkout", "-q", "-b", "track/t"]);
    fx.commit(&r, "a.txt", "a\n", "feat: a");
    fx.commit(&r, "b.txt", "b\n", "feat: b");
    fx.git(&r, &["push", "-q", "origin", "track/t"]);
    let tip = fx.git(&r, &["rev-parse", "HEAD"]).trim().to_owned();

    let created = fx.run_env(
        &r,
        &["forge", "pr", "create", "--title", "add a and b", "--json"],
        &env,
    );
    assert_eq!(created.code, Some(0), "{}", created.all());
    let pr: serde_json::Value = serde_json::from_str(&created.out).expect("json");
    let number = pr["number"].as_u64().expect("number");
    assert_eq!(pr["head"], "track/t");
    assert_eq!(pr["head_sha"], tip.as_str());
    let listed = owner
        .pr_list(&PrQuery::new(StateFilter::Open).head("track/t"))
        .unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].number, number);
    let got = owner.pr_get(number).unwrap();
    assert_eq!((got.state, got.base.as_str()), (PrState::Open, "main"));

    // Branch protection: one approval and the `ci` check.
    owner
        .call(
            Method::Post,
            &format!("/repos/{slug}/branch_protections"),
            Some(&json!({
                "rule_name": "main",
                "branch_name": "main",
                "enable_status_check": true,
                "status_check_contexts": ["ci"],
                "required_approvals": 1,
            })),
        )
        .expect("protect main");
    let p = owner.protection_get("main").unwrap();
    assert!(p.protected);
    assert_eq!(p.required_checks, ["ci"]);
    assert_eq!(p.required_approvals, 1);
    assert!(!owner.protection_get("track/t").unwrap().protected);

    // The required check is missing, then pending, then passes.
    let checks = owner.checks_list(&tip, Some("main")).unwrap();
    let ci = checks.iter().find(|c| c.name == "ci").unwrap();
    assert_eq!((ci.state, ci.required), (CheckState::Missing, true));
    let out = fx.run_env(&r, &["forge", "pr", "checks", &number.to_string()], &env);
    assert_eq!(out.code, Some(1), "{}", out.all());
    assert!(out.out.contains("missing\trequired\tci"), "{}", out.out);
    let status = |state: &str| {
        owner
            .call(
                Method::Post,
                &format!("/repos/{slug}/statuses/{tip}"),
                Some(&json!({"state": state, "context": "ci", "description": "test"})),
            )
            .expect("post status");
    };
    status("pending");
    let checks = owner.checks_list(&tip, Some("main")).unwrap();
    assert_eq!(
        checks.iter().find(|c| c.name == "ci").unwrap().state,
        CheckState::Pending
    );
    assert!(!required_checks_pass(&checks));
    status("success");
    let out = fx.run_env(&r, &["forge", "pr", "checks", "track/t"], &env);
    assert_eq!(out.code, Some(0), "{}", out.all());
    assert!(out.out.contains("required checks on"), "{}", out.out);
    assert!(out.out.contains("PASS"), "{}", out.out);

    // Review: requested, then approved by the second person.
    owner.reviews_request(&got, &s.reviewer).unwrap();
    reviewer
        .call(
            Method::Post,
            &format!("/repos/{slug}/pulls/{number}/reviews"),
            Some(&json!({"event": "APPROVED", "body": "looks right"})),
        )
        .expect("approve");
    let reviews = owner.reviews_list(&got).unwrap();
    assert!(
        reviews.iter().any(|r| r.author == s.reviewer
            && r.state == ReviewState::Approved
            && r.source == Source::Forge),
        "{reviews:?}"
    );
    let out = fx.run_env(&r, &["forge", "pr", "reviews", &number.to_string()], &env);
    assert_eq!(out.code, Some(0), "{}", out.all());
    assert!(out.out.contains("counted approvals: 1"), "{}", out.out);

    // Not merged yet: no proof, and `track release` refuses.
    assert!(owner.merged_proof("track/t", Some(&tip)).unwrap().is_none());
    let pick = fx.run_env(&r, &["track", "pickup", "t"], &env);
    assert_eq!(pick.code, Some(0), "{}", pick.all());
    let early = fx.run_env(&r, &["track", "release", "t", "--keep-worktree"], &env);
    assert_ne!(early.code, Some(0), "{}", early.all());
    assert!(
        early.err.contains("no merged PR was found"),
        "{}",
        early.all()
    );

    // Squash-merge on the forge; the proof names this tip. The server
    // checks mergeability in the background and answers 405 "try again
    // later" until it has, so the merge is retried for up to a minute.
    let start = std::time::Instant::now();
    loop {
        match owner.call(
            Method::Post,
            &format!("/repos/{slug}/pulls/{number}/merge"),
            Some(&json!({"Do": "squash"})),
        ) {
            Ok(_) => break,
            Err(e) if e.what.contains("status 405") && start.elapsed().as_secs() < 60 => {
                std::thread::sleep(std::time::Duration::from_secs(1));
            }
            Err(e) => panic!("merge: {e}"),
        }
    }
    let proof = owner
        .merged_proof("track/t", Some(&tip))
        .unwrap()
        .expect("merged proof");
    assert_eq!(proof.number, number);
    assert!(proof.merge_commit.is_some());
    assert!(
        owner
            .merged_proof("track/t", Some("0000000000000000000000000000000000000000"))
            .unwrap()
            .is_none(),
        "a different tip is not proven merged"
    );
    let merged = owner.pr_list(&PrQuery::new(StateFilter::Merged)).unwrap();
    assert!(merged.iter().any(|p| p.number == number));

    let released = fx.run_env(&r, &["track", "release", "t", "--keep-worktree"], &env);
    assert_eq!(released.code, Some(0), "{}", released.all());
    assert!(
        released.err.contains("has a merged PR"),
        "{}",
        released.all()
    );

    // Issues.
    let issue = owner
        .call(
            Method::Post,
            &format!("/repos/{slug}/issues"),
            Some(&json!({"title": "follow-up"})),
        )
        .expect("create issue");
    let n = issue["number"].as_u64().unwrap();
    assert_eq!(owner.issues_get(n).unwrap().title, "follow-up");
    assert!(
        owner
            .issues_list("open", 10)
            .unwrap()
            .iter()
            .any(|i| i.number == n)
    );
    owner.issues_comment(n, "noted").unwrap();

    // A wrong token is an authentication error, never an empty answer.
    let bad = client(&s, &slug, "not-a-token");
    let e = bad.pr_list(&PrQuery::new(StateFilter::Open)).unwrap_err();
    assert_eq!(e.kind, ErrorKind::Auth, "{e}");

    // Creating a PR from the library also works (the CLI did it above).
    fx.git(&r, &["checkout", "-q", "-b", "second", "origin/main"]);
    fx.commit(&r, "c.txt", "c\n", "feat: c");
    fx.git(&r, &["push", "-q", "origin", "second"]);
    let Created::Pr(p2) = owner
        .pr_create(&NewPr {
            head: "second".into(),
            base: "main".into(),
            title: "c".into(),
            body: "body".into(),
        })
        .unwrap()
    else {
        panic!("a forge returns a pull request");
    };
    assert_eq!(p2.state, PrState::Open);
}
