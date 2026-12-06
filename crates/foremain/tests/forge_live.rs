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

#[allow(dead_code)] // this binary uses part of the shared fixtures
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

/// Squash-merge a pull request. The server checks mergeability in the
/// background and answers 405 "try again later" until it has, so the merge
/// is retried for up to a minute.
fn merge(f: &Forgejo, slug: &str, number: u64) {
    let start = std::time::Instant::now();
    loop {
        match f.call(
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
}

/// Post the `ci` commit status.
fn status_on(f: &Forgejo, slug: &str, sha: &str, state: &str) {
    f.call(
        Method::Post,
        &format!("/repos/{slug}/statuses/{sha}"),
        Some(&json!({"state": state, "context": "ci", "description": "test"})),
    )
    .expect("post status");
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

    // Squash-merge on the forge; the proof names this tip.
    merge(&owner, &slug, number);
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

    // Taking an issue (design 21.5): one holder, named in every refusal.
    let as_reviewer = [("TEAM_FORGE_TOKEN", s.reviewer_token.as_str())];
    let ns = n.to_string();
    let took = fx.run_env(
        &r,
        &["issue", "take", &ns, "--no-track", "--eta", "Friday"],
        &env,
    );
    assert_eq!(took.code, Some(0), "{}", took.all());
    assert_eq!(owner.issues_get(n).unwrap().assignees, [s.owner.as_str()]);
    let comments = |want: &str| {
        owner
            .call(
                Method::Get,
                &format!("/repos/{slug}/issues/{n}/comments"),
                None,
            )
            .expect("comments")
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["body"].as_str().unwrap_or("").starts_with(want))
    };
    assert!(comments("taking: "), "the take comment is on the issue");
    let refused = fx.run_env(&r, &["issue", "take", &ns, "--no-track"], &as_reviewer);
    assert_eq!(refused.code, Some(1), "{}", refused.all());
    assert!(
        refused.err.contains(&format!("held by {}", s.owner)),
        "{}",
        refused.all()
    );
    let checked = fx.run_env(&r, &["issue", "check", &ns], &as_reviewer);
    assert_eq!(checked.code, Some(1), "{}", checked.all());
    let released = fx.run_env(
        &r,
        &["issue", "release", &ns, "--note", "handing over"],
        &env,
    );
    assert_eq!(released.code, Some(0), "{}", released.all());
    assert_eq!(owner.issues_get(n).unwrap().assignees, Vec::<String>::new());
    assert!(comments("released: "), "the release note is on the issue");
    let took = fx.run_env(&r, &["issue", "take", &ns, "--no-track"], &as_reviewer);
    assert_eq!(took.code, Some(0), "{}", took.all());
    assert_eq!(
        owner.issues_get(n).unwrap().assignees,
        [s.reviewer.as_str()]
    );

    // A pull request that closes the issue releases it.
    fx.git(&r, &["fetch", "-q", "origin"]);
    fx.git(&r, &["checkout", "-q", "-b", "fix-issue", "origin/main"]);
    fx.commit(&r, "fix.txt", "fixed\n", &format!("fix: closes #{n}"));
    fx.git(&r, &["push", "-q", "origin", "fix-issue"]);
    let Created::Pr(fix) = owner
        .pr_create(&NewPr {
            head: "fix-issue".into(),
            base: "main".into(),
            title: "fix".into(),
            body: format!("Closes #{n}"),
        })
        .unwrap()
    else {
        panic!("a forge returns a pull request");
    };
    status_on(&owner, &slug, fix.head_sha.as_deref().unwrap(), "success");
    reviewer
        .call(
            Method::Post,
            &format!("/repos/{slug}/pulls/{}/reviews", fix.number),
            Some(&json!({"event": "APPROVED", "body": "ok"})),
        )
        .expect("approve");
    merge(&owner, &slug, fix.number);
    let start = std::time::Instant::now();
    while owner.issues_get(n).unwrap().state != "closed" {
        assert!(
            start.elapsed().as_secs() < 60,
            "the merge did not close #{n}"
        );
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
    let free = fx.run_env(&r, &["issue", "check", &ns], &env);
    assert_eq!(free.code, Some(0), "{}", free.all());
    assert!(free.err.contains("is closed"), "{}", free.all());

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

/// Design 39.9 and 39.5 C4 against the real server: `org.member` says no
/// for a login outside an organization and yes once an owner adds it.
#[test]
fn org_member_follows_the_organization_on_the_server() {
    let Some(s) = server() else {
        eprintln!("SKIP: no FOREMAIN_TEST_FORGE_URL; the org.member test needs a Forgejo");
        return;
    };
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .subsec_nanos();
    let org = format!("team-{nanos}");
    let owner = client(&s, &format!("{org}/x"), &s.owner_token);
    owner
        .call(Method::Post, "/orgs", Some(&json!({"username": org})))
        .expect("create the organization");
    assert!(
        owner.org_member(&org, &s.owner).unwrap(),
        "the creator is a member"
    );
    assert!(
        !owner.org_member(&org, &s.reviewer).unwrap(),
        "the reviewer is not a member yet"
    );
    let teams = owner
        .call(Method::Get, &format!("/orgs/{org}/teams"), None)
        .expect("list teams");
    let id = teams[0]["id"].as_u64().expect("the owners team");
    owner
        .call(
            Method::Put,
            &format!("/teams/{id}/members/{}", s.reviewer),
            None,
        )
        .expect("add the reviewer");
    assert!(
        owner.org_member(&org, &s.reviewer).unwrap(),
        "the reviewer is a member once added"
    );
}

/// Design 39.9 against the real server: `user.signing_keys` reads the SSH
/// keys a login publishes, which `team signers` builds the state repo's
/// allowed signers from.
#[test]
fn signing_keys_are_read_from_the_server() {
    let Some(s) = server() else {
        eprintln!("SKIP: no FOREMAIN_TEST_FORGE_URL; the signing-keys test needs a Forgejo");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let key = dir.path().join("k");
    let o = std::process::Command::new("ssh-keygen")
        .args([
            "-q",
            "-t",
            "ed25519",
            "-N",
            "",
            "-C",
            "reviewer@laptop",
            "-f",
        ])
        .arg(&key)
        .output()
        .unwrap();
    assert!(o.status.success());
    let public = std::fs::read_to_string(key.with_extension("pub")).unwrap();
    let bare: String = public
        .split_whitespace()
        .take(2)
        .collect::<Vec<_>>()
        .join(" ");
    let owner = client(&s, &format!("{}/x", s.owner), &s.owner_token);
    let before = owner.signing_keys(&s.reviewer).unwrap();
    assert!(!before.contains(&bare));
    owner
        .call(
            Method::Post,
            &format!("/admin/users/{}/keys", s.reviewer),
            Some(
                &json!({"key": public.trim(), "title": format!("signing-{}", std::process::id())}),
            ),
        )
        .expect("add the reviewer's key");
    let after = owner.signing_keys(&s.reviewer).unwrap();
    assert!(after.contains(&bare), "{after:?}");
    assert!(
        after.iter().all(|k| !k.contains("reviewer@laptop")),
        "keys come without their comment"
    );
}

/// Standard base64, for an HTTP Basic header.
fn b64(input: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in input.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for (i, shift) in [18u32, 12, 6, 0].iter().enumerate() {
            if i <= c.len() {
                out.push(char::from(T[((n >> shift) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// Design 39.5 C15 against the real server: a forge token that is revoked
/// fails closed. A user and a token are made, the token works, the token
/// is deleted on the server, and the next calls with it are refused as an
/// authentication failure that names where the token comes from; nothing
/// in foremAIn keeps a copy that would let a later call through.
#[test]
fn a_revoked_forge_token_fails_closed() {
    use foremain_forge::http::{Http, Request};
    let Some(s) = server() else {
        eprintln!("SKIP: no FOREMAIN_TEST_FORGE_URL; the revocation test needs a Forgejo");
        return;
    };
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .subsec_nanos();
    let user = format!("revoke-{nanos}");
    let password = format!("Pw-{nanos}-not-secret");
    let admin = client(&s, &format!("{}/x", s.owner), &s.owner_token);
    admin
        .call(
            Method::Post,
            "/admin/users",
            Some(&json!({
                "username": user, "password": password, "email": format!("{user}@example.com"),
                "must_change_password": false
            })),
        )
        .expect("create the user");
    let basic = format!("Basic {}", b64(format!("{user}:{password}").as_bytes()));
    let http = Ureq::new();
    let send = |method: Method, path: &str, body: Option<serde_json::Value>| {
        http.send(&Request {
            method,
            url: format!("{}/api/v1{path}", s.url.trim_end_matches('/')),
            auth: Some(basic.clone()),
            body: body.map(|b| b.to_string()),
        })
        .expect("the server answers")
    };
    let made = send(
        Method::Post,
        &format!("/users/{user}/tokens"),
        Some(json!({"name": "c15", "scopes": ["read:user", "read:organization"]})),
    );
    assert_eq!(made.status, 201, "{}", made.body);
    let token = serde_json::from_str::<serde_json::Value>(&made.body).unwrap()["sha1"]
        .as_str()
        .unwrap()
        .to_owned();
    let f = Forgejo::new(
        s.kind,
        &s.url,
        &format!("{user}/x"),
        Some(token),
        "FOREMAIN_FORGE_TOKEN",
        Box::new(Ureq::new()),
    );
    assert_eq!(f.identity_login().unwrap(), user, "the token works");

    let gone = send(Method::Delete, &format!("/users/{user}/tokens/c15"), None);
    assert_eq!(gone.status, 204, "{}", gone.body);
    for attempt in 1..=2 {
        let e = f.identity_login().unwrap_err();
        assert_eq!(e.kind, ErrorKind::Auth, "attempt {attempt}: {e:?}");
        assert!(
            e.fix.contains("FOREMAIN_FORGE_TOKEN"),
            "attempt {attempt}: the fix does not name the token's source: {}",
            e.fix
        );
    }
}
