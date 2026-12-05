//! Forgejo and Gitea through REST API v1 (design 21.3): the reference for
//! self-hosted, private git. The token arrives in an environment variable
//! (`forge.token_env`, default `FOREMAIN_FORGE_TOKEN`), where the person's
//! `secrets` provider places it for one command (design 14.3); it is never
//! read from a file, printed or passed on.

use serde_json::{Value, json};

use crate::http::{Http, Method, Request};
use crate::{
    Check, CheckState, Created, ErrorKind, Forge, ForgeError, Issue, Kind, MergedProof, NewPr, Op,
    Pr, PrQuery, PrState, Protection, Result, Review, ReviewState, Source, StateFilter, Support,
    mark_required,
};

/// The environment variable a token is read from when the marker names none.
pub const DEFAULT_TOKEN_ENV: &str = "FOREMAIN_FORGE_TOKEN";

/// Most pages walked for one list (50 items each).
const MAX_PAGES: u32 = 40;
const PAGE: u32 = 50;

/// A Forgejo or Gitea repository.
#[derive(Debug)]
pub struct Forgejo {
    kind: Kind,
    base: String,
    owner: String,
    name: String,
    token: Option<String>,
    token_env: String,
    http: Box<dyn Http>,
}

impl Forgejo {
    /// `base` is the web address (`https://forge.example.com`); `repo` is
    /// `owner/name`; `token_env` names where the token came from, for
    /// messages.
    pub fn new(
        kind: Kind,
        base: &str,
        repo: &str,
        token: Option<String>,
        token_env: &str,
        http: Box<dyn Http>,
    ) -> Self {
        let (owner, name) = repo.split_once('/').unwrap_or((repo, ""));
        Self {
            kind,
            base: base.trim_end_matches('/').to_owned(),
            owner: owner.to_owned(),
            name: name.to_owned(),
            token,
            token_env: token_env.to_owned(),
            http,
        }
    }

    /// The API root, `<base>/api/v1`.
    pub fn api(&self) -> String {
        format!("{}/api/v1", self.base)
    }

    fn repo_path(&self) -> String {
        format!("/repos/{}/{}", enc(&self.owner), enc(&self.name))
    }

    /// Send a request to `path` under the API root and return the JSON.
    /// 404 is [`ErrorKind::NotFound`], 401/403 [`ErrorKind::Auth`].
    pub fn call(&self, method: Method, path: &str, body: Option<&Value>) -> Result<Value> {
        let req = Request {
            method,
            url: format!("{}{path}", self.api()),
            auth: self.token.as_ref().map(|t| format!("token {t}")),
            body: body.map(Value::to_string),
        };
        let what = format!("{} {} on {}", method.as_str(), path, self.base);
        let resp = self.http.send(&req).map_err(|e| {
            ForgeError::new(
                ErrorKind::Failed,
                format!("{what}: no answer"),
                e,
                format!(
                    "check that {} is reachable from here, then re-run",
                    self.base
                ),
            )
        })?;
        let detail = || {
            serde_json::from_str::<Value>(&resp.body)
                .ok()
                .and_then(|v| v["message"].as_str().map(str::to_owned))
                .unwrap_or_else(|| resp.body.chars().take(200).collect())
        };
        match resp.status {
            200..=299 => {
                if resp.body.trim().is_empty() {
                    Ok(Value::Null)
                } else {
                    serde_json::from_str(&resp.body).map_err(|e| {
                        ForgeError::new(
                            ErrorKind::Failed,
                            format!("{what}: the answer is not JSON"),
                            e.to_string(),
                            format!("check that {} is a {} server", self.base, self.kind),
                        )
                    })
                }
            }
            401 | 403 => Err(ForgeError::new(
                ErrorKind::Auth,
                format!("{what}: refused ({})", resp.status),
                if self.token.is_some() {
                    detail()
                } else {
                    format!("no token: {} is not set", self.token_env)
                },
                format!(
                    "create a token on {} with repository scope and have your secrets provider set {} for this command",
                    self.base, self.token_env
                ),
            )),
            404 => Err(ForgeError::new(
                ErrorKind::NotFound,
                format!("{what}: not found"),
                detail(),
                format!(
                    "check forge.url and forge.repo in .foremain.yaml (now {} and {}/{})",
                    self.base, self.owner, self.name
                ),
            )),
            s => Err(ForgeError::new(
                ErrorKind::Failed,
                format!("{what}: status {s}"),
                detail(),
                "re-run; if it repeats, check the forge's logs",
            )),
        }
    }

    fn pages(&self, path: &str, limit: u32) -> Result<Vec<Value>> {
        let mut out = Vec::new();
        let sep = if path.contains('?') { '&' } else { '?' };
        for page in 1..=MAX_PAGES {
            let v = self.call(
                Method::Get,
                &format!("{path}{sep}page={page}&limit={PAGE}"),
                None,
            )?;
            let Value::Array(items) = v else {
                return Err(ForgeError::new(
                    ErrorKind::Failed,
                    format!("GET {path}: the answer is not a list"),
                    "a list endpoint answered with something else",
                    format!("check that {} is a {} server", self.base, self.kind),
                ));
            };
            let n = items.len();
            out.extend(items);
            if n < PAGE as usize || out.len() >= limit as usize {
                break;
            }
        }
        out.truncate(limit as usize);
        Ok(out)
    }

    fn login(&self) -> Result<String> {
        let v = self.call(Method::Get, "/user", None)?;
        v["login"].as_str().map(str::to_owned).ok_or_else(|| {
            ForgeError::new(
                ErrorKind::Failed,
                "GET /user: no login in the answer",
                "the forge did not say who the token belongs to",
                format!("check the token in {}", self.token_env),
            )
        })
    }
}

fn enc(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn pr_from(v: &Value) -> Pr {
    let merged = v["merged"].as_bool().unwrap_or(false);
    let state = match (v["state"].as_str(), merged) {
        (_, true) => PrState::Merged,
        (Some("open"), _) => PrState::Open,
        _ => PrState::Closed,
    };
    let s = |x: &Value| x.as_str().filter(|s| !s.is_empty()).map(str::to_owned);
    Pr {
        number: v["number"].as_u64().unwrap_or(0),
        title: v["title"].as_str().unwrap_or_default().to_owned(),
        state,
        head: v["head"]["ref"].as_str().unwrap_or_default().to_owned(),
        head_sha: s(&v["head"]["sha"]),
        base: v["base"]["ref"].as_str().unwrap_or_default().to_owned(),
        url: s(&v["html_url"]),
        author: s(&v["user"]["login"]),
        mergeable: v["mergeable"].as_bool(),
        merge_commit: s(&v["merge_commit_sha"]),
    }
}

fn issue_from(v: &Value) -> Issue {
    let names = |x: &Value, k: &str| -> Vec<String> {
        x.as_array().map_or_default(|a| {
            a.iter()
                .filter_map(|l| l[k].as_str().map(str::to_owned))
                .collect()
        })
    };
    let s = |x: &Value| x.as_str().filter(|s| !s.is_empty()).map(str::to_owned);
    Issue {
        number: v["number"].as_u64().unwrap_or(0),
        title: v["title"].as_str().unwrap_or_default().to_owned(),
        state: v["state"].as_str().unwrap_or_default().to_owned(),
        labels: names(&v["labels"], "name"),
        assignees: names(&v["assignees"], "login"),
        updated_at: s(&v["updated_at"]),
        url: s(&v["html_url"]),
    }
}

impl Forge for Forgejo {
    fn kind(&self) -> Kind {
        self.kind
    }

    fn target(&self) -> String {
        format!("{}/{} on {}", self.owner, self.name, self.base)
    }

    fn support(&self, op: Op) -> Support {
        match op {
            Op::EventsPoll => {
                Support::Unavailable("designed, not built (polling; webhook receiver opt-in)")
            }
            Op::PrAutomerge => {
                Support::Unavailable("designed, not built (merge_when_checks_succeed)")
            }
            _ => Support::Full,
        }
    }

    fn pr_create(&self, new: &NewPr) -> Result<Created> {
        let v = self.call(
            Method::Post,
            &format!("{}/pulls", self.repo_path()),
            Some(&json!({
                "head": new.head,
                "base": new.base,
                "title": new.title,
                "body": new.body,
            })),
        )?;
        Ok(Created::Pr(pr_from(&v)))
    }

    fn pr_list(&self, q: &PrQuery) -> Result<Vec<Pr>> {
        let state = match q.state {
            StateFilter::Open => "open",
            StateFilter::Closed | StateFilter::Merged => "closed",
            StateFilter::All => "all",
        };
        let me = if q.mine { Some(self.login()?) } else { None };
        // The list endpoint does not filter by head branch, so filtering
        // happens here; the page walk is bounded.
        let walk = if q.head.is_some() || q.mine || q.state == StateFilter::Merged {
            MAX_PAGES * PAGE
        } else {
            q.limit
        };
        let items = self.pages(
            &format!("{}/pulls?state={state}&sort=recentupdate", self.repo_path()),
            walk,
        )?;
        let mut out: Vec<Pr> = items
            .iter()
            .map(pr_from)
            .filter(|p| q.state.admits(p.state))
            .filter(|p| q.head.as_ref().is_none_or(|h| &p.head == h))
            .filter(|p| me.as_ref().is_none_or(|m| p.author.as_ref() == Some(m)))
            .collect();
        out.truncate(q.limit as usize);
        Ok(out)
    }

    fn pr_get(&self, number: u64) -> Result<Pr> {
        let v = self.call(
            Method::Get,
            &format!("{}/pulls/{number}", self.repo_path()),
            None,
        )?;
        Ok(pr_from(&v))
    }

    fn merged_proof(&self, branch: &str, tip: Option<&str>) -> Result<Option<MergedProof>> {
        let prs = self.pr_list(&PrQuery::new(StateFilter::Merged).head(branch).limit(1000))?;
        Ok(prs
            .into_iter()
            .find(|p| tip.is_none_or(|t| p.head_sha.as_deref() == Some(t)))
            .map(|p| MergedProof {
                number: p.number,
                merge_commit: p.merge_commit,
                head_sha: p.head_sha,
            }))
    }

    fn reviews_list(&self, pr: &Pr) -> Result<Vec<Review>> {
        let items = self.pages(
            &format!("{}/pulls/{}/reviews", self.repo_path(), pr.number),
            1000,
        )?;
        Ok(items
            .iter()
            .filter_map(|v| {
                let mut state = ReviewState::parse(v["state"].as_str()?)?;
                if v["dismissed"].as_bool() == Some(true) {
                    state = ReviewState::Dismissed;
                }
                Some(Review {
                    author: v["user"]["login"].as_str().unwrap_or_default().to_owned(),
                    state,
                    commit: v["commit_id"].as_str().map(str::to_owned),
                    source: Source::Forge,
                })
            })
            .collect())
    }

    fn pr_automerge(&self, _pr: &Pr, _method: Option<&str>) -> Result<()> {
        Err(ForgeError::unsupported(
            Kind::Forgejo,
            Op::PrAutomerge,
            "designed, not built: merge it with the forge's \"merge when checks succeed\"",
        ))
    }

    fn reviews_request(&self, pr: &Pr, reviewer: &str) -> Result<()> {
        self.call(
            Method::Post,
            &format!(
                "{}/pulls/{}/requested_reviewers",
                self.repo_path(),
                pr.number
            ),
            Some(&json!({ "reviewers": [reviewer] })),
        )?;
        Ok(())
    }

    fn checks_list(&self, commit: &str, base: Option<&str>) -> Result<Vec<Check>> {
        // The combined status holds the latest status per context.
        let v = self.call(
            Method::Get,
            &format!("{}/commits/{}/status", self.repo_path(), enc(commit)),
            None,
        )?;
        let checks: Vec<Check> = v["statuses"].as_array().map_or_default(|a| {
            a.iter()
                .filter_map(|s| {
                    Some(Check {
                        name: s["context"].as_str()?.to_owned(),
                        state: s["status"]
                            .as_str()
                            .or_else(|| s["state"].as_str())
                            .and_then(CheckState::parse)
                            .unwrap_or(CheckState::Error),
                        required: false,
                        source: Source::Forge,
                    })
                })
                .collect()
        });
        let required = match base {
            Some(b) => self.protection_get(b)?.required_checks,
            None => Vec::new(),
        };
        Ok(mark_required(checks, &required))
    }

    fn protection_get(&self, branch: &str) -> Result<Protection> {
        // Rules may be globs; the list is small, so read it all and take
        // the rule named exactly for the branch, else the first glob match.
        let rules = match self.call(
            Method::Get,
            &format!("{}/branch_protections", self.repo_path()),
            None,
        )? {
            Value::Array(a) => a,
            _ => Vec::new(),
        };
        let name = |r: &Value| {
            r["rule_name"]
                .as_str()
                .filter(|s| !s.is_empty())
                .or_else(|| r["branch_name"].as_str())
                .unwrap_or_default()
                .to_owned()
        };
        let rule = rules
            .iter()
            .find(|r| name(r) == branch)
            .or_else(|| rules.iter().find(|r| glob_match(&name(r), branch)));
        let Some(r) = rule else {
            return Ok(Protection {
                branch: branch.to_owned(),
                ..Protection::default()
            });
        };
        let list = |v: &Value| -> Vec<String> {
            v.as_array().map_or_default(|a| {
                a.iter()
                    .filter_map(|s| s.as_str().map(str::to_owned))
                    .collect()
            })
        };
        let push_allowed = if r["enable_push"].as_bool() == Some(false) {
            Some(Vec::new())
        } else if r["enable_push_whitelist"].as_bool() == Some(true) {
            let mut who = list(&r["push_whitelist_usernames"]);
            who.extend(
                list(&r["push_whitelist_teams"])
                    .into_iter()
                    .map(|t| format!("team:{t}")),
            );
            Some(who)
        } else {
            None
        };
        Ok(Protection {
            branch: branch.to_owned(),
            protected: true,
            required_approvals: u32::try_from(r["required_approvals"].as_u64().unwrap_or(0))
                .unwrap_or(u32::MAX),
            required_checks: if r["enable_status_check"].as_bool() == Some(true) {
                list(&r["status_check_contexts"])
            } else {
                Vec::new()
            },
            require_signed: r["require_signed_commits"].as_bool().unwrap_or(false),
            push_allowed,
        })
    }

    fn issues_get(&self, number: u64) -> Result<Issue> {
        let v = self.call(
            Method::Get,
            &format!("{}/issues/{number}", self.repo_path()),
            None,
        )?;
        Ok(issue_from(&v))
    }

    fn issues_list(&self, state: &str, limit: u32) -> Result<Vec<Issue>> {
        let items = self.pages(
            &format!(
                "{}/issues?type=issues&state={}",
                self.repo_path(),
                enc(state)
            ),
            limit,
        )?;
        Ok(items.iter().map(issue_from).collect())
    }

    fn issues_comment(&self, number: u64, body: &str) -> Result<()> {
        self.call(
            Method::Post,
            &format!("{}/issues/{number}/comments", self.repo_path()),
            Some(&json!({ "body": body })),
        )?;
        Ok(())
    }

    fn issues_assign(&self, number: u64, logins: &[&str]) -> Result<()> {
        // The list replaces every assignee; an empty list clears them.
        self.call(
            Method::Patch,
            &format!("{}/issues/{number}", self.repo_path()),
            Some(&json!({ "assignees": logins })),
        )?;
        Ok(())
    }

    fn org_member(&self, org: &str, login: &str) -> Result<bool> {
        // 204 for a member, 404 for anyone else; the token must belong to a
        // member of the organization to be told.
        match self.call(
            Method::Get,
            &format!("/orgs/{}/members/{}", enc(org), enc(login)),
            None,
        ) {
            Ok(_) => Ok(true),
            Err(e) if e.kind == ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }

    fn signing_keys(&self, login: &str) -> Result<Vec<String>> {
        // Forgejo and Gitea verify commits against a user's SSH keys; they
        // keep no separate list of signing keys.
        let v = self.call(Method::Get, &format!("/users/{}/keys", enc(login)), None)?;
        Ok(v.as_array().map_or_default(|a| {
            a.iter()
                .filter_map(|k| k["key"].as_str().and_then(crate::ssh_key_without_comment))
                .collect()
        }))
    }

    fn identity_login(&self) -> Result<String> {
        if self.token.is_none() {
            return Err(ForgeError::new(
                ErrorKind::Auth,
                "no forge login",
                format!("{} is not set", self.token_env),
                format!(
                    "have your secrets provider set {} to a token from {}",
                    self.token_env, self.base
                ),
            ));
        }
        self.login()
    }
}

/// `*` matches any run of characters except `/`; `**` matches anything.
/// Forgejo's protection rule names use this glob form.
pub fn glob_match(pattern: &str, s: &str) -> bool {
    fn go(p: &[u8], s: &[u8]) -> bool {
        match p {
            [] => s.is_empty(),
            [b'*', b'*', rest @ ..] => (0..=s.len()).any(|i| go(rest, &s[i..])),
            [b'*', rest @ ..] => (0..=s.len())
                .take_while(|&i| i == 0 || s[i - 1] != b'/')
                .any(|i| go(rest, &s[i..])),
            [c, rest @ ..] => s.first() == Some(c) && go(rest, &s[1..]),
        }
    }
    pattern.contains('*') && go(pattern.as_bytes(), s.as_bytes())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::VecDeque;

    use super::*;
    use crate::http::Response;

    /// Answers queued in order; records every request.
    #[derive(Debug, Default)]
    struct Fake {
        answers: RefCell<VecDeque<(u16, String)>>,
        seen: std::rc::Rc<RefCell<Vec<Request>>>,
    }

    impl Http for Fake {
        fn send(&self, req: &Request) -> std::result::Result<Response, String> {
            self.seen.borrow_mut().push(req.clone());
            let (status, body) = self
                .answers
                .borrow_mut()
                .pop_front()
                .ok_or("no answer queued")?;
            Ok(Response { status, body })
        }
    }

    type Seen = std::rc::Rc<RefCell<Vec<Request>>>;

    fn forge(answers: &[(u16, &str)], token: Option<&str>) -> (Forgejo, Seen) {
        let f = Fake::default();
        f.answers
            .borrow_mut()
            .extend(answers.iter().map(|(s, b)| (*s, (*b).to_owned())));
        let seen = f.seen.clone();
        (
            Forgejo::new(
                Kind::Forgejo,
                "http://127.0.0.1:3000/",
                "team/repo",
                token.map(str::to_owned),
                DEFAULT_TOKEN_ENV,
                Box::new(f),
            ),
            seen,
        )
    }

    #[test]
    fn org_member_reads_204_as_member_and_404_as_not() {
        let (f, seen) = forge(
            &[(204, ""), (404, r#"{"message":"not found"}"#), (403, "{}")],
            Some("t"),
        );
        assert!(f.org_member("acme", "alice").unwrap());
        assert!(!f.org_member("acme", "bob").unwrap());
        let e = f.org_member("acme", "carol").unwrap_err();
        assert_eq!(e.kind, ErrorKind::Auth);
        assert!(
            seen.borrow()[0]
                .url
                .ends_with("/api/v1/orgs/acme/members/alice")
        );
    }

    #[test]
    fn create_sends_token_and_fields() {
        let (f, seen) = forge(
            &[(
                201,
                r#"{"number":3,"title":"t","state":"open","merged":false,"head":{"ref":"feat","sha":"abc"},"base":{"ref":"main"},"html_url":"http://x/3","user":{"login":"a"},"mergeable":true}"#,
            )],
            Some("secret-token"),
        );
        let c = f
            .pr_create(&NewPr {
                head: "feat".into(),
                base: "main".into(),
                title: "t".into(),
                body: "b".into(),
            })
            .unwrap();
        let Created::Pr(pr) = c else { panic!() };
        assert_eq!(
            (pr.number, pr.state, pr.mergeable),
            (3, PrState::Open, Some(true))
        );
        let r = &seen.borrow()[0];
        assert_eq!(r.method, Method::Post);
        assert_eq!(r.url, "http://127.0.0.1:3000/api/v1/repos/team/repo/pulls");
        assert_eq!(r.auth.as_deref(), Some("token secret-token"));
        let body: Value = serde_json::from_str(r.body.as_deref().unwrap()).unwrap();
        assert_eq!(body["head"], "feat");
    }

    #[test]
    fn merged_proof_matches_branch_and_tip() {
        let list = r#"[
            {"number":5,"state":"closed","merged":true,"head":{"ref":"feat","sha":"old"},"base":{"ref":"main"},"merge_commit_sha":"m5"},
            {"number":6,"state":"closed","merged":false,"head":{"ref":"feat","sha":"tip"},"base":{"ref":"main"}},
            {"number":7,"state":"closed","merged":true,"head":{"ref":"feat","sha":"tip"},"base":{"ref":"main"},"merge_commit_sha":"m7"},
            {"number":8,"state":"closed","merged":true,"head":{"ref":"other","sha":"tip"},"base":{"ref":"main"}}
        ]"#;
        let (f, seen) = forge(&[(200, list)], None);
        let p = f.merged_proof("feat", Some("tip")).unwrap().unwrap();
        assert_eq!((p.number, p.merge_commit.as_deref()), (7, Some("m7")));
        assert!(seen.borrow()[0].url.contains("state=closed"));
        assert!(seen.borrow()[0].auth.is_none());
        let (f, _) = forge(&[(200, list)], None);
        assert_eq!(f.merged_proof("feat", None).unwrap().unwrap().number, 5);
        let (f, _) = forge(&[(200, list)], None);
        assert!(f.merged_proof("feat", Some("nope")).unwrap().is_none());
    }

    #[test]
    fn errors_are_classified_never_empty() {
        let (f, _) = forge(&[(401, r#"{"message":"bad token"}"#)], None);
        let e = f.pr_list(&PrQuery::new(StateFilter::Open)).unwrap_err();
        assert_eq!(e.kind, ErrorKind::Auth);
        assert!(e.why.contains("FOREMAIN_FORGE_TOKEN is not set"), "{e}");
        let (f, _) = forge(&[(404, r#"{"message":"repo missing"}"#)], Some("t"));
        let e = f.pr_get(1).unwrap_err();
        assert_eq!(e.kind, ErrorKind::NotFound);
        assert!(e.why.contains("repo missing"));
        let (f, _) = forge(&[], Some("t"));
        assert_eq!(f.pr_get(1).unwrap_err().kind, ErrorKind::Failed);
        let (f, _) = forge(&[(200, "not json")], Some("t"));
        assert_eq!(f.pr_get(1).unwrap_err().kind, ErrorKind::Failed);
    }

    #[test]
    fn pages_until_short() {
        let full: Vec<Value> = (1..=50)
            .map(|n| json!({"number": n, "state": "open", "head": {"ref": format!("b{n}")}, "base": {"ref": "main"}}))
            .collect();
        let full = Value::Array(full).to_string();
        let (f, seen) = forge(
            &[
                (200, &full),
                (
                    200,
                    r#"[{"number":51,"state":"open","head":{"ref":"want"},"base":{"ref":"main"}}]"#,
                ),
            ],
            None,
        );
        let prs = f
            .pr_list(&PrQuery::new(StateFilter::Open).head("want"))
            .unwrap();
        assert_eq!(prs.len(), 1);
        assert_eq!(prs[0].number, 51);
        assert_eq!(seen.borrow().len(), 2);
        assert!(seen.borrow()[1].url.contains("page=2"));
    }

    #[test]
    fn protection_and_required_checks() {
        let rules = r#"[
            {"rule_name":"release/*","enable_status_check":true,"status_check_contexts":["rel"]},
            {"rule_name":"main","branch_name":"main","required_approvals":1,"enable_status_check":true,"status_check_contexts":["ci","lint"],"require_signed_commits":true,"enable_push":true,"enable_push_whitelist":true,"push_whitelist_usernames":["lead"]}
        ]"#;
        let (f, _) = forge(&[(200, rules)], Some("t"));
        let p = f.protection_get("main").unwrap();
        assert!(p.protected && p.require_signed);
        assert_eq!(p.required_approvals, 1);
        assert_eq!(p.required_checks, ["ci", "lint"]);
        assert_eq!(p.push_allowed, Some(vec!["lead".to_owned()]));
        let (f, _) = forge(&[(200, rules)], Some("t"));
        assert_eq!(
            f.protection_get("release/1").unwrap().required_checks,
            ["rel"]
        );
        let (f, _) = forge(&[(200, rules)], Some("t"));
        assert!(!f.protection_get("dev").unwrap().protected);

        let status = r#"{"state":"pending","statuses":[{"context":"ci","status":"success"},{"context":"extra","status":"failure"}]}"#;
        let (f, seen) = forge(&[(200, status), (200, rules)], Some("t"));
        let checks = f.checks_list("abc123", Some("main")).unwrap();
        assert!(seen.borrow()[0].url.ends_with("/commits/abc123/status"));
        let lint = checks.iter().find(|c| c.name == "lint").unwrap();
        assert_eq!((lint.state, lint.required), (CheckState::Missing, true));
        assert!(!checks.iter().find(|c| c.name == "extra").unwrap().required);
        assert!(!crate::required_checks_pass(&checks));
    }

    #[test]
    fn reviews_parse_and_dismissed_wins() {
        let (f, _) = forge(
            &[(
                200,
                r#"[{"user":{"login":"b"},"state":"APPROVED","commit_id":"c1"},{"user":{"login":"c"},"state":"REQUEST_CHANGES","dismissed":true},{"user":{"login":"d"},"state":"WEIRD"}]"#,
            )],
            Some("t"),
        );
        let pr = pr_from(&json!({"number": 2, "state": "open"}));
        let r = f.reviews_list(&pr).unwrap();
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].state, ReviewState::Approved);
        assert_eq!(r[1].state, ReviewState::Dismissed);
    }

    #[test]
    fn assign_sets_exactly_the_list_and_issues_carry_holders() {
        let (f, seen) = forge(
            &[
                (201, "{}"),
                (201, "{}"),
                (
                    200,
                    r#"{"number":3,"title":"t","state":"open","assignees":[{"login":"party-a"}],"updated_at":"2026-12-04T15:48:54+01:00","html_url":"u"}"#,
                ),
            ],
            Some("tok"),
        );
        f.issues_assign(3, &["party-a"]).unwrap();
        f.issues_assign(3, &[]).unwrap();
        let i = f.issues_get(3).unwrap();
        let reqs = seen.borrow();
        assert_eq!(reqs[0].method, Method::Patch);
        assert!(
            reqs[0].url.ends_with("/repos/team/repo/issues/3"),
            "{}",
            reqs[0].url
        );
        assert_eq!(
            reqs[0].body.as_deref(),
            Some(r#"{"assignees":["party-a"]}"#)
        );
        assert_eq!(reqs[1].body.as_deref(), Some(r#"{"assignees":[]}"#));
        assert_eq!(i.assignees, ["party-a"]);
        assert_eq!(i.updated_at.as_deref(), Some("2026-12-04T15:48:54+01:00"));
    }

    #[test]
    fn globs() {
        assert!(glob_match("release/*", "release/1"));
        assert!(!glob_match("release/*", "release/1/x"));
        assert!(glob_match("release/**", "release/1/x"));
        assert!(
            !glob_match("main", "main"),
            "a plain name is matched exactly elsewhere"
        );
    }

    #[test]
    fn names_are_path_encoded() {
        assert_eq!(enc("a b/c"), "a%20b%2Fc");
    }
}
