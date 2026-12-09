//! GitHub reads for the work graph (design 43.2, 43.5): `gh` with the
//! configured read token, every answer cached in the state folder, and a
//! per-pass budget of calls.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use foremain_workgraph::ArtifactKind;
use foremain_workgraph::reconcile::Artifact;
use foremain_workgraph::{PrRef, refs_in};
use serde::{Deserialize, Serialize};
use serde_json::Value;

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
}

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
        }
    }

    /// The answer to `gh <args>`, from the cache when fresh. `forever`
    /// decides from the answer whether it is kept for good.
    fn get(
        &mut self,
        args: &[String],
        forever: impl Fn(&str) -> bool,
    ) -> Result<Option<String>, String> {
        let key = args.join(" ");
        if let Some(e) = self.cache.entries.get(&key)
            && (e.forever || self.now - e.at < self.ttl)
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
            "state,mergedAt,reviewDecision,statusCheckRollup,commits,comments,reviews",
        ]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
        let Some(body) = self.get(&args, |b| b.contains("\"state\":\"MERGED\""))? else {
            return Ok(None);
        };
        let v: Value = serde_json::from_str(&body).map_err(|e| format!("gh pr view {pr}: {e}"))?;
        Ok(Some(parse_pr(&v, &pr.repo)))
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
            url.push_str(&format!("&sha={b}"));
        }
        if let Some(p) = path {
            url.push_str(&format!("&path={p}"));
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

/// Parse `gh pr view --json state,mergedAt,reviewDecision,statusCheckRollup,commits,comments,reviews`.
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
    for c in list("comments") {
        if let Some(at) = c.get("createdAt").and_then(ts) {
            let body = s(&c, "body");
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
            arts.push(Artifact {
                at,
                kind: ArtifactKind::Pr,
                by: login(&r),
                what: format!("review {}", s(&r, "state").to_lowercase()),
                refs: Vec::new(),
            });
        }
    }
    let checks = list("statusCheckRollup");
    let mut green = !checks.is_empty();
    for c in &checks {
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
        green &= ok;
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
    PrView {
        state: s(v, "state"),
        merged_at: v.get("mergedAt").and_then(ts),
        review: s(v, "reviewDecision"),
        green,
        artifacts: arts,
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
        format!(
            "pr view {pr} -R acme/app --json state,mergedAt,reviewDecision,statusCheckRollup,commits,comments,reviews"
        )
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
