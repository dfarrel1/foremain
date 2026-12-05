//! GitHub through the person's own `gh` login (design 21.3). foremAIn never
//! holds a GitHub token: `gh` does, and the person's `gh auth` decides what
//! it may see.

use std::path::{Path, PathBuf};
use std::time::Duration;

use foremain_git::Outcome;
use serde_json::Value;

use crate::{
    Check, CheckState, Created, ErrorKind, Forge, ForgeError, Issue, Kind, MergedProof, NewPr, Op,
    Pr, PrQuery, PrState, Protection, Result, Review, ReviewState, Source, StateFilter, Support,
    mark_required,
};

const ISSUE_FIELDS: &str = "number,title,state,labels,assignees,updatedAt,url";

const PR_FIELDS: &str =
    "number,title,state,headRefName,headRefOid,baseRefName,url,author,mergeable,mergeCommit";

/// A GitHub repository, asked through `gh`.
#[derive(Debug, Clone)]
pub struct GitHub {
    slug: String,
    dir: PathBuf,
    timeout: Duration,
}

impl GitHub {
    /// `slug` is `owner/name`, or `host/owner/name` for GitHub Enterprise;
    /// `gh` runs in `dir`.
    pub fn new(slug: &str, dir: &Path) -> Self {
        Self {
            slug: slug.to_owned(),
            dir: dir.to_path_buf(),
            timeout: net_timeout(),
        }
    }

    /// Run `gh args`; standard output on success.
    pub fn gh(&self, args: &[&str]) -> Result<String> {
        let what = || {
            format!(
                "gh {}",
                args.iter().take(3).copied().collect::<Vec<_>>().join(" ")
            )
        };
        match foremain_git::run("gh", args, Some(&self.dir), self.timeout) {
            Outcome::Success(o) => Ok(o.stdout),
            Outcome::NotFound => Err(ForgeError::new(
                ErrorKind::NotInstalled,
                "gh not found on PATH",
                "GitHub is asked through the GitHub CLI",
                "install the GitHub CLI and run gh auth login",
            )),
            Outcome::Failed(o) => {
                let err = o.stderr.trim();
                let first = err.lines().next().unwrap_or(err).to_owned();
                let low = err.to_ascii_lowercase();
                let kind = if low.contains("http 404")
                    || low.contains("not found")
                    || low.contains("could not resolve")
                {
                    ErrorKind::NotFound
                } else if low.contains("http 401")
                    || low.contains("http 403")
                    || low.contains("auth login")
                    || low.contains("authentication")
                {
                    ErrorKind::Auth
                } else {
                    ErrorKind::Failed
                };
                Err(ForgeError::new(
                    kind,
                    format!("{} failed", what()),
                    if first.is_empty() {
                        format!("exit status {:?}", o.code)
                    } else {
                        first
                    },
                    "run gh auth status and fix what it reports, then re-run",
                ))
            }
            Outcome::TimedOut(d) => Err(ForgeError::new(
                ErrorKind::Failed,
                format!("{} timed out after {}s", what(), d.as_secs()),
                "GitHub did not answer in time",
                "re-run; FOREMAIN_NET_TIMEOUT sets the limit in seconds",
            )),
            Outcome::Error(e) => Err(ForgeError::new(
                ErrorKind::Failed,
                format!("{} could not run", what()),
                e.to_string(),
                "check that gh is executable",
            )),
        }
    }

    fn json(&self, args: &[&str]) -> Result<Value> {
        let out = self.gh(args)?;
        serde_json::from_str(&out).map_err(|e| {
            ForgeError::new(
                ErrorKind::Failed,
                "gh printed something that is not JSON",
                e.to_string(),
                "run the gh command by hand and check its output",
            )
        })
    }

    fn list(&self, args: &[&str]) -> Result<Vec<Value>> {
        match self.json(args)? {
            Value::Array(a) => Ok(a),
            _ => Err(ForgeError::new(
                ErrorKind::Failed,
                "gh printed something that is not a JSON list",
                "a list was expected",
                "run the gh command by hand and check its output",
            )),
        }
    }
}

/// `FOREMAIN_NET_TIMEOUT` seconds, default 60.
pub fn net_timeout() -> Duration {
    Duration::from_secs(
        std::env::var("FOREMAIN_NET_TIMEOUT")
            .ok()
            .and_then(|v| v.parse().ok())
            .filter(|s| *s > 0)
            .unwrap_or(60),
    )
}

fn pr_from(v: &Value) -> Pr {
    let s = |x: &Value| x.as_str().filter(|s| !s.is_empty()).map(str::to_owned);
    Pr {
        number: v["number"].as_u64().unwrap_or(0),
        title: v["title"].as_str().unwrap_or_default().to_owned(),
        state: match v["state"].as_str() {
            Some("MERGED") => PrState::Merged,
            Some("CLOSED") => PrState::Closed,
            _ => PrState::Open,
        },
        head: v["headRefName"].as_str().unwrap_or_default().to_owned(),
        head_sha: s(&v["headRefOid"]),
        base: v["baseRefName"].as_str().unwrap_or_default().to_owned(),
        url: s(&v["url"]),
        author: s(&v["author"]["login"]),
        mergeable: match v["mergeable"].as_str() {
            Some("MERGEABLE") => Some(true),
            Some("CONFLICTING") => Some(false),
            _ => None,
        },
        merge_commit: s(&v["mergeCommit"]["oid"]),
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
        state: v["state"].as_str().unwrap_or_default().to_ascii_lowercase(),
        labels: names(&v["labels"], "name"),
        assignees: names(&v["assignees"], "login"),
        updated_at: s(&v["updatedAt"]),
        url: s(&v["url"]),
    }
}

/// The comma-separated logins to add and to remove so the assignees become
/// exactly `want` (GitHub edits assignees by difference).
fn assignee_changes(current: &[String], want: &[&str]) -> (String, String) {
    let add: Vec<&str> = want
        .iter()
        .copied()
        .filter(|w| !current.iter().any(|c| c.eq_ignore_ascii_case(w)))
        .collect();
    let remove: Vec<&str> = current
        .iter()
        .map(String::as_str)
        .filter(|c| !want.iter().any(|w| w.eq_ignore_ascii_case(c)))
        .collect();
    (add.join(","), remove.join(","))
}

/// `owner/name` without a host, for `gh api repos/...` paths.
fn api_repo(slug: &str) -> (Option<&str>, &str) {
    let parts: Vec<&str> = slug.splitn(3, '/').collect();
    if parts.len() == 3 {
        (Some(parts[0]), &slug[parts[0].len() + 1..])
    } else {
        (None, slug)
    }
}

impl GitHub {
    fn api(&self, path: &str) -> Result<Value> {
        let (host, _) = api_repo(&self.slug);
        let mut args = vec!["api"];
        if let Some(h) = host {
            args.extend(["--hostname", h]);
        }
        args.push(path);
        self.json(&args)
    }

    fn repo_api(&self) -> &str {
        api_repo(&self.slug).1
    }
}

impl Forge for GitHub {
    fn kind(&self) -> Kind {
        Kind::GitHub
    }

    fn target(&self) -> String {
        self.slug.clone()
    }

    fn support(&self, op: Op) -> Support {
        match op {
            Op::EventsPoll => {
                Support::Unavailable("designed, not built (polling; webhook receiver opt-in)")
            }
            _ => Support::Full,
        }
    }

    fn pr_create(&self, new: &NewPr) -> Result<Created> {
        let out = self.gh(&[
            "pr", "create", "--repo", &self.slug, "--head", &new.head, "--base", &new.base,
            "--title", &new.title, "--body", &new.body,
        ])?;
        // gh prints the new pull request's URL; its last segment is the number.
        let number = out
            .lines()
            .rev()
            .find_map(|l| l.trim().rsplit('/').next()?.parse::<u64>().ok())
            .ok_or_else(|| {
                ForgeError::new(
                    ErrorKind::Failed,
                    "gh pr create did not print a pull request URL",
                    out.trim().to_owned(),
                    format!("look for the pull request from {} on GitHub", new.head),
                )
            })?;
        Ok(Created::Pr(self.pr_get(number)?))
    }

    fn pr_list(&self, q: &PrQuery) -> Result<Vec<Pr>> {
        let state = match q.state {
            StateFilter::Open => "open",
            StateFilter::Closed => "closed",
            StateFilter::Merged => "merged",
            StateFilter::All => "all",
        };
        let limit = q.limit.to_string();
        let mut args = vec!["pr", "list", "--repo", &self.slug, "--state", state];
        if let Some(h) = &q.head {
            args.extend(["--head", h]);
        }
        if q.mine {
            args.extend(["--author", "@me"]);
        }
        args.extend(["--limit", &limit, "--json", PR_FIELDS]);
        let items = self.list(&args)?;
        Ok(items
            .iter()
            .map(pr_from)
            .map(|mut p| {
                // A list filtered to one state reports in that state even
                // when gh leaves the field out.
                match q.state {
                    StateFilter::Merged => p.state = PrState::Merged,
                    StateFilter::Closed => p.state = PrState::Closed,
                    _ => {}
                }
                p
            })
            .collect())
    }

    fn pr_get(&self, number: u64) -> Result<Pr> {
        let n = number.to_string();
        let v = self.json(&["pr", "view", &n, "--repo", &self.slug, "--json", PR_FIELDS])?;
        Ok(pr_from(&v))
    }

    fn merged_proof(&self, branch: &str, tip: Option<&str>) -> Result<Option<MergedProof>> {
        let prs = self.pr_list(&PrQuery::new(StateFilter::Merged).head(branch))?;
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
        let n = pr.number.to_string();
        let v = self.json(&["pr", "view", &n, "--repo", &self.slug, "--json", "reviews"])?;
        Ok(v["reviews"].as_array().map_or_default(|a| {
            a.iter()
                .filter_map(|r| {
                    Some(Review {
                        author: r["author"]["login"].as_str().unwrap_or_default().to_owned(),
                        state: ReviewState::parse(r["state"].as_str()?)?,
                        commit: r["commit"]["oid"].as_str().map(str::to_owned),
                        source: Source::Forge,
                    })
                })
                .collect()
        }))
    }

    fn pr_automerge(&self, pr: &Pr, method: Option<&str>) -> Result<()> {
        let n = pr.number.to_string();
        let flag = method.map(|m| format!("--{m}"));
        let mut args = vec!["pr", "merge", &n, "--repo", &self.slug, "--auto"];
        args.extend(flag.as_deref());
        self.gh(&args)?;
        Ok(())
    }

    fn reviews_request(&self, pr: &Pr, reviewer: &str) -> Result<()> {
        let n = pr.number.to_string();
        self.gh(&[
            "pr",
            "edit",
            &n,
            "--repo",
            &self.slug,
            "--add-reviewer",
            reviewer,
        ])?;
        Ok(())
    }

    fn checks_list(&self, commit: &str, base: Option<&str>) -> Result<Vec<Check>> {
        let repo = self.repo_api().to_owned();
        let runs = self.api(&format!(
            "repos/{repo}/commits/{commit}/check-runs?per_page=100"
        ))?;
        let mut checks: Vec<Check> = runs["check_runs"].as_array().map_or_default(|a| {
            a.iter()
                .filter_map(|r| {
                    let word = match r["status"].as_str() {
                        Some("completed") => r["conclusion"].as_str().unwrap_or("error"),
                        Some(s) => s,
                        None => "error",
                    };
                    Some(Check {
                        name: r["name"].as_str()?.to_owned(),
                        state: CheckState::parse(word).unwrap_or(CheckState::Error),
                        required: false,
                        source: Source::Forge,
                    })
                })
                .collect()
        });
        let status = self.api(&format!("repos/{repo}/commits/{commit}/status"))?;
        if let Some(a) = status["statuses"].as_array() {
            for s in a {
                let Some(name) = s["context"].as_str() else {
                    continue;
                };
                if checks.iter().any(|c| c.name == name) {
                    continue;
                }
                checks.push(Check {
                    name: name.to_owned(),
                    state: s["state"]
                        .as_str()
                        .and_then(CheckState::parse)
                        .unwrap_or(CheckState::Error),
                    required: false,
                    source: Source::Forge,
                });
            }
        }
        let required = match base {
            Some(b) => self.protection_get(b)?.required_checks,
            None => Vec::new(),
        };
        Ok(mark_required(checks, &required))
    }

    fn protection_get(&self, branch: &str) -> Result<Protection> {
        let repo = self.repo_api().to_owned();
        let mut p = Protection {
            branch: branch.to_owned(),
            ..Protection::default()
        };
        // Rulesets: readable by anyone who can read the repository.
        let rules = self.api(&format!("repos/{repo}/rules/branches/{branch}"))?;
        for r in rules.as_array().into_iter().flatten() {
            p.protected = true;
            match r["type"].as_str() {
                Some("required_status_checks") => {
                    for c in r["parameters"]["required_status_checks"]
                        .as_array()
                        .into_iter()
                        .flatten()
                    {
                        if let Some(n) = c["context"].as_str()
                            && !p.required_checks.iter().any(|x| x == n)
                        {
                            p.required_checks.push(n.to_owned());
                        }
                    }
                }
                Some("pull_request") => {
                    let n = r["parameters"]["required_approving_review_count"]
                        .as_u64()
                        .unwrap_or(0);
                    p.required_approvals = p
                        .required_approvals
                        .max(u32::try_from(n).unwrap_or(u32::MAX));
                }
                Some("required_signatures") => p.require_signed = true,
                _ => {}
            }
        }
        // Classic protection: needs admin to read; a refusal leaves what
        // the rulesets said, a 404 means the branch has none.
        match self.api(&format!("repos/{repo}/branches/{branch}/protection")) {
            Ok(c) => {
                p.protected = true;
                let rs = &c["required_status_checks"];
                let mut names: Vec<String> = rs["contexts"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect();
                names.extend(
                    rs["checks"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|v| v["context"].as_str().map(str::to_owned)),
                );
                for n in names {
                    if !p.required_checks.contains(&n) {
                        p.required_checks.push(n);
                    }
                }
                let n = c["required_pull_request_reviews"]["required_approving_review_count"]
                    .as_u64()
                    .unwrap_or(0);
                p.required_approvals = p
                    .required_approvals
                    .max(u32::try_from(n).unwrap_or(u32::MAX));
                if c["required_signatures"]["enabled"].as_bool() == Some(true) {
                    p.require_signed = true;
                }
                if let Some(users) = c["restrictions"]["users"].as_array() {
                    let mut who: Vec<String> = users
                        .iter()
                        .filter_map(|u| u["login"].as_str().map(str::to_owned))
                        .collect();
                    who.extend(
                        c["restrictions"]["teams"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(|t| t["slug"].as_str().map(|s| format!("team:{s}"))),
                    );
                    p.push_allowed = Some(who);
                }
            }
            Err(e) if matches!(e.kind, ErrorKind::NotFound | ErrorKind::Auth) => {}
            Err(e) => return Err(e),
        }
        Ok(p)
    }

    fn issues_get(&self, number: u64) -> Result<Issue> {
        let n = number.to_string();
        let v = self.json(&[
            "issue",
            "view",
            &n,
            "--repo",
            &self.slug,
            "--json",
            ISSUE_FIELDS,
        ])?;
        Ok(issue_from(&v))
    }

    fn issues_list(&self, state: &str, limit: u32) -> Result<Vec<Issue>> {
        let l = limit.to_string();
        let items = self.list(&[
            "issue",
            "list",
            "--repo",
            &self.slug,
            "--state",
            state,
            "--limit",
            &l,
            "--json",
            ISSUE_FIELDS,
        ])?;
        Ok(items.iter().map(issue_from).collect())
    }

    fn issues_comment(&self, number: u64, body: &str) -> Result<()> {
        let n = number.to_string();
        self.gh(&["issue", "comment", &n, "--repo", &self.slug, "--body", body])?;
        Ok(())
    }

    fn issues_assign(&self, number: u64, logins: &[&str]) -> Result<()> {
        let n = number.to_string();
        let current = self.issues_get(number)?.assignees;
        let (add, remove) = assignee_changes(&current, logins);
        let mut args = vec!["issue", "edit", &n, "--repo", &self.slug];
        if !add.is_empty() {
            args.extend(["--add-assignee", &add]);
        }
        if !remove.is_empty() {
            args.extend(["--remove-assignee", &remove]);
        }
        if args.len() > 5 {
            self.gh(&args)?;
        }
        Ok(())
    }

    fn org_member(&self, org: &str, login: &str) -> Result<bool> {
        // The membership endpoint answers for a hidden member too, and a
        // token not authorized for the organization's SAML single sign-on
        // is refused (403), which is an error, never a "no".
        match self.api(&format!("orgs/{org}/memberships/{login}")) {
            Ok(v) => Ok(v["state"].as_str() == Some("active")),
            Err(e) if e.kind == ErrorKind::NotFound => Ok(false),
            Err(mut e) => {
                if e.kind == ErrorKind::Auth {
                    e.fix = format!(
                        "give gh a token with read:org that is authorized for {org}'s single sign-on: gh auth refresh -s read:org, then authorize it for {org} on GitHub"
                    );
                }
                Err(e)
            }
        }
    }

    fn signing_keys(&self, login: &str) -> Result<Vec<String>> {
        // GitHub keeps signing keys apart from authentication keys; only
        // the signing ones are read.
        let v = self.api(&format!("users/{login}/ssh_signing_keys"))?;
        Ok(v.as_array().map_or_default(|a| {
            a.iter()
                .filter_map(|k| k["key"].as_str().and_then(crate::ssh_key_without_comment))
                .collect()
        }))
    }

    fn identity_login(&self) -> Result<String> {
        let v = self.api("user")?;
        v["login"].as_str().map(str::to_owned).ok_or_else(|| {
            ForgeError::new(
                ErrorKind::Failed,
                "gh api user: no login in the answer",
                "gh did not say who is signed in",
                "run gh auth status",
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pr_fields_parse() {
        let v: Value = serde_json::from_str(
            r#"{"number":4,"title":"t","state":"MERGED","headRefName":"b","headRefOid":"abc","baseRefName":"main","url":"u","author":{"login":"a"},"mergeable":"CONFLICTING","mergeCommit":{"oid":"m"}}"#,
        )
        .unwrap();
        let p = pr_from(&v);
        assert_eq!(p.state, PrState::Merged);
        assert_eq!(p.mergeable, Some(false));
        assert_eq!(p.merge_commit.as_deref(), Some("m"));
        let sparse = pr_from(&serde_json::json!({"number": 1, "headRefName": "x"}));
        assert_eq!((sparse.state, sparse.head_sha), (PrState::Open, None));
    }

    #[test]
    fn assignees_change_by_difference() {
        let cur = vec!["a".to_owned(), "B".to_owned()];
        assert_eq!(assignee_changes(&cur, &["b"]), (String::new(), "a".into()));
        assert_eq!(assignee_changes(&cur, &["c"]), ("c".into(), "a,B".into()));
        assert_eq!(assignee_changes(&cur, &[]), (String::new(), "a,B".into()));
        assert_eq!(assignee_changes(&[], &["c"]), ("c".into(), String::new()));
    }

    #[test]
    fn issue_fields_parse() {
        let v: Value = serde_json::from_str(
            r#"{"number":4,"title":"t","state":"OPEN","labels":[{"name":"bug"}],"assignees":[{"login":"login-a"}],"updatedAt":"2026-12-04T14:48:54Z","url":"https://github.com/o/r/issues/4"}"#,
        )
        .unwrap();
        let i = issue_from(&v);
        assert_eq!((i.number, i.state.as_str()), (4, "open"));
        assert_eq!(i.assignees, ["login-a"]);
        assert_eq!(i.updated_at.as_deref(), Some("2026-12-04T14:48:54Z"));
    }

    #[test]
    fn enterprise_slug_splits_host() {
        assert_eq!(api_repo("o/r"), (None, "o/r"));
        assert_eq!(
            api_repo("ghe.example.com/o/r"),
            (Some("ghe.example.com"), "o/r")
        );
    }
}
