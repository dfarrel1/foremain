//! GitHub reads for the work graph (design 43.2, 43.5): `gh` with the
//! configured read token, every answer cached in the state folder, and a
//! per-pass budget of calls.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use foremain_workgraph::ArtifactKind;
use foremain_workgraph::actual::{HeadRun, PinMove, QueueEntry, Verdict, Word, parse_verdict};
use foremain_workgraph::reconcile::Artifact;
use foremain_workgraph::{PrRef, refs_in};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::audit::share::encode;

/// One raw `gh` call: its arguments in, its standard output out. A 404 is
/// `Ok(None)`.
pub trait GhApi {
    /// Run `gh <args>`.
    fn call(&mut self, args: &[String]) -> Result<Option<String>, String>;
}

/// The real `gh`, with `GH_TOKEN` set from the configured read token when
/// there is one.
#[derive(Debug, Default)]
pub struct GhCli {
    /// The read token, from the environment variable `dag.token_env` names.
    pub token: Option<String>,
}

impl GhApi for GhCli {
    fn call(&mut self, args: &[String]) -> Result<Option<String>, String> {
        let mut cmd = Command::new("gh");
        cmd.args(args).env("GH_PROMPT_DISABLED", "1");
        if let Some(t) = &self.token {
            cmd.env("GH_TOKEN", t);
        }
        let out = cmd.output().map_err(|e| format!("gh: {e}"))?;
        if out.status.success() {
            return Ok(Some(String::from_utf8_lossy(&out.stdout).into_owned()));
        }
        let err = String::from_utf8_lossy(&out.stderr);
        if err.contains("HTTP 404")
            || err.contains("Not Found")
            || err.contains("Could not resolve to a PullRequest")
        {
            return Ok(None);
        }
        Err(format!(
            "gh {}: {}",
            args.first().map_or("", String::as_str),
            err.lines().next().unwrap_or("failed")
        ))
    }
}

/// Cached answers (`cache.json`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Cache {
    /// Key (the arguments) to entry.
    #[serde(default)]
    pub entries: BTreeMap<String, Entry>,
}

/// One cached answer.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    /// When it was read.
    pub at: i64,
    /// Kept for good: a merged pull request, an existing tag.
    #[serde(default)]
    pub forever: bool,
    /// The answer; `None` for a 404.
    pub body: Option<String>,
}

impl Cache {
    /// Read `cache.json`, empty when missing or unreadable.
    pub fn load(p: &Path) -> Cache {
        std::fs::read_to_string(p)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    /// Drop entries older than a day that are not kept for good.
    pub fn prune(&mut self, now: i64) {
        self.entries.retain(|_, e| e.forever || now - e.at < 86_400);
    }
}

/// GitHub through the cache and the budget, for one pass.
pub struct Gh<'a> {
    api: &'a mut dyn GhApi,
    /// The cache.
    pub cache: &'a mut Cache,
    now: i64,
    ttl: i64,
    budget: usize,
    /// Calls made this pass.
    pub used: usize,
    /// Repositories whose checks this pass's token cannot read, and why.
    no_checks: BTreeMap<String, String>,
}

impl std::fmt::Debug for Gh<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Gh(used {} of {})", self.used, self.budget)
    }
}

/// A pull request as the predicates and the artifact reader need it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrView {
    /// `OPEN`, `MERGED` or `CLOSED`.
    pub state: String,
    /// When merged.
    pub merged_at: Option<i64>,
    /// `APPROVED`, `CHANGES_REQUESTED`, `REVIEW_REQUIRED` or empty.
    pub review: String,
    /// Every check on the head passed or was skipped, and there is one.
    pub green: bool,
    /// Commits, comments, reviews and checks.
    pub artifacts: Vec<Artifact>,
    /// When it was opened.
    pub opened_at: Option<i64>,
    /// The head sha.
    pub head: String,
    /// The base branch.
    pub base: String,
    /// The head branch.
    pub branch: String,
    /// Each check at the head: name and result (`SUCCESS`, `FAILURE`, ...,
    /// empty while running).
    pub results: Vec<(String, String)>,
    /// Review verdicts, oldest first.
    pub verdicts: Vec<Verdict>,
    /// Why the checks at the head could not be read.
    pub checks_error: String,
    /// Against its base: `clean`, `conflicting`, `behind`, or empty when
    /// GitHub has not worked it out.
    pub base_state: String,
    /// The sha of every commit on the pull request, lowercase.
    pub commits: Vec<String>,
    /// A draft, not yet asking for review.
    pub draft: bool,
}

/// Pages of 100 changed files read of one pull request at most.
const FILE_PAGES: usize = 10;

/// The GraphQL query for a pull request's merge-queue entry.
pub const QUEUE_QUERY: &str = "query($owner:String!,$name:String!,$n:Int!){repository(owner:$owner,name:$name){pullRequest(number:$n){mergeQueueEntry{position state enqueuedAt}}}}";

/// The fields `pr` asks `gh pr view` for.
pub const PR_FIELDS: &str = "state,mergedAt,reviewDecision,statusCheckRollup,commits,comments,reviews,createdAt,headRefOid,baseRefName,headRefName,mergeable,mergeStateStatus,isDraft";

/// A commit of a branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    /// Its sha.
    pub sha: String,
    /// When it was committed (Unix seconds).
    pub at: i64,
    /// The first line of its message.
    pub subject: String,
}

/// The fields `pr_list` asks `gh pr list` for.
pub const PR_LIST_FIELDS: &str = "number,title,headRefName,state,updatedAt,url,statusCheckRollup";

/// A workflow run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunView {
    /// `completed`, `in_progress`, `queued`.
    pub status: String,
    /// `success`, `failure`, ... once completed.
    pub conclusion: String,
    /// Head commit.
    pub sha: String,
    /// Created (Unix seconds).
    pub created: i64,
    /// Updated (Unix seconds).
    pub updated: i64,
    /// Run id.
    pub id: String,
}

fn ts(v: &Value) -> Option<i64> {
    v.as_str()
        .and_then(foremain_core::time::Timestamp::parse)
        .map(|t| t.unix)
        .filter(|&t| t > 0)
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_owned()
}

fn login(v: &Value) -> String {
    v.get("author")
        .and_then(|a| a.get("login"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
}

fn one_line(t: &str, n: usize) -> String {
    let l = t.lines().next().unwrap_or("").trim();
    if l.chars().count() > n {
        format!("{}…", l.chars().take(n).collect::<String>())
    } else {
        l.to_owned()
    }
}

impl<'a> Gh<'a> {
    /// GitHub for one pass at `now`.
    pub fn new(
        api: &'a mut dyn GhApi,
        cache: &'a mut Cache,
        now: i64,
        ttl: i64,
        budget: usize,
    ) -> Gh<'a> {
        Gh {
            api,
            cache,
            now,
            ttl,
            budget,
            used: 0,
            no_checks: BTreeMap::new(),
        }
    }

    /// The answer to `gh <args>`, from the cache when fresh. `forever`
    /// decides from the answer whether it is kept for good.
    fn get(
        &mut self,
        args: &[String],
        forever: impl Fn(&str) -> bool,
    ) -> Result<Option<String>, String> {
        self.get_as(args.join(" "), self.ttl, args, forever)
    }

    /// [`Gh::get`] under its own cache key and freshness.
    fn get_as(
        &mut self,
        key: String,
        ttl: i64,
        args: &[String],
        forever: impl Fn(&str) -> bool,
    ) -> Result<Option<String>, String> {
        if let Some(e) = self.cache.entries.get(&key)
            && (e.forever || self.now - e.at < ttl)
        {
            return Ok(e.body.clone());
        }
        if self.used >= self.budget {
            return Err(format!(
                "over the GitHub budget of {} calls this pass",
                self.budget
            ));
        }
        self.used += 1;
        let body = self.api.call(args)?;
        let keep = body.as_deref().is_some_and(&forever);
        self.cache.entries.insert(
            key,
            Entry {
                at: self.now,
                forever: keep,
                body: body.clone(),
            },
        );
        Ok(body)
    }

    /// A pull request.
    pub fn pr(&mut self, pr: &PrRef) -> Result<Option<PrView>, String> {
        let args: Vec<String> = [
            "pr",
            "view",
            &pr.number.to_string(),
            "-R",
            &pr.repo,
            "--json",
            PR_FIELDS,
        ]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
        let merged = |b: &str| b.contains("\"state\":\"MERGED\"");
        let without_checks = |args: &[String]| {
            let mut a = args.to_vec();
            if let Some(f) = a.last_mut() {
                *f = PR_FIELDS.replace("statusCheckRollup,", "");
            }
            a
        };
        let (body, checks_error) = if let Some(e) = self.no_checks.get(&pr.repo).cloned() {
            (self.get(&without_checks(&args), merged)?, e)
        } else {
            match self.get(&args, merged) {
                // A token that may read the pull request but not its checks
                // fails the whole query; read the rest without them.
                Err(e) if e.contains("not accessible") && e.contains("statusCheckRollup") => {
                    let e = one_line(&e, 120);
                    self.no_checks.insert(pr.repo.clone(), e.clone());
                    (self.get(&without_checks(&args), merged)?, e)
                }
                other => (other?, String::new()),
            }
        };
        let Some(body) = body else {
            return Ok(None);
        };
        let v: Value = serde_json::from_str(&body).map_err(|e| format!("gh pr view {pr}: {e}"))?;
        let mut view = parse_pr(&v, &pr.repo);
        view.checks_error = checks_error;
        Ok(Some(view))
    }

    /// The newest pull requests of `repo` in `state` (`open`, `all`, ...),
    /// up to `limit`, as `gh pr list` gives them (`number`, `title`,
    /// `headRefName`, `state`, `updatedAt`, `url`, `statusCheckRollup`). One
    /// call, cached.
    pub fn pr_list(&mut self, repo: &str, state: &str, limit: u32) -> Result<Vec<Value>, String> {
        let args: Vec<String> = [
            "pr",
            "list",
            "-R",
            repo,
            "--state",
            state,
            "--limit",
            &limit.to_string(),
            "--json",
            PR_LIST_FIELDS,
        ]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
        let Some(body) = self.get(&args, |_| false)? else {
            return Ok(Vec::new());
        };
        match serde_json::from_str::<Value>(&body) {
            Ok(Value::Array(v)) => Ok(v),
            Ok(_) => Err(format!("gh pr list -R {repo}: not a list")),
            Err(e) => Err(format!("gh pr list -R {repo}: {e}")),
        }
    }

    /// The checks the base branch requires: its rulesets'
    /// `required_status_checks` rules, then classic branch protection as
    /// the branch reports it, which needs only read access. The union;
    /// an error only when neither source could be read.
    pub fn required_checks(&mut self, repo: &str, base: &str) -> Result<Vec<String>, String> {
        let mut out: Vec<String> = Vec::new();
        let mut errors = Vec::new();
        let rules = vec![
            "api".to_owned(),
            format!("repos/{repo}/rules/branches/{base}"),
        ];
        // Not found is an error, never "none required": GitHub answers 404
        // when the token cannot read a private repository and when the base
        // branch is gone. So is an answer that does not parse.
        let read = |got: Result<Option<String>, String>| -> Result<Value, String> {
            let body = got?.ok_or_else(|| "not found, or the token cannot read it".to_owned())?;
            serde_json::from_str(&body).map_err(|e| format!("unreadable answer: {e}"))
        };
        match read(self.get(&rules, |_| false)) {
            Ok(v) => {
                for r in v.as_array().into_iter().flatten() {
                    if s(r, "type") == "required_status_checks" {
                        for c in r
                            .pointer("/parameters/required_status_checks")
                            .and_then(Value::as_array)
                            .into_iter()
                            .flatten()
                        {
                            out.push(s(c, "context"));
                        }
                    }
                }
            }
            Err(e) => errors.push(format!("rulesets: {e}")),
        }
        let branch = vec!["api".to_owned(), format!("repos/{repo}/branches/{base}")];
        match read(self.get(&branch, |_| false)) {
            Ok(v) => {
                for c in v
                    .pointer("/protection/required_status_checks/contexts")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    out.push(c.as_str().unwrap_or("").to_owned());
                }
            }
            Err(e) => errors.push(format!("branch protection: {e}")),
        }
        if errors.len() == 2 {
            return Err(errors.join("; "));
        }
        out.retain(|c| !c.is_empty());
        out.sort();
        out.dedup();
        Ok(out)
    }

    /// CI at the last `keep` pushed heads of a branch that have a result,
    /// oldest first: its `pull_request` workflow runs grouped by head sha,
    /// with the jobs that failed. A head counts once a job failed, or once
    /// every run completed and one succeeded; a head whose runs were all
    /// cancelled or skipped says nothing and is passed over.
    ///
    /// Only this pull request's runs count, not every run on a branch of that
    /// name: a run GitHub links to pull request `number`, or, when it links
    /// none (as for a pull request from a fork), a run at one of its
    /// `commits`. A branch name reused after an earlier pull request, or
    /// two forks' `patch-1`, then never mixes their heads.
    pub fn heads(
        &mut self,
        repo: &str,
        branch: &str,
        number: u64,
        commits: &[String],
        keep: usize,
    ) -> Result<Vec<HeadRun>, String> {
        let q: String = branch
            .chars()
            .map(|c| match c {
                '#' => "%23".to_owned(),
                '&' => "%26".to_owned(),
                '+' => "%2B".to_owned(),
                ' ' => "%20".to_owned(),
                c => c.to_string(),
            })
            .collect();
        let args = vec![
            "api".to_owned(),
            format!("repos/{repo}/actions/runs?branch={q}&event=pull_request&per_page=100"),
            "--jq".to_owned(),
            "[.workflow_runs[]|{id,sha:.head_sha,at:.created_at,status,conclusion,prs:[.pull_requests[]?.number]}]".to_owned(),
        ];
        let body = self.get(&args, |_| false)?.unwrap_or_else(|| "[]".into());
        let v: Value =
            serde_json::from_str(&body).map_err(|e| format!("workflow runs {repo}: {e}"))?;
        let mut by_sha: BTreeMap<String, Vec<&Value>> = BTreeMap::new();
        let ours = |r: &Value| {
            let prs: Vec<u64> = r
                .get("prs")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_u64)
                .collect();
            if prs.is_empty() {
                let sha = s(r, "sha");
                commits.iter().any(|c| c.eq_ignore_ascii_case(&sha))
            } else {
                prs.contains(&number)
            }
        };
        for r in v.as_array().into_iter().flatten().filter(|r| ours(r)) {
            by_sha
                .entry(s(r, "sha").to_ascii_lowercase())
                .or_default()
                .push(r);
        }
        let mut groups: Vec<(i64, String, Vec<&Value>)> = by_sha
            .into_iter()
            .map(|(sha, runs)| {
                let at = runs
                    .iter()
                    .filter_map(|r| r.get("at").and_then(ts))
                    .min()
                    .unwrap_or(0);
                (at, sha, runs)
            })
            .collect();
        groups.sort_by_key(|g| std::cmp::Reverse(g.0));
        let mut out = Vec::new();
        for (at, sha, runs) in groups {
            if out.len() == keep {
                break;
            }
            let failed_runs: Vec<String> = runs
                .iter()
                .filter(|r| matches!(s(r, "conclusion").as_str(), "failure" | "timed_out"))
                .map(|r| r.get("id").map_or_default(ToString::to_string))
                .collect();
            let mut failed = Vec::new();
            for id in &failed_runs {
                let jobs = vec![
                    "api".to_owned(),
                    format!("repos/{repo}/actions/runs/{id}/jobs?per_page=100"),
                    "--jq".to_owned(),
                    "[.jobs[]|select(.conclusion==\"failure\" or .conclusion==\"timed_out\")|.name]"
                        .to_owned(),
                ];
                let body = self.get(&jobs, |_| true)?.unwrap_or_else(|| "[]".into());
                let names: Vec<String> =
                    serde_json::from_str(&body).map_err(|e| format!("jobs of run {id}: {e}"))?;
                failed.extend(names);
            }
            failed.sort();
            failed.dedup();
            let finished = runs.iter().all(|r| s(r, "status") == "completed")
                && runs.iter().any(|r| s(r, "conclusion") == "success");
            if !failed.is_empty() || finished {
                out.push(HeadRun { sha, at, failed });
            }
        }
        out.reverse();
        Ok(out)
    }

    /// A pull request's entry in its base branch's merge queue; `None` when
    /// it is not queued or the repository has no merge queue.
    pub fn queue(&mut self, pr: &PrRef) -> Result<Option<QueueEntry>, String> {
        let (owner, name) = pr.repo.split_once('/').unwrap_or((&pr.repo, ""));
        let args: Vec<String> = vec![
            "api".into(),
            "graphql".into(),
            "-f".into(),
            format!("query={QUEUE_QUERY}"),
            "-F".into(),
            format!("owner={owner}"),
            "-F".into(),
            format!("name={name}"),
            "-F".into(),
            format!("n={}", pr.number),
        ];
        let Some(body) = self.get(&args, |_| false)? else {
            return Ok(None);
        };
        let v: Value = serde_json::from_str(&body).map_err(|e| format!("merge queue {pr}: {e}"))?;
        if let Some(e) = v.get("errors").and_then(|e| e.get(0)) {
            return Err(format!("merge queue {pr}: {}", s(e, "message")));
        }
        let e = v
            .pointer("/data/repository/pullRequest/mergeQueueEntry")
            .filter(|e| !e.is_null());
        Ok(e.map(|e| QueueEntry {
            position: e.get("position").and_then(Value::as_i64).unwrap_or(0),
            state: s(e, "state"),
            at: e.get("enqueuedAt").and_then(ts).unwrap_or(0),
        }))
    }

    /// The pin files a pull request changes (names ending `.ref`), and the
    /// ref each moves to: the first added line of its diff that is a hex
    /// sha.
    pub fn pins(&mut self, repo: &str, number: u64) -> Result<Vec<PinMove>, String> {
        let args = vec![
            "api".to_owned(),
            format!("repos/{repo}/pulls/{number}/files?per_page=100"),
            "--jq".to_owned(),
            "[.[]|select(.filename|endswith(\".ref\"))|{filename,patch}]".to_owned(),
        ];
        let body = self.get(&args, |_| false)?.unwrap_or_else(|| "[]".into());
        let v: Value =
            serde_json::from_str(&body).map_err(|e| format!("files of {repo}#{number}: {e}"))?;
        Ok(v.as_array().map_or_default(|a| {
            a.iter()
                .map(|f| PinMove {
                    path: s(f, "filename"),
                    to: s(f, "patch")
                        .lines()
                        .filter(|l| l.starts_with('+') && !l.starts_with("+++"))
                        .map(|l| l[1..].trim())
                        .find(|l| l.len() >= 7 && l.bytes().all(|b| b.is_ascii_hexdigit()))
                        .unwrap_or("")
                        .to_ascii_lowercase(),
                })
                .collect()
        }))
    }

    /// The newest 100 commits of a branch, newest first.
    pub fn log(&mut self, repo: &str, branch: &str) -> Result<Vec<Commit>, String> {
        let args = vec![
            "api".to_owned(),
            format!("repos/{repo}/commits?sha={}&per_page=100", encode(branch)),
            "--jq".to_owned(),
            "[.[] | {sha, date: .commit.committer.date, message: .commit.message}]".to_owned(),
        ];
        let body = self
            .get(&args, |_| false)?
            .ok_or_else(|| "not found, or the token cannot read it".to_owned())?;
        let list: Vec<Value> =
            serde_json::from_str(&body).map_err(|e| format!("its commits: {e}"))?;
        Ok(list
            .iter()
            .filter_map(|c| {
                Some(Commit {
                    sha: s(c, "sha"),
                    at: ts(c.get("date")?)?,
                    subject: s(c, "message").lines().next().unwrap_or("").to_owned(),
                })
            })
            .collect())
    }

    /// The files a pull request changes: all of them, or an error. One call
    /// reads 100, and a pull request over [`FILE_PAGES`] pages is refused.
    pub fn files(&mut self, repo: &str, number: u64, head: &str) -> Result<Vec<String>, String> {
        let mut out = Vec::new();
        for page in 1..=FILE_PAGES {
            let args = vec![
                "api".to_owned(),
                format!("repos/{repo}/pulls/{number}/files?per_page=100&page={page}"),
                "--jq".to_owned(),
                "[.[].filename]".to_owned(),
            ];
            // The list changes only when the head does.
            let (key, ttl) = if head.is_empty() {
                (args.join(" "), self.ttl)
            } else {
                (format!("{} at {head}", args.join(" ")), 86_400)
            };
            let body = self
                .get_as(key, ttl, &args, |_| false)?
                .ok_or_else(|| "not found, or the token cannot read it".to_owned())?;
            let files: Vec<String> =
                serde_json::from_str(&body).map_err(|e| format!("its file list: {e}"))?;
            let last = files.len() < 100;
            out.extend(files);
            if last {
                return Ok(out);
            }
        }
        Err(format!("it changes {} files or more", FILE_PAGES * 100))
    }

    /// Recent runs of a workflow, newest first.
    pub fn runs(
        &mut self,
        repo: &str,
        workflow: &str,
        branch: Option<&str>,
        sha: Option<&str>,
    ) -> Result<Vec<RunView>, String> {
        let mut args: Vec<String> = [
            "run",
            "list",
            "-R",
            repo,
            "--workflow",
            workflow,
            "-L",
            "10",
        ]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
        if let Some(b) = branch {
            args.extend(["--branch".into(), b.into()]);
        }
        if let Some(c) = sha {
            args.extend(["--commit".into(), c.into()]);
        }
        args.extend([
            "--json".into(),
            "databaseId,status,conclusion,headSha,createdAt,updatedAt".into(),
        ]);
        let body = self.get(&args, |_| false)?.unwrap_or_else(|| "[]".into());
        let v: Value =
            serde_json::from_str(&body).map_err(|e| format!("gh run list {repo}: {e}"))?;
        Ok(v.as_array().map_or_default(|a| {
            a.iter()
                .map(|r| RunView {
                    status: s(r, "status"),
                    conclusion: s(r, "conclusion"),
                    sha: s(r, "headSha"),
                    created: r.get("createdAt").and_then(ts).unwrap_or(0),
                    updated: r.get("updatedAt").and_then(ts).unwrap_or(0),
                    id: r.get("databaseId").map_or_default(ToString::to_string),
                })
                .collect()
        }))
    }

    /// Opened-to-merged seconds of the last 100 merged pull requests.
    pub fn merged_pr_durations(&mut self, repo: &str) -> Result<Vec<f64>, String> {
        let args: Vec<String> = [
            "pr",
            "list",
            "--state",
            "merged",
            "--limit",
            "100",
            "--json",
            "createdAt,mergedAt",
            "-R",
            repo,
        ]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
        self.spans(&args, "createdAt", "mergedAt")
    }

    /// Created-to-updated seconds of the last 100 successful runs of a
    /// workflow.
    pub fn success_run_durations(
        &mut self,
        repo: &str,
        workflow: &str,
    ) -> Result<Vec<f64>, String> {
        let args: Vec<String> = [
            "run",
            "list",
            "-R",
            repo,
            "--workflow",
            workflow,
            "--status",
            "success",
            "--limit",
            "100",
            "--json",
            "createdAt,updatedAt",
        ]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
        self.spans(&args, "createdAt", "updatedAt")
    }

    /// Seconds from `from` to `to` of each object of a JSON array answer.
    fn spans(&mut self, args: &[String], from: &str, to: &str) -> Result<Vec<f64>, String> {
        let body = self.get(args, |_| false)?.unwrap_or_else(|| "[]".into());
        let v: Value =
            serde_json::from_str(&body).map_err(|e| format!("gh {}: {e}", args[..2].join(" ")))?;
        Ok(v.as_array().map_or_default(|a| {
            a.iter()
                .filter_map(|x| {
                    let d = x.get(to).and_then(ts)? - x.get(from).and_then(ts)?;
                    #[allow(clippy::cast_precision_loss)]
                    (d > 0).then_some(d as f64)
                })
                .collect()
        }))
    }

    /// A file's text at a ref; `None` when it does not exist.
    pub fn file(
        &mut self,
        repo: &str,
        path: &str,
        git_ref: Option<&str>,
    ) -> Result<Option<String>, String> {
        let mut url = format!("repos/{repo}/contents/{path}");
        if let Some(r) = git_ref {
            url.push_str(&format!("?ref={r}"));
        }
        let args = vec![
            "api".to_owned(),
            "-H".into(),
            "Accept: application/vnd.github.raw".into(),
            url,
        ];
        self.get(&args, |_| false)
    }

    /// Whether a tag exists.
    pub fn tag(&mut self, repo: &str, tag: &str) -> Result<bool, String> {
        let args = vec!["api".to_owned(), format!("repos/{repo}/git/ref/tags/{tag}")];
        Ok(self.get(&args, |_| true)?.is_some())
    }

    /// Recent commits on a branch (or the default branch), only those
    /// touching `path` when given, as artifacts.
    pub fn commits(
        &mut self,
        repo: &str,
        branch: Option<&str>,
        path: Option<&str>,
    ) -> Result<Vec<Artifact>, String> {
        let mut url = format!("repos/{repo}/commits?per_page=20");
        if let Some(b) = branch {
            url.push_str(&format!("&sha={}", encode(b)));
        }
        if let Some(p) = path {
            url.push_str(&format!("&path={}", encode(p)));
        }
        let body = self
            .get(&["api".to_owned(), url], |_| false)?
            .unwrap_or_else(|| "[]".into());
        let v: Value =
            serde_json::from_str(&body).map_err(|e| format!("gh api commits {repo}: {e}"))?;
        Ok(v.as_array().map_or_default(|a| {
            a.iter()
                .filter_map(|c| {
                    let commit = c.get("commit")?;
                    let at = commit
                        .get("committer")
                        .and_then(|x| x.get("date"))
                        .and_then(ts)?;
                    let msg = s(commit, "message");
                    Some(Artifact {
                        at,
                        kind: ArtifactKind::Commit,
                        by: c.get("author").map_or_default(|a| s(a, "login")),
                        what: format!(
                            "{repo}@{} {}",
                            s(c, "sha").get(..10).unwrap_or(""),
                            one_line(&msg, 60)
                        ),
                        refs: refs_in(&msg, repo),
                    })
                })
                .collect()
        }))
    }
}

/// Whether `checks[i]` was run again: a later run has its name and workflow.
/// GitHub keeps listing the old run, often as cancelled. An unfinished run
/// counts as the newest: while queued it may have no start time.
pub(crate) fn replaced(checks: &[Value], i: usize) -> bool {
    let id = |c: &Value| (s(c, "name"), s(c, "context"), s(c, "workflowName"));
    let order = |c: &Value| {
        let unfinished = s(c, "conclusion").is_empty() && s(c, "state").is_empty();
        (unfinished, c.get("startedAt").and_then(ts))
    };
    checks
        .iter()
        .enumerate()
        .any(|(j, c)| j != i && id(c) == id(&checks[i]) && (order(c), j) > (order(&checks[i]), i))
}

/// Every check at the head: whether all passed (and there is one), each
/// one's name and result, and an artifact per check that has a time. A
/// check that was run again is judged by its newest run.
fn check_results(checks: &[Value], arts: &mut Vec<Artifact>) -> (bool, Vec<(String, String)>) {
    let mut green = !checks.is_empty();
    let mut results = Vec::new();
    for (i, c) in checks.iter().enumerate() {
        let old = replaced(checks, i);
        let name = if s(c, "name").is_empty() {
            s(c, "context")
        } else {
            s(c, "name")
        };
        // CheckRun: status + conclusion; StatusContext: state.
        let result = if s(c, "conclusion").is_empty() {
            s(c, "state")
        } else {
            s(c, "conclusion")
        };
        let ok = matches!(
            result.to_ascii_uppercase().as_str(),
            "SUCCESS" | "SKIPPED" | "NEUTRAL"
        );
        if !old {
            green &= ok;
            results.push((name.clone(), result.clone()));
        }
        if let Some(at) = c
            .get("completedAt")
            .and_then(ts)
            .or_else(|| c.get("startedAt").and_then(ts))
        {
            arts.push(Artifact {
                at,
                kind: ArtifactKind::Pr,
                by: String::new(),
                what: format!(
                    "check {name} {}",
                    if result.is_empty() {
                        "running".into()
                    } else {
                        result.to_lowercase()
                    }
                ),
                refs: Vec::new(),
            });
        }
    }
    (green, results)
}

/// A GitHub review on a commit as a verdict: approved is a `PASS`, changes
/// requested a `BLOCK`.
fn review_verdict(r: &Value, at: i64) -> Option<Verdict> {
    let sha = r
        .get("commit")
        .and_then(|c| c.get("oid"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    let word = match s(r, "state").as_str() {
        "APPROVED" => Word::Pass,
        "CHANGES_REQUESTED" => Word::Block,
        _ => return None,
    };
    (sha.len() == 40).then(|| Verdict {
        by: login(r),
        word,
        sha,
        at,
    })
}

/// Parse `gh pr view --json` with [`PR_FIELDS`].
pub fn parse_pr(v: &Value, repo: &str) -> PrView {
    let mut arts = Vec::new();
    let empty = Vec::new();
    let list = |k: &str| v.get(k).and_then(Value::as_array).unwrap_or(&empty).clone();
    for c in list("commits") {
        if let Some(at) = c.get("committedDate").and_then(ts) {
            let by = c
                .get("authors")
                .and_then(Value::as_array)
                .and_then(|a| a.first())
                .map_or_default(|a| s(a, "login"));
            let head = s(&c, "messageHeadline");
            arts.push(Artifact {
                at,
                kind: ArtifactKind::Pr,
                by,
                what: format!(
                    "commit {} {}",
                    s(&c, "oid").get(..10).unwrap_or(""),
                    one_line(&head, 60)
                ),
                refs: refs_in(&format!("{head}\n{}", s(&c, "messageBody")), repo),
            });
        }
    }
    let mut verdicts = Vec::new();
    for c in list("comments") {
        if let Some(at) = c.get("createdAt").and_then(ts) {
            let body = s(&c, "body");
            if let Some((by, word, sha)) = parse_verdict(&body) {
                verdicts.push(Verdict { by, word, sha, at });
            }
            arts.push(Artifact {
                at,
                kind: ArtifactKind::Pr,
                by: login(&c),
                what: format!("comment: {}", one_line(&body, 60)),
                refs: refs_in(&body, repo),
            });
        }
    }
    for r in list("reviews") {
        if let Some(at) = r.get("submittedAt").and_then(ts) {
            verdicts.extend(review_verdict(&r, at));
            arts.push(Artifact {
                at,
                kind: ArtifactKind::Pr,
                by: login(&r),
                what: format!("review {}", s(&r, "state").to_lowercase()),
                refs: Vec::new(),
            });
        }
    }
    let (green, results) = check_results(&list("statusCheckRollup"), &mut arts);
    PrView {
        state: s(v, "state"),
        merged_at: v.get("mergedAt").and_then(ts),
        review: s(v, "reviewDecision"),
        green,
        artifacts: arts,
        opened_at: v.get("createdAt").and_then(ts),
        head: s(v, "headRefOid").to_ascii_lowercase(),
        base: s(v, "baseRefName"),
        branch: s(v, "headRefName"),
        results,
        verdicts: {
            verdicts.sort_by_key(|v| v.at);
            verdicts
        },
        checks_error: String::new(),
        base_state: match (
            s(v, "mergeable").as_str(),
            s(v, "mergeStateStatus").as_str(),
        ) {
            ("CONFLICTING", _) | (_, "DIRTY") => "conflicting",
            (_, "BEHIND") => "behind",
            ("MERGEABLE", _) => "clean",
            _ => "",
        }
        .to_owned(),
        commits: list("commits")
            .iter()
            .map(|c| s(c, "oid").to_ascii_lowercase())
            .filter(|c| !c.is_empty())
            .collect(),
        draft: v.get("isDraft").and_then(Value::as_bool) == Some(true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Default)]
    struct Canned {
        answers: BTreeMap<String, Option<String>>,
        calls: usize,
    }

    impl GhApi for Canned {
        fn call(&mut self, args: &[String]) -> Result<Option<String>, String> {
            self.calls += 1;
            self.answers
                .get(&args.join(" "))
                .cloned()
                .ok_or_else(|| format!("no canned answer for {}", args.join(" ")))
        }
    }

    const PR: &str = r#"{"state":"OPEN","mergedAt":null,"reviewDecision":"APPROVED",
      "commits":[{"oid":"abcdef1234567","committedDate":"2026-12-05T20:00:00Z","messageHeadline":"fix: the thing (acme/lib#4)","messageBody":"","authors":[{"login":"w0"}]}],
      "comments":[{"author":{"login":"rev"},"createdAt":"2026-12-05T20:10:00Z","body":"see #9"}],
      "reviews":[{"author":{"login":"rev"},"submittedAt":"2026-12-05T20:20:00Z","state":"APPROVED"}],
      "statusCheckRollup":[{"__typename":"CheckRun","name":"test","status":"COMPLETED","conclusion":"SUCCESS","startedAt":"2026-12-05T20:01:00Z","completedAt":"2026-12-05T20:05:00Z"},
                           {"__typename":"StatusContext","context":"dco","state":"SUCCESS","startedAt":"2026-12-05T20:01:00Z"}]}"#;

    fn key(pr: &str) -> String {
        format!("pr view {pr} -R acme/app --json {PR_FIELDS}")
    }

    #[test]
    fn a_pr_parses_into_state_green_and_artifacts_with_refs() {
        let v: Value = serde_json::from_str(PR).unwrap();
        let p = parse_pr(&v, "acme/app");
        assert_eq!(
            (p.state.as_str(), p.review.as_str(), p.green),
            ("OPEN", "APPROVED", true)
        );
        assert_eq!(p.artifacts.len(), 5);
        assert_eq!(p.artifacts[0].by, "w0");
        assert_eq!(p.artifacts[0].refs, ["acme/lib#4"]);
        assert_eq!(p.artifacts[1].refs, ["acme/app#9"]);
    }

    #[test]
    fn a_branch_and_a_path_are_encoded_in_the_query() {
        let mut api = Canned::default();
        for url in [
            "repos/acme/app/commits?sha=locks%2Fa%26b%23c%2Bd&per_page=100 --jq [.[] | {sha, date: .commit.committer.date, message: .commit.message}]",
            "repos/acme/app/commits?per_page=20&sha=a%26b&path=docs%2Fx%23y.md",
        ] {
            api.answers.insert(format!("api {url}"), Some("[]".into()));
        }
        let mut cache = Cache::default();
        let mut gh = Gh::new(&mut api, &mut cache, 0, 0, 10);
        // Any other address has no canned answer, which is an error.
        gh.log("acme/app", "locks/a&b#c+d").unwrap();
        gh.commits("acme/app", Some("a&b"), Some("docs/x#y.md"))
            .unwrap();
    }

    #[test]
    fn a_rerun_check_is_judged_by_its_newest_run() {
        let run = |wf: &str, result: &str, at: &str| serde_json::json!({"name": "ci", "workflowName": wf, "conclusion": result, "startedAt": at});
        let green = |runs: &[Value]| check_results(runs, &mut Vec::new());
        let old = "2027-01-15T10:00:00Z";
        let new = "2027-01-15T10:05:00Z";
        let pass = vec![("ci".to_owned(), "SUCCESS".to_owned())];
        // A cancelled run that a newer one replaced, in either order.
        assert_eq!(
            green(&[run("w", "CANCELLED", old), run("w", "SUCCESS", new)]),
            (true, pass.clone())
        );
        assert_eq!(
            green(&[run("w", "SUCCESS", new), run("w", "CANCELLED", old)]),
            (true, pass)
        );
        // The newest run failed or is still running: not green.
        assert!(!green(&[run("w", "SUCCESS", old), run("w", "FAILURE", new)]).0);
        assert!(!green(&[run("w", "SUCCESS", old), run("w", "", new)]).0);
        // Queued again, with no start time yet: running, whatever came before.
        let queued = serde_json::json!({"name": "ci", "workflowName": "w", "conclusion": ""});
        let running = (false, vec![("ci".to_owned(), String::new())]);
        assert_eq!(green(&[queued.clone(), run("w", "SUCCESS", old)]), running);
        assert_eq!(green(&[queued, run("w", "FAILURE", old)]), running);
        // The same name in two workflows is two checks.
        let (ok, results) = green(&[run("a", "FAILURE", old), run("b", "SUCCESS", new)]);
        assert!(!ok);
        assert_eq!(results.len(), 2);
    }

    #[test]
    fn a_merge_queue_entry_is_read_and_its_absence_is_none() {
        let r = PrRef::parse("acme/app#7").unwrap();
        let k = format!("api graphql -f query={QUEUE_QUERY} -F owner=acme -F name=app -F n=7");
        let mut api = Canned::default();
        api.answers.insert(
            k.clone(),
            Some(r#"{"data":{"repository":{"pullRequest":{"mergeQueueEntry":{"position":2,"state":"AWAITING_CHECKS","enqueuedAt":"2026-12-05T20:00:00Z"}}}}}"#.into()),
        );
        let mut cache = Cache::default();
        let e = Gh::new(&mut api, &mut cache, 0, 300, 5)
            .queue(&r)
            .unwrap()
            .unwrap();
        assert_eq!((e.position, e.state.as_str()), (2, "AWAITING_CHECKS"));
        assert!(e.at > 0);
        let mut api = Canned::default();
        api.answers.insert(
            k.clone(),
            Some(r#"{"data":{"repository":{"pullRequest":{"mergeQueueEntry":null}}}}"#.into()),
        );
        let mut cache = Cache::default();
        assert_eq!(Gh::new(&mut api, &mut cache, 0, 300, 5).queue(&r), Ok(None));
        let mut api = Canned::default();
        api.answers.insert(
            k,
            Some(r#"{"errors":[{"message":"Could not resolve to a PullRequest"}]}"#.into()),
        );
        let mut cache = Cache::default();
        let err = Gh::new(&mut api, &mut cache, 0, 300, 5)
            .queue(&r)
            .unwrap_err();
        assert!(err.contains("Could not resolve"), "{err}");
    }

    #[test]
    fn answers_are_cached_merged_for_good_and_the_budget_holds() {
        let mut api = Canned::default();
        let merged = PR.replace("\"OPEN\"", "\"MERGED\"");
        api.answers.insert(key("1"), Some(PR.into()));
        api.answers.insert(key("2"), Some(merged));
        let mut cache = Cache::default();
        let r1 = PrRef::parse("acme/app#1").unwrap();
        let r2 = PrRef::parse("acme/app#2").unwrap();
        {
            let mut gh = Gh::new(&mut api, &mut cache, 1000, 300, 2);
            gh.pr(&r1).unwrap();
            gh.pr(&r1).unwrap();
            gh.pr(&r2).unwrap();
            assert_eq!(gh.used, 2);
            let e = gh.pr(&PrRef::parse("acme/app#3").unwrap()).unwrap_err();
            assert!(e.contains("budget"), "{e}");
        }
        // Ten minutes on: the open one is read again, the merged one is not.
        let mut gh = Gh::new(&mut api, &mut cache, 1600, 300, 5);
        gh.pr(&r1).unwrap();
        gh.pr(&r2).unwrap();
        assert_eq!(gh.used, 1);
    }

    #[test]
    fn merged_prs_and_successful_runs_give_duration_samples() {
        let mut api = Canned::default();
        api.answers.insert(
            "pr list --state merged --limit 100 --json createdAt,mergedAt -R acme/app".into(),
            Some(r#"[{"createdAt":"2026-12-05T10:00:00Z","mergedAt":"2026-12-05T16:00:00Z"},{"createdAt":"2026-12-05T10:00:00Z","mergedAt":null}]"#.into()),
        );
        api.answers.insert(
            "run list -R acme/app --workflow ci --status success --limit 100 --json createdAt,updatedAt".into(),
            Some(r#"[{"createdAt":"2026-12-05T10:00:00Z","updatedAt":"2026-12-05T10:25:00Z"}]"#.into()),
        );
        let mut cache = Cache::default();
        let mut gh = Gh::new(&mut api, &mut cache, 0, 300, 5);
        assert_eq!(gh.merged_pr_durations("acme/app").unwrap(), [21_600.0]);
        assert_eq!(
            gh.success_run_durations("acme/app", "ci").unwrap(),
            [1500.0]
        );
        // Cached: no second call.
        gh.merged_pr_durations("acme/app").unwrap();
        assert_eq!(gh.used, 2);
    }

    #[derive(Debug, Default)]
    struct NoChecks;

    impl GhApi for NoChecks {
        fn call(&mut self, args: &[String]) -> Result<Option<String>, String> {
            if args.last().is_some_and(|f| f.contains("statusCheckRollup")) {
                return Err("GraphQL: Resource not accessible by personal access token \
                    (repository.pullRequest.statusCheckRollup.nodes.0)"
                    .into());
            }
            Ok(Some(
                r#"{"state":"OPEN","headRefOid":"ABC","headRefName":"chore/refresh","commits":[],"comments":[],"reviews":[]}"#
                    .into(),
            ))
        }
    }

    #[test]
    fn a_token_that_cannot_read_checks_still_reads_the_pull_request() {
        let mut api = NoChecks;
        let mut cache = Cache::default();
        let mut gh = Gh::new(&mut api, &mut cache, 0, 300, 10);
        let v = gh
            .pr(&PrRef::parse("acme/app#7").unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(v.state, "OPEN");
        assert_eq!(v.branch, "chore/refresh");
        assert_eq!(v.head, "abc");
        assert!(
            v.checks_error.contains("not accessible"),
            "{}",
            v.checks_error
        );
        assert_eq!(gh.used, 2);
    }

    #[test]
    fn verdicts_come_from_comment_first_lines_and_reviews_on_a_commit() {
        let h = "7594ff2cedbab75f8b223a8945f0b89898f61cfc";
        let body = format!(
            r#"{{"state":"OPEN","createdAt":"2026-12-05T19:00:00Z","headRefOid":"{h}","baseRefName":"main",
              "comments":[{{"author":{{"login":"a"}},"createdAt":"2026-12-05T20:10:00Z","body":"fm-rev: PASS at {h}. Fine."}},
                          {{"author":{{"login":"a"}},"createdAt":"2026-12-05T20:00:00Z","body":"fm-rev: PENDING at {h}"}},
                          {{"author":{{"login":"a"}},"createdAt":"2026-12-05T20:20:00Z","body":"PASS"}}],
              "reviews":[{{"author":{{"login":"rev"}},"submittedAt":"2026-12-05T20:30:00Z","state":"CHANGES_REQUESTED","commit":{{"oid":"{h}"}}}},
                         {{"author":{{"login":"rev"}},"submittedAt":"2026-12-05T20:31:00Z","state":"COMMENTED","commit":{{"oid":"{h}"}}}}],
              "statusCheckRollup":[{{"name":"test","conclusion":"FAILURE"}}]}}"#
        );
        let p = parse_pr(&serde_json::from_str(&body).unwrap(), "acme/app");
        assert_eq!(p.head, h);
        assert_eq!(p.base, "main");
        assert!(p.opened_at.is_some());
        let words: Vec<(String, Word)> =
            p.verdicts.iter().map(|v| (v.by.clone(), v.word)).collect();
        assert_eq!(
            words,
            vec![
                ("fm-rev".to_owned(), Word::Pending),
                ("fm-rev".to_owned(), Word::Pass),
                ("rev".to_owned(), Word::Block)
            ]
        );
        assert_eq!(p.results, vec![("test".to_owned(), "FAILURE".to_owned())]);
    }

    #[test]
    fn required_checks_are_the_union_of_rulesets_and_branch_protection() {
        let mut api = Canned::default();
        api.answers.insert(
            "api repos/acme/app/rules/branches/main".into(),
            Some(r#"[{"type":"required_status_checks","parameters":{"required_status_checks":[{"context":"ci"},{"context":"dco"}]}},{"type":"deletion"}]"#.into()),
        );
        api.answers.insert(
            "api repos/acme/app/branches/main".into(),
            Some(r#"{"protected":true,"protection":{"required_status_checks":{"contexts":["ci","fmt"]}}}"#.into()),
        );
        let mut cache = Cache::default();
        let mut gh = Gh::new(&mut api, &mut cache, 1000, 300, 10);
        assert_eq!(
            gh.required_checks("acme/app", "main").unwrap(),
            vec!["ci", "dco", "fmt"]
        );
        // Rulesets empty, classic protection readable: what the branch says.
        let mut api = Canned::default();
        api.answers.insert(
            "api repos/acme/app/rules/branches/main".into(),
            Some("[]".into()),
        );
        api.answers.insert(
            "api repos/acme/app/branches/main".into(),
            Some(r#"{"protection":{"required_status_checks":{"contexts":["test"]}}}"#.into()),
        );
        let mut cache = Cache::default();
        let mut gh = Gh::new(&mut api, &mut cache, 1000, 300, 10);
        assert_eq!(
            gh.required_checks("acme/app", "main").unwrap(),
            vec!["test"]
        );
        // Neither readable: unknown with both errors, never "none required".
        let mut api = Canned::default();
        let mut cache = Cache::default();
        let mut gh = Gh::new(&mut api, &mut cache, 1000, 300, 10);
        let e = gh.required_checks("acme/app", "main").unwrap_err();
        assert!(
            e.contains("rulesets") && e.contains("branch protection"),
            "{e}"
        );
        // Not found (a private repository the token cannot read, or a base
        // branch that is gone) and an answer that does not parse are
        // failures too, never "none required".
        let mut api = Canned::default();
        api.answers
            .insert("api repos/acme/app/rules/branches/main".into(), None);
        api.answers.insert(
            "api repos/acme/app/branches/main".into(),
            Some("<html>".into()),
        );
        let mut cache = Cache::default();
        let mut gh = Gh::new(&mut api, &mut cache, 1000, 300, 10);
        let e = gh.required_checks("acme/app", "main").unwrap_err();
        assert!(
            e.contains("rulesets: not found") && e.contains("branch protection: unreadable"),
            "{e}"
        );
    }

    #[test]
    fn a_missing_tag_is_false_and_refs_resolve_bare_numbers() {
        let mut api = Canned::default();
        api.answers
            .insert("api repos/acme/app/git/ref/tags/v9".into(), None);
        let mut cache = Cache::default();
        let mut gh = Gh::new(&mut api, &mut cache, 0, 300, 5);
        assert!(!gh.tag("acme/app", "v9").unwrap());
        assert_eq!(
            refs_in("fixes #12 and other/x#3, not #x", "acme/app"),
            ["acme/app#12", "other/x#3"]
        );
    }
}
