//! Each forge's `support()` agrees with what its methods do: an operation it
//! does not declare unavailable never answers [`ErrorKind::Unsupported`].
//!
//! Every method is called with placeholder arguments and nothing behind it:
//! plain git over a repository with no remote, Forgejo and Gitea over a
//! transport that fails every request, GitHub with no `gh` on `PATH` (in a
//! child run of this test, so the rest of the binary keeps its `PATH`). The
//! calls fail; the test only asserts how.

use std::path::Path;
use std::process::Command;

use foremain_forge::forgejo::Forgejo;
use foremain_forge::github::GitHub;
use foremain_forge::http::{Http, Request, Response};
use foremain_forge::plain::PlainGit;
use foremain_forge::{
    ErrorKind, Forge, Kind, NewPr, Op, Pr, PrQuery, PrState, StateFilter, Support,
};

/// A transport that refuses every request.
#[derive(Debug)]
struct Refused;

impl Http for Refused {
    fn send(&self, _req: &Request) -> Result<Response, String> {
        Err("connection refused (test transport)".into())
    }
}

fn pr() -> Pr {
    Pr {
        number: 1,
        title: "t".into(),
        state: PrState::Open,
        head: "feature".into(),
        head_sha: Some("0123456789abcdef0123456789abcdef01234567".into()),
        base: "main".into(),
        url: None,
        author: None,
        mergeable: None,
        merge_commit: None,
    }
}

/// Call the method behind `op`; `None` for an operation no method answers.
fn call(f: &dyn Forge, op: Op) -> Option<Result<(), ErrorKind>> {
    let kind = |e: foremain_forge::ForgeError| e.kind;
    let pr = pr();
    Some(match op {
        Op::PrCreate => f
            .pr_create(&NewPr {
                head: "feature".into(),
                base: "main".into(),
                title: "t".into(),
                body: String::new(),
            })
            .map(drop)
            .map_err(kind),
        Op::PrList => f
            .pr_list(&PrQuery::new(StateFilter::Open))
            .map(drop)
            .map_err(kind),
        Op::PrGet => f.pr_get(1).map(drop).map_err(kind),
        Op::MergedProof => f.merged_proof("feature", None).map(drop).map_err(kind),
        Op::PrAutomerge => f.pr_automerge(&pr, None).map_err(kind),
        Op::ReviewsList => f.reviews_list(&pr).map(drop).map_err(kind),
        Op::ReviewsRequest => f.reviews_request(&pr, "someone").map_err(kind),
        Op::ChecksList => f.checks_list("HEAD", None).map(drop).map_err(kind),
        Op::ProtectionGet => f.protection_get("main").map(drop).map_err(kind),
        Op::IssuesGet => f.issues_get(1).map(drop).map_err(kind),
        Op::IssuesList => f.issues_list("open", 10).map(drop).map_err(kind),
        Op::IssuesComment => f.issues_comment(1, "c").map_err(kind),
        Op::IssuesAssign => f.issues_assign(1, &["someone"]).map_err(kind),
        Op::IdentityLogin => f.identity_login().map(drop).map_err(kind),
        Op::OrgMember => f.org_member("org", "someone").map(drop).map_err(kind),
        Op::SigningKeys => f.signing_keys("someone").map(drop).map_err(kind),
        Op::EventsPoll => return None,
    })
}

/// The operations whose answer contradicts the declaration.
fn contradictions(f: &dyn Forge) -> Vec<String> {
    let mut bad = Vec::new();
    for &op in Op::ALL {
        let declared = f.support(op);
        let Some(got) = call(f, op) else {
            assert!(
                matches!(declared, Support::Unavailable(_)),
                "{} {}: no method answers it, so it must be declared unavailable",
                f.kind(),
                op.as_str()
            );
            continue;
        };
        if !matches!(declared, Support::Unavailable(_)) && got == Err(ErrorKind::Unsupported) {
            bad.push(format!(
                "{} {}: declared {declared:?}, answered unsupported",
                f.kind(),
                op.as_str()
            ));
        }
    }
    bad
}

fn git_repo(dir: &Path) {
    let o = Command::new("git")
        .args(["init", "-q", "-b", "main"])
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .expect("git init");
    assert!(o.status.success());
}

#[test]
fn plain_git_declares_what_it_answers() {
    let t = tempfile::tempdir().unwrap();
    git_repo(t.path());
    let f = PlainGit::new(t.path(), "origin", "main");
    assert_eq!(contradictions(&f), Vec::<String>::new());
}

#[test]
fn forgejo_and_gitea_declare_what_they_answer() {
    for kind in [Kind::Forgejo, Kind::Gitea] {
        let f = Forgejo::new(
            kind,
            "https://forge.invalid",
            "owner/name",
            Some("token".into()),
            "FOREMAIN_FORGE_TOKEN",
            Box::new(Refused),
        );
        assert_eq!(contradictions(&f), Vec::<String>::new());
    }
}

const CHILD: &str = "FOREMAIN_TEST_SUPPORT_CHILD";

#[test]
fn github_declares_what_it_answers() {
    if std::env::var_os(CHILD).is_some() {
        let t = tempfile::tempdir().unwrap();
        let f = GitHub::new("owner/name", t.path());
        assert_eq!(contradictions(&f), Vec::<String>::new());
        return;
    }
    let empty = tempfile::tempdir().unwrap();
    let o = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "github_declares_what_it_answers", "--nocapture"])
        .env(CHILD, "1")
        .env("PATH", empty.path())
        .output()
        .unwrap();
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(
        o.status.success(),
        "{out}{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(out.contains("1 passed"), "the child ran no test: {out}");
}
