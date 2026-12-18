//! Readers for one pass (design 43.2, 43.5): each node's predicate and its
//! artifacts, from GitHub, a local repository, the relay's records, the
//! bus and a sandboxed command. Nothing here decides; it reads.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use foremain_core::gates::glob_match;
use foremain_workgraph::actual::{self, PrFacts, StageClaim};
use foremain_workgraph::reconcile::{Artifact, Check, Verdict};
use foremain_workgraph::{
    ArtifactKind, Node, Owner, PrRef, Predicate, WorkGraph, refs_in, secs, text_matches,
};

use super::gh::Gh;

/// How a `command_exit0` predicate is contained.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sandbox {
    /// Linux: `bwrap`, the filesystem read-only, a private `/tmp`.
    Bwrap,
    /// macOS: `sandbox-exec` denying file writes.
    SandboxExec,
    /// None found: commands are not run.
    Missing,
}

impl Sandbox {
    /// The sandbox this machine has, found on the `PATH` in `vars`.
    pub fn detect(vars: &foremain_sys::ctx::Vars) -> Sandbox {
        let on_path = |p: &str| {
            vars.raw("PATH")
                .is_some_and(|path| std::env::split_paths(path).any(|d| d.join(p).is_file()))
        };
        if cfg!(target_os = "linux") && on_path("bwrap") {
            Sandbox::Bwrap
        } else if cfg!(target_os = "macos") && Path::new("/usr/bin/sandbox-exec").is_file() {
            Sandbox::SandboxExec
        } else {
            Sandbox::Missing
        }
    }

    /// The full argument vector that runs `argv` inside the sandbox.
    pub fn wrap(self, argv: &[String], network: bool) -> Result<Vec<String>, String> {
        let mut out: Vec<String> = match self {
            Sandbox::Bwrap => {
                let mut v: Vec<String> = [
                    "bwrap",
                    "--ro-bind",
                    "/",
                    "/",
                    "--dev",
                    "/dev",
                    "--proc",
                    "/proc",
                    "--tmpfs",
                    "/tmp",
                    "--die-with-parent",
                ]
                .iter()
                .map(|s| (*s).to_owned())
                .collect();
                if !network {
                    v.push("--unshare-net".into());
                }
                v
            }
            Sandbox::SandboxExec => {
                let mut profile = String::from(
                    "(version 1)(allow default)(deny file-write*)(allow file-write* (literal \"/dev/null\"))",
                );
                if !network {
                    profile.push_str("(deny network*)");
                }
                vec!["/usr/bin/sandbox-exec".into(), "-p".into(), profile]
            }
            Sandbox::Missing => {
                return Err("no sandbox on this machine (bwrap on Linux, sandbox-exec on macOS); the command is not run".into());
            }
        };
        out.extend(argv.iter().cloned());
        Ok(out)
    }
}

/// What one pass reads from.
pub struct Sources<'a> {
    /// GitHub, cached and budgeted.
    pub gh: Gh<'a>,
    /// The relay's queue folder (`runs.tsv`, `queue/`, `running/`).
    pub relay_root: Option<PathBuf>,
    /// Bus events posted since the last pass.
    pub bus: Vec<foremain_core::bus::Event>,
    /// How commands are contained.
    pub sandbox: Sandbox,
}

impl std::fmt::Debug for Sources<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Sources({:?}, relay {:?})", self.gh, self.relay_root)
    }
}

/// One relay run (`runs.tsv`: `end name class key commits exit secs`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayRun {
    /// End (Unix seconds).
    pub end: i64,
    /// Job name.
    pub name: String,
    /// Exit status.
    pub exit: i32,
}

/// Read `runs.tsv`; `#` lines and lines that do not parse are skipped.
pub fn relay_runs(root: &Path) -> Vec<RelayRun> {
    let Ok(text) = std::fs::read_to_string(root.join("runs.tsv")) else {
        return Vec::new();
    };
    text.lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            Some(RelayRun {
                end: foremain_core::time::Timestamp::parse(f.first()?)?.unix,
                name: (*f.get(1)?).to_owned(),
                exit: f.get(5)?.trim().parse().ok()?,
            })
        })
        .collect()
}

/// Durations (seconds) of the relay runs whose job name matches `glob`:
/// lines of `runs.tsv` that exited 0 and recorded their seconds.
pub fn relay_samples(root: &Path, glob: &str) -> Vec<f64> {
    let Ok(text) = std::fs::read_to_string(root.join("runs.tsv")) else {
        return Vec::new();
    };
    foremain_core::inchworm_gate::parse_runs(&text)
        .into_iter()
        .filter(|r| r.passed() && glob_match(glob, &r.name))
        .filter_map(|r| r.secs)
        .filter(|&s| s > 0)
        .map(|s| {
            #[allow(clippy::cast_precision_loss)]
            let s = s as f64;
            s
        })
        .collect()
}

/// Duration samples (seconds) of one kind from its history sources. A
/// source that cannot be read gives none; the prior stands in.
pub fn history(src: &mut Sources<'_>, k: &foremain_workgraph::Kind) -> Vec<f64> {
    let mut out = Vec::new();
    if let (Some(glob), Some(root)) = (&k.history.relay, &src.relay_root) {
        out.extend(relay_samples(root, glob));
    }
    if let Some(p) = &k.history.prs
        && let Ok(v) = src.gh.merged_pr_durations(&p.repo)
    {
        out.extend(v);
    }
    if let Some(c) = &k.history.ci
        && let Ok(v) = src.gh.success_run_durations(&c.repo, &c.workflow)
    {
        out.extend(v);
    }
    out
}

/// Evaluate a node's probe with the same reader as done-predicates: when it
/// last passed (`now` when the source gives no time), `None` when it has
/// not, and nothing when it could not be read.
pub fn probe(src: &mut Sources<'_>, n: &Node, now: i64) -> Option<Option<i64>> {
    let as_done = Node {
        done: n.probe.clone(),
        ..Node::default()
    };
    let c = check(src, &as_done)?;
    match c.verdict {
        Verdict::Done => Some(Some(c.at.unwrap_or(now))),
        Verdict::NotDone => Some(None),
        Verdict::Unknown => None,
    }
}

/// Job names in `queue/` or `running/` with their modification times.
pub fn relay_entries(root: &Path, dir: &str) -> Vec<(String, i64)> {
    let Ok(rd) = std::fs::read_dir(root.join(dir)) else {
        return Vec::new();
    };
    let mut out: Vec<(String, i64)> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                return None;
            }
            Some((name, foremain_sys::fsx::mtime(&e.path())?))
        })
        .collect();
    out.sort();
    out
}

fn git(repo: &str, args: &[&str]) -> Result<(bool, String), String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .stderr(Stdio::null())
        .output()
        .map_err(|e| format!("git: {e}"))?;
    Ok((
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    ))
}

fn local_commits(repo: &str, git_ref: &str, path: Option<&str>) -> Vec<Artifact> {
    let mut args = vec!["log", "-n", "20", "--format=%ct%x09%an%x09%h %s", git_ref];
    if let Some(p) = path {
        args.extend(["--", p]);
    }
    let Ok((true, out)) = git(repo, &args) else {
        return Vec::new();
    };
    out.lines()
        .filter_map(|l| {
            let mut f = l.splitn(3, '\t');
            let at = f.next()?.parse().ok()?;
            let by = f.next()?.to_owned();
            let what = f.next()?.to_owned();
            Some(Artifact {
                at,
                kind: ArtifactKind::Commit,
                by,
                refs: refs_in(&what, ""),
                what: format!(
                    "{} {what}",
                    Path::new(repo)
                        .file_name()
                        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
                ),
            })
        })
        .collect()
}

/// Run a command in the sandbox with a time limit and a cleared environment.
pub fn run_sandboxed(
    sandbox: Sandbox,
    argv: &[String],
    network: bool,
    limit: Duration,
) -> Result<i32, String> {
    let full = sandbox.wrap(argv, network)?;
    let mut cmd = Command::new(&full[0]);
    cmd.args(&full[1..])
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    for k in ["PATH", "HOME", "LANG"] {
        if let Some(v) = std::env::var_os(k) {
            cmd.env(k, v);
        }
    }
    let mut child = cmd.spawn().map_err(|e| format!("{}: {e}", full[0]))?;
    let deadline = Instant::now() + limit;
    loop {
        if let Some(st) = child.try_wait().map_err(|e| e.to_string())? {
            return Ok(st.code().unwrap_or(-1));
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("timed out after {}s", limit.as_secs()));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn unknown(e: String) -> Check {
    Check {
        verdict: Verdict::Unknown,
        evidence: e,
        ..Check::default()
    }
}

fn verdict(done: bool) -> Verdict {
    if done {
        Verdict::Done
    } else {
        Verdict::NotDone
    }
}

/// Evaluate one node's predicate. Manual nodes are decided by approvals,
/// not here.
pub fn check(src: &mut Sources<'_>, n: &Node) -> Option<Check> {
    check_predicate(src, n.done.as_ref()?)
}

/// Whether the artifacts bear out a `released` or `deployed` claim: the
/// node's `release` or `deploy` predicate, evaluated like a done-predicate.
/// `None` for another stage or a node without that predicate.
pub fn stage_check(src: &mut Sources<'_>, n: &Node, stage: &str) -> Option<Check> {
    let p = match stage {
        "released" => n.release.as_ref()?,
        "deployed" => n.deploy.as_ref()?,
        _ => return None,
    };
    check_predicate(src, p)
}

/// Evaluate a predicate.
#[allow(clippy::too_many_lines)]
pub fn check_predicate(src: &mut Sources<'_>, p: &Predicate) -> Option<Check> {
    Some(match p {
        Predicate::PrMerged { pr } | Predicate::PrGreenApproved { pr } => {
            let r = PrRef::parse(pr)?;
            match src.gh.pr(&r) {
                Err(e) => unknown(e),
                Ok(None) => unknown(format!("{pr} not found")),
                Ok(Some(v)) => {
                    let merged = v.state == "MERGED";
                    let green_approved = v.green && v.review == "APPROVED";
                    let done = if matches!(p, Predicate::PrMerged { .. }) {
                        merged
                    } else {
                        green_approved && v.state != "CLOSED"
                    };
                    Check {
                        verdict: verdict(done),
                        evidence: format!(
                            "{pr} {}{}{}",
                            v.state.to_lowercase(),
                            if v.green { ", green" } else { "" },
                            if v.review.is_empty() {
                                String::new()
                            } else {
                                format!(", {}", v.review.to_lowercase())
                            }
                        ),
                        at: if merged { v.merged_at } else { None },
                        mergeable: !merged && v.state == "OPEN" && green_approved,
                        queued: Vec::new(),
                    }
                }
            }
        }
        Predicate::CiRunSuccess {
            repo,
            workflow,
            branch,
            sha,
        } => match src
            .gh
            .runs(repo, workflow, branch.as_deref(), sha.as_deref())
        {
            Err(e) => unknown(e),
            Ok(runs) => {
                let newest = runs.iter().find(|r| r.status == "completed");
                Check {
                    verdict: verdict(newest.is_some_and(|r| r.conclusion == "success")),
                    evidence: newest.map_or_else(
                        || format!("no completed {workflow} run"),
                        |r| format!("{workflow} run {} {}", r.id, r.conclusion),
                    ),
                    at: newest
                        .filter(|r| r.conclusion == "success")
                        .map(|r| r.updated),
                    ..Check::default()
                }
            }
        },
        Predicate::RelayJobExit0 { job, after } => {
            let Some(root) = src.relay_root.clone() else {
                return Some(unknown("no relay root configured (dag.relay_root)".into()));
            };
            let after = after
                .as_deref()
                .and_then(foremain_core::time::Timestamp::parse)
                .map_or(i64::MIN, |t| t.unix);
            let runs = relay_runs(&root);
            let pass = runs
                .iter()
                .filter(|r| r.exit == 0 && r.end >= after && glob_match(job, &r.name))
                .max_by_key(|r| r.end);
            let last = runs
                .iter()
                .filter(|r| glob_match(job, &r.name))
                .max_by_key(|r| r.end);
            Check {
                verdict: verdict(pass.is_some()),
                evidence: match (pass, last) {
                    (Some(r), _) => format!("relay {} exit 0", r.name),
                    (None, Some(r)) => format!("relay {} exit {}", r.name, r.exit),
                    (None, None) => format!("no relay run of {job}"),
                },
                at: pass.map(|r| r.end),
                mergeable: false,
                queued: relay_entries(&root, "queue")
                    .into_iter()
                    .filter(|(n, _)| glob_match(job, n))
                    .map(|(n, _)| n)
                    .collect(),
            }
        }
        Predicate::FileContains {
            repo,
            path,
            regex,
            git_ref,
        } => {
            let text = if repo.starts_with('/') {
                let r = format!("{}:{path}", git_ref.as_deref().unwrap_or("HEAD"));
                match git(repo, &["show", &r]) {
                    Ok((true, t)) => Ok(Some(t)),
                    Ok((false, _)) => Ok(None),
                    Err(e) => Err(e),
                }
            } else {
                src.gh.file(repo, path, git_ref.as_deref())
            };
            match text {
                Err(e) => unknown(e),
                Ok(None) => Check {
                    verdict: Verdict::NotDone,
                    evidence: format!("{repo}:{path} does not exist"),
                    ..Check::default()
                },
                Ok(Some(t)) => match text_matches(regex, &t) {
                    Err(e) => unknown(e),
                    Ok(m) => Check {
                        verdict: verdict(m),
                        evidence: format!(
                            "{repo}:{path} {} /{regex}/",
                            if m { "matches" } else { "does not match" }
                        ),
                        ..Check::default()
                    },
                },
            }
        }
        Predicate::TagExists { repo, tag } => {
            let found = if repo.starts_with('/') {
                git(
                    repo,
                    &["rev-parse", "-q", "--verify", &format!("refs/tags/{tag}")],
                )
                .map(|(ok, _)| ok)
            } else {
                src.gh.tag(repo, tag)
            };
            match found {
                Err(e) => unknown(e),
                Ok(f) => Check {
                    verdict: verdict(f),
                    evidence: format!("tag {tag} {}", if f { "exists" } else { "missing" }),
                    ..Check::default()
                },
            }
        }
        Predicate::CommandExit0 {
            argv,
            network,
            timeout,
        } => {
            let limit = timeout.as_deref().and_then(secs).unwrap_or(30);
            match run_sandboxed(
                src.sandbox,
                argv,
                *network,
                Duration::from_secs(limit.unsigned_abs()),
            ) {
                Err(e) => unknown(e),
                Ok(code) => Check {
                    verdict: verdict(code == 0),
                    evidence: format!("`{}` exit {code}", argv.join(" ")),
                    ..Check::default()
                },
            }
        }
        Predicate::Manual { .. } => return None,
    })
}

/// Every artifact of one ready node.
#[allow(clippy::too_many_lines)]
pub fn artifacts(
    src: &mut Sources<'_>,
    g: &WorkGraph,
    n: &Node,
    owner_name: &str,
) -> Vec<Artifact> {
    let mut out = Vec::new();
    let mut prs: Vec<String> = n.watch.prs.clone();
    let mut globs: Vec<String> = n.watch.relay.clone();
    // (repository, branch, path): commits on a watched branch, or the
    // commits that touch a predicate's file.
    let mut branches: Vec<(String, Option<String>, Option<String>)> = n
        .watch
        .branches
        .iter()
        .filter_map(|b| {
            b.split_once(':')
                .map(|(r, br)| (r.to_owned(), Some(br.to_owned()), None))
        })
        .collect();
    match &n.done {
        Some(Predicate::PrMerged { pr } | Predicate::PrGreenApproved { pr }) => {
            prs.push(pr.clone());
        }
        Some(Predicate::RelayJobExit0 { job, .. }) => globs.push(job.clone()),
        Some(Predicate::CiRunSuccess {
            repo,
            workflow,
            branch,
            sha,
        }) => {
            if let Ok(runs) = src
                .gh
                .runs(repo, workflow, branch.as_deref(), sha.as_deref())
            {
                out.extend(runs.iter().map(|r| Artifact {
                    at: r.updated.max(r.created),
                    kind: ArtifactKind::CiRun,
                    by: String::new(),
                    what: format!(
                        "{workflow} run {} {}",
                        r.id,
                        if r.conclusion.is_empty() {
                            &r.status
                        } else {
                            &r.conclusion
                        }
                    ),
                    refs: Vec::new(),
                }));
            }
        }
        Some(Predicate::FileContains {
            repo,
            git_ref,
            path,
            ..
        }) if repo.starts_with('/') => {
            out.extend(local_commits(
                repo,
                git_ref.as_deref().unwrap_or("HEAD"),
                Some(path),
            ));
        }
        Some(Predicate::FileContains {
            repo,
            git_ref,
            path,
            ..
        }) => {
            branches.push((repo.clone(), git_ref.clone(), Some(path.clone())));
        }
        Some(Predicate::TagExists { repo, .. }) if repo.starts_with('/') => {
            out.extend(local_commits(repo, "HEAD", None));
        }
        _ => {}
    }
    prs.sort();
    prs.dedup();
    for pr in &prs {
        if let Some(r) = PrRef::parse(pr)
            && let Ok(Some(v)) = src.gh.pr(&r)
        {
            out.extend(v.artifacts.into_iter().map(|mut a| {
                a.what = format!("{pr} {}", a.what);
                a
            }));
        }
    }
    for (repo, br, path) in &branches {
        if let Ok(c) = src.gh.commits(repo, br.as_deref(), path.as_deref()) {
            out.extend(c);
        }
    }
    if let Some(root) = src.relay_root.clone() {
        let hit = |name: &str| globs.iter().any(|g| glob_match(g, name));
        for r in relay_runs(&root).into_iter().filter(|r| hit(&r.name)) {
            out.push(Artifact {
                at: r.end,
                kind: ArtifactKind::RelayJob,
                by: String::new(),
                what: format!("relay {} exit {}", r.name, r.exit),
                refs: Vec::new(),
            });
        }
        for dir in ["queue", "running"] {
            for (name, at) in relay_entries(&root, dir)
                .into_iter()
                .filter(|(n, _)| hit(n))
            {
                out.push(Artifact {
                    at,
                    kind: ArtifactKind::RelayJob,
                    by: String::new(),
                    what: format!(
                        "relay {name} {}",
                        if dir == "queue" { "queued" } else { "running" }
                    ),
                    refs: Vec::new(),
                });
            }
        }
    }
    for e in &src.bus {
        if e.topic == "dag" {
            continue;
        }
        let names_node = word_in(&e.msg, &n.id);
        let watched = n.watch.bus.iter().any(|w| e.msg.contains(w.as_str()));
        if !(names_node || watched) {
            continue;
        }
        let Some(at) = foremain_core::time::Timestamp::parse(&e.ts).map(|t| t.unix) else {
            continue;
        };
        let by = if e.agent.is_empty() {
            e.session_id.clone()
        } else {
            e.agent.clone()
        };
        // A message from someone else that only names the node is talk about
        // it, not work on it.
        if !watched && !owner_name.is_empty() && by != owner_name && !lane_member(g, n, &by) {
            continue;
        }
        out.push(Artifact {
            at,
            kind: ArtifactKind::Bus,
            by,
            what: format!(
                "bus: {}",
                e.msg
                    .lines()
                    .next()
                    .unwrap_or("")
                    .chars()
                    .take(80)
                    .collect::<String>()
            ),
            refs: refs_in(&e.msg, ""),
        });
    }
    out
}

fn lane_member(g: &WorkGraph, n: &Node, by: &str) -> bool {
    let lane = n
        .lane
        .clone()
        .or_else(|| n.owner.strip_prefix("lane:").map(str::to_owned));
    lane.and_then(|l| g.lanes.get(&l))
        .is_some_and(|m| m.iter().any(|s| s.strip_prefix("session:") == Some(by)))
}

/// Stage claims in bus messages from a node's owner (or a member of its
/// lane): `DONE <node>` claims `done`, and `READY FOR REVIEW #<n> head
/// <sha>` (or `<owner/repo>#<n>`) claims `green` at that head for the node
/// whose pull request it is. A number that more than one node's pull
/// request has, without the repository, names none.
pub fn bus_claims(
    g: &WorkGraph,
    owner_of: &dyn Fn(&Node) -> String,
    events: &[foremain_core::bus::Event],
) -> Vec<StageClaim> {
    let mut out = Vec::new();
    for e in events.iter().filter(|e| e.topic != "dag") {
        let Some(at) = foremain_core::time::Timestamp::parse(&e.ts).map(|t| t.unix) else {
            continue;
        };
        let by = if e.agent.is_empty() {
            e.session_id.clone()
        } else {
            e.agent.clone()
        };
        let line = e.msg.lines().next().unwrap_or("").trim();
        let words: Vec<&str> = line.split_whitespace().collect();
        let (node, stage, head) = match words.as_slice() {
            ["DONE", id, ..] => (g.node(id.trim_end_matches(['.', ',', ':'])), "done", ""),
            ["READY", "FOR", "REVIEW", pr, "head", sha, ..]
                if sha.len() >= 7 && sha.bytes().all(|b| b.is_ascii_hexdigit()) =>
            {
                let Some((repo, n)) = pr
                    .split_once('#')
                    .and_then(|(r, n)| Some((r, n.parse::<u64>().ok()?)))
                else {
                    continue;
                };
                let hits: Vec<&Node> = g
                    .nodes
                    .iter()
                    .filter(|x| {
                        matches!(&x.done, Some(Predicate::PrMerged { pr } | Predicate::PrGreenApproved { pr })
                            if PrRef::parse(pr).is_some_and(|p| p.number == n && (repo.is_empty() || p.repo == repo)))
                    })
                    .collect();
                ((hits.len() == 1).then(|| hits[0]), "green", *sha)
            }
            _ => continue,
        };
        let Some(n) = node else {
            continue;
        };
        let owner = owner_of(n);
        let owner_name = Owner::parse(&owner).map_or_default(|o| o.name().to_owned());
        if by.is_empty() || (by != owner_name && !lane_member(g, n, &by)) {
            continue;
        }
        out.push(StageClaim {
            node: n.id.clone(),
            claim: "stage".into(),
            stage: stage.into(),
            at,
            by: format!("session:{by}"),
            read: if e.id.is_empty() {
                "bus".into()
            } else {
                format!("bus {}", e.id)
            },
            head: head.to_ascii_lowercase(),
        });
    }
    out
}

/// `word` appears in `text` with no identifier character on either side.
pub fn word_in(text: &str, word: &str) -> bool {
    let ident = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.');
    text.match_indices(word).any(|(i, _)| {
        let before = text[..i].chars().next_back();
        let after = text[i + word.len()..].chars().next();
        !before.is_some_and(ident) && !after.is_some_and(|c| ident(c) && c != '.')
    })
}

/// Read every predicate and the ready nodes' artifacts.
/// The pull request each node's predicate names, as the actual layer
/// reads it: state, opening time, head, the base branch's required checks
/// and their results at the head, and review verdicts. A node whose pull
/// request could not be read gets facts that carry only the `error`.
pub fn pr_facts(src: &mut Sources<'_>, g: &WorkGraph) -> BTreeMap<String, PrFacts> {
    let mut out = BTreeMap::new();
    let mut required: BTreeMap<(String, String), Result<Vec<String>, String>> = BTreeMap::new();
    for n in &g.nodes {
        let Some(Predicate::PrMerged { pr } | Predicate::PrGreenApproved { pr }) = &n.done else {
            continue;
        };
        let Some(r) = PrRef::parse(pr) else {
            continue;
        };
        let v = match src.gh.pr(&r) {
            Ok(Some(v)) => v,
            got => {
                out.insert(n.id.clone(), unreadable(pr, got.err()));
                continue;
            }
        };
        let req = required
            .entry((r.repo.clone(), v.base.clone()))
            .or_insert_with(|| {
                if v.base.is_empty() {
                    Err("no base branch in the answer".to_owned())
                } else {
                    src.gh.required_checks(&r.repo, &v.base)
                }
            })
            .clone();
        // Pushed heads and pin moves matter only while the pull request is
        // open: they are what the owner does next.
        // A head whose checks all passed rules both classes out: skip the
        // calls.
        let all_green = all_passed(&v);
        let (heads, heads_error, pins) = if v.state == "OPEN" && !v.branch.is_empty() && !all_green
        {
            let heads = src.gh.heads(&r.repo, &v.branch, r.number, &v.commits, 2);
            let red_now = heads
                .as_ref()
                .is_ok_and(|h| h.last().is_some_and(|h| !h.failed.is_empty()));
            let pins = if red_now {
                src.gh.pins(&r.repo, r.number)
            } else {
                Ok(Vec::new())
            };
            let err: Vec<String> = [heads.as_ref().err(), pins.as_ref().err()]
                .into_iter()
                .flatten()
                .cloned()
                .collect();
            (
                heads.unwrap_or_default(),
                err.join("; "),
                pins.unwrap_or_default(),
            )
        } else {
            (Vec::new(), String::new(), Vec::new())
        };
        // The checks at the head: the pull request's own answer, or, when
        // the token cannot read it, the workflow runs at the head.
        let results: Vec<(String, String)> = if v.checks_error.is_empty() {
            v.results.clone()
        } else {
            heads
                .iter()
                .filter(|h| h.sha == v.head)
                .flat_map(|h| h.failed.iter().map(|f| (f.clone(), "FAILURE".to_owned())))
                .collect()
        };
        let (failed, pending) = match &req {
            Ok(names) if v.checks_error.is_empty() => actual::required_at_head(names, &results),
            Ok(names) => (actual::required_at_head(names, &results).0, Vec::new()),
            Err(_) => (Vec::new(), Vec::new()),
        };
        // The merge queue, for every open pull request: one can be queued
        // with a required check failed at its head.
        let queue = if v.state == "OPEN" {
            src.gh.queue(&r)
        } else {
            Ok(None)
        };
        out.insert(
            n.id.clone(),
            PrFacts {
                pr: pr.clone(),
                state: v.state.clone(),
                opened_at: v.opened_at.unwrap_or(0),
                head: v.head.clone(),
                base: v.base.clone(),
                required_error: req.as_ref().err().cloned().unwrap_or_default(),
                required: req.ok(),
                failed,
                pending,
                verdicts: v.verdicts.clone(),
                heads,
                heads_error,
                pins,
                base_state: if v.state == "OPEN" {
                    v.base_state.clone()
                } else {
                    String::new()
                },
                checks_error: v.checks_error.clone(),
                draft: v.state == "OPEN" && v.draft,
                queue_error: queue.as_ref().err().cloned().unwrap_or_default(),
                queue: queue.unwrap_or_default(),
                error: String::new(),
            },
        );
    }
    out
}

/// Every check at the head was read and passed (or was skipped or neutral).
fn all_passed(v: &crate::dag::gh::PrView) -> bool {
    v.checks_error.is_empty()
        && !v.results.is_empty()
        && v.results.iter().all(|(_, x)| {
            matches!(
                x.to_ascii_uppercase().as_str(),
                "SUCCESS" | "SKIPPED" | "NEUTRAL"
            )
        })
}

/// The facts of a pull request that could not be read: only why. Its
/// claims are then unknown, never read as a pull request with nothing
/// wrong (docs/drift.md).
fn unreadable(pr: &str, err: Option<String>) -> PrFacts {
    PrFacts {
        pr: pr.to_owned(),
        error: err.unwrap_or_else(|| format!("{pr}: not found, or the token cannot read it")),
        ..PrFacts::default()
    }
}

pub fn read_all(
    src: &mut Sources<'_>,
    g: &WorkGraph,
    skip_done: &dyn Fn(&str) -> bool,
    ready: &dyn Fn(&str) -> Option<String>,
) -> (BTreeMap<String, Check>, BTreeMap<String, Vec<Artifact>>) {
    let mut checks = BTreeMap::new();
    let mut arts = BTreeMap::new();
    for n in &g.nodes {
        if skip_done(&n.id) {
            continue;
        }
        if let Some(c) = check(src, n) {
            checks.insert(n.id.clone(), c);
        }
        if let Some(owner) = ready(&n.id) {
            arts.insert(n.id.clone(), artifacts(src, g, n, &owner));
        }
    }
    (checks, arts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bus_claims_come_from_the_owner_and_name_one_node() {
        let g = WorkGraph::parse(
            "schema_version: 1\nprogram: k\nnodes:\n  - {id: a, owner: \"session:w1\", done: {kind: pr_merged, pr: \"acme/app#7\"}}\n  - {id: b, owner: \"session:w2\", done: {kind: pr_merged, pr: \"acme/lib#7\"}}\n  - {id: c, owner: \"session:w1\", done: {kind: manual, approver: \"person:p\"}}\n",
        )
        .unwrap();
        let sha = "88209b2ea5a1aa039a4025e765faceb7c429006b";
        let ev = |agent: &str, msg: &str| foremain_core::bus::Event {
            id: "01J".into(),
            ts: "2026-12-09T20:00:00Z".into(),
            agent: agent.into(),
            msg: msg.into(),
            ..Default::default()
        };
        let events = [
            ev("w1", "DONE c. Tests pass."),
            ev("w2", "DONE c"),
            ev("w1", &format!("READY FOR REVIEW acme/app#7 head {sha}")),
            ev("w1", &format!("READY FOR REVIEW #7 head {sha}")),
            ev("w2", &format!("READY FOR REVIEW acme/lib#7 head {sha}")),
            ev("w1", "READY FOR REVIEW acme/app#7 head nothex"),
        ];
        let owner = |n: &Node| n.owner.clone();
        let c = bus_claims(&g, &owner, &events);
        let got: Vec<(&str, &str, &str, &str)> = c
            .iter()
            .map(|c| {
                (
                    c.node.as_str(),
                    c.stage.as_str(),
                    c.by.as_str(),
                    c.head.as_str(),
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                ("c", "done", "session:w1", ""),
                ("a", "green", "session:w1", sha),
                ("b", "green", "session:w2", sha),
            ]
        );
        assert_eq!(c[0].read, "bus 01J");
    }

    #[test]
    fn relay_records_parse_and_skip_junk() {
        let t = tempfile::tempdir().unwrap();
        std::fs::write(
            t.path().join("runs.tsv"),
            "# end\tname\n2026-12-05T23:30:38Z\tsoak-1\tsoak\tk\tc\t0\t102\nnot a line\n2026-12-05T23:31:00Z\tsoak-2\tsoak\tk\t\t1\t30\n",
        )
        .unwrap();
        let r = relay_runs(t.path());
        assert_eq!(r.len(), 2);
        assert_eq!((r[0].name.as_str(), r[0].exit), ("soak-1", 0));
        assert_eq!(r[1].exit, 1);
    }

    #[test]
    fn relay_history_is_the_seconds_of_matching_runs_that_exited_0() {
        let t = tempfile::tempdir().unwrap();
        std::fs::write(
            t.path().join("runs.tsv"),
            "2026-12-05T10:00:00Z\thw-1\thw\tk\tc\t0\t10800\n2026-12-05T11:00:00Z\thw-2\thw\tk\tc\t1\t600\n2026-12-05T12:00:00Z\thw-3\thw\tk\tc\t0\t-\n2026-12-05T13:00:00Z\tother-1\tx\tk\tc\t0\t50\n2026-12-05T14:00:00Z\thw-4\thw\tk\tc\t0\t9000\n",
        )
        .unwrap();
        assert_eq!(relay_samples(t.path(), "hw-*"), [10_800.0, 9000.0]);
        assert_eq!(relay_samples(t.path(), "none-*"), Vec::<f64>::new());
    }

    #[test]
    fn a_node_id_is_found_as_a_word() {
        assert!(word_in("dag: fix-7 opened acme/app#3", "fix-7"));
        assert!(word_in("done with fix-7.", "fix-7"));
        assert!(!word_in("fix-70 is something else", "fix-7"));
        assert!(!word_in("prefix-7", "fix-7"));
    }

    #[test]
    fn the_sandbox_wraps_read_only_and_offline_unless_granted() {
        let v = Sandbox::Bwrap.wrap(&["true".into()], false).unwrap();
        assert!(v.contains(&"--unshare-net".to_owned()) && v.contains(&"--ro-bind".to_owned()));
        assert_eq!(v.last().map(String::as_str), Some("true"));
        let v = Sandbox::Bwrap.wrap(&["true".into()], true).unwrap();
        assert!(!v.contains(&"--unshare-net".to_owned()));
        let v = Sandbox::SandboxExec.wrap(&["true".into()], false).unwrap();
        assert!(v[2].contains("(deny network*)") && v[2].contains("(deny file-write*)"));
        assert!(Sandbox::Missing.wrap(&["true".into()], false).is_err());
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_sandboxed_command_cannot_write_or_reach_the_network() {
        if Sandbox::detect(&foremain_sys::ctx::Vars::from_process()) != Sandbox::Bwrap {
            return;
        }
        let t = tempfile::tempdir().unwrap();
        let target = t.path().join("x");
        let write = vec![
            "sh".into(),
            "-c".into(),
            format!("echo hi > {}", target.display()),
        ];
        assert_ne!(
            run_sandboxed(Sandbox::Bwrap, &write, false, Duration::from_secs(10)).unwrap(),
            0
        );
        assert!(!target.exists());
        let ok = vec!["sh".into(), "-c".into(), "test -r /etc/hostname".into()];
        assert_eq!(
            run_sandboxed(Sandbox::Bwrap, &ok, false, Duration::from_secs(10)).unwrap(),
            0
        );
        let slow = vec!["sleep".into(), "5".into()];
        assert!(run_sandboxed(Sandbox::Bwrap, &slow, false, Duration::from_millis(300)).is_err());
    }
}
