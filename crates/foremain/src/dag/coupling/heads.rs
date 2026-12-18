//! Whether the heads of two open pull requests merge (design 51.4).
//!
//! The heads are fetched into a bare mirror per repository, without file
//! contents, and merged there with `git merge-tree`, which touches no
//! checkout. That needs the network, so it runs beside the pass: a pass
//! reads the answers already there and asks for those that are missing,
//! which the next pass then finds.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;

use foremain_workgraph::signals::PathPair;
use serde::{Deserialize, Serialize};

use crate::dag::{read_json, write_json};

/// The answers of one repository, `<owner>__<repo>.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Answers {
    /// `<later head> <earlier head>` to whether they conflict.
    pub conflict: BTreeMap<String, bool>,
    /// Why the last reading failed.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub error: String,
}

/// Heads to fetch and merge, all of one repository.
#[derive(Debug, Clone)]
pub struct Job {
    /// `owner/repo`.
    pub repo: String,
    /// Where it is fetched from.
    pub url: String,
    /// The folder the mirrors and answers are in.
    pub dir: PathBuf,
    /// Every pair an answer is kept for.
    pub pairs: Vec<PathPair>,
    /// The GitHub read token, when one is configured.
    pub token: Option<String>,
}

impl std::fmt::Display for Job {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({} pairs)", self.repo, self.pairs.len())
    }
}

fn pair_of(p: &PathPair) -> String {
    format!("{} {}", p.later.1, p.earlier.1)
}

fn stem(repo: &str) -> String {
    repo.replace('/', "__")
}

/// What is known of `pairs`: by edge key, whether the heads conflict; the
/// jobs that would find the rest; and each repository's last failure.
pub fn known(
    dir: &Path,
    pairs: &[PathPair],
    token: Option<&str>,
) -> (BTreeMap<String, bool>, Vec<Job>, Vec<String>) {
    let mut by_repo: BTreeMap<&str, Vec<&PathPair>> = BTreeMap::new();
    for p in pairs {
        by_repo.entry(&p.repo).or_default().push(p);
    }
    let (mut out, mut jobs, mut errors) = (BTreeMap::new(), Vec::new(), Vec::new());
    for (repo, pairs) in by_repo {
        // A file that does not parse is read as empty and written again.
        let a: Answers = read_json(&dir.join(format!("{}.json", stem(repo)))).unwrap_or_default();
        if !a.error.is_empty() {
            errors.push(format!("{repo}: {}", a.error));
        }
        let mut missing = false;
        for p in &pairs {
            match a.conflict.get(&pair_of(p)) {
                Some(c) => {
                    out.insert(p.key.clone(), *c);
                }
                None => missing = true,
            }
        }
        if missing {
            jobs.push(Job {
                repo: repo.to_owned(),
                url: format!("https://github.com/{repo}.git"),
                dir: dir.to_owned(),
                pairs: pairs.into_iter().cloned().collect(),
                token: token.map(str::to_owned),
            });
        }
    }
    (out, jobs, errors)
}

/// Start a job on its own thread, unless its repository's last one is still
/// running.
pub fn start(job: Job) {
    static RUNNING: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
    let lock = || {
        RUNNING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    if !lock().insert(job.repo.clone()) {
        return;
    }
    std::thread::spawn(move || {
        // The next pass names a failure from the answers file; one that
        // cannot be written leaves the pairs unread.
        let _ = run(&job);
        lock().remove(&job.repo);
    });
}

/// Fetch the heads, merge each pair and write the answers. Pairs no longer
/// asked for are dropped.
pub fn run(job: &Job) -> Result<(), String> {
    foremain_sys::fsx::ensure_private_dir(&job.dir)
        .map_err(|e| format!("{}: {e}", job.dir.display()))?;
    let file = job.dir.join(format!("{}.json", stem(&job.repo)));
    let before: Answers = read_json(&file).unwrap_or_default();
    let mut now = Answers::default();
    let mut missing = Vec::new();
    for p in &job.pairs {
        let k = pair_of(p);
        match before.conflict.get(&k) {
            Some(c) => {
                now.conflict.insert(k, *c);
            }
            None => missing.push(p),
        }
    }
    if let Err(e) = merge_all(job, &missing, &mut now) {
        now.error = e;
    }
    write_json(&file, &now)
}

fn merge_all(job: &Job, pairs: &[&PathPair], out: &mut Answers) -> Result<(), String> {
    let mirror = job.dir.join(format!("{}.git", stem(&job.repo)));
    if !mirror.join("HEAD").exists() {
        foremain_sys::fsx::ensure_private_dir(&mirror)
            .map_err(|e| format!("{}: {e}", mirror.display()))?;
        git(job, &["init", "-q", "--bare", &mirror.to_string_lossy()])?;
    }
    let dir = format!("--git-dir={}", mirror.display());
    for (k, v) in [
        ("remote.origin.url", job.url.as_str()),
        ("remote.origin.promisor", "true"),
        ("remote.origin.partialclonefilter", "blob:none"),
    ] {
        git(job, &[&dir, "config", k, v])?;
    }
    let heads: BTreeSet<u64> = pairs
        .iter()
        .flat_map(|p| [p.later.0, p.earlier.0])
        .collect();
    let specs: Vec<String> = heads
        .iter()
        .map(|n| format!("+refs/pull/{n}/head:refs/pull/{n}/head"))
        .collect();
    let mut args = vec![
        dir.as_str(),
        "fetch",
        "-q",
        "--no-tags",
        "--filter=blob:none",
        "origin",
    ];
    args.extend(specs.iter().map(String::as_str));
    if !specs.is_empty() {
        git(job, &args)?;
    }
    prune(job, &dir)?;
    let mut failed = String::new();
    for p in pairs {
        // A head pushed since the pass is another pair, for the next pass.
        let same = |(n, sha): &(u64, String)| {
            git(job, &[&dir, "rev-parse", &format!("refs/pull/{n}/head")])
                .is_ok_and(|(_, at)| at.trim().eq_ignore_ascii_case(sha))
        };
        if !same(&p.later) || !same(&p.earlier) {
            continue;
        }
        match git(
            job,
            &[&dir, "merge-tree", "--write-tree", &p.later.1, &p.earlier.1],
        ) {
            Ok((conflict, _)) => {
                out.conflict.insert(pair_of(p), conflict);
            }
            Err(e) => failed = e,
        }
    }
    if failed.is_empty() {
        Ok(())
    } else {
        Err(failed)
    }
}

/// Drop the refs of pull requests no pair asks for, so their objects can
/// go at the next `gc --auto`.
fn prune(job: &Job, dir: &str) -> Result<(), String> {
    let wanted: BTreeSet<String> = job
        .pairs
        .iter()
        .flat_map(|p| [p.later.0, p.earlier.0])
        .map(|n| format!("refs/pull/{n}/head"))
        .collect();
    let (_, refs) = git(
        job,
        &[dir, "for-each-ref", "--format=%(refname)", "refs/pull/"],
    )?;
    for r in refs.lines().filter(|r| !wanted.contains(*r)) {
        git(job, &[dir, "update-ref", "-d", r])?;
    }
    git(job, &[dir, "gc", "--auto", "-q"]).map(drop)
}

/// Run git with the read token, asking nobody for a password. The answer is
/// whether it exited 1, which is how `merge-tree` reports a conflict, and
/// its output; any other failure is an error.
fn git(job: &Job, args: &[&str]) -> Result<(bool, String), String> {
    let mut c = Command::new("git");
    if job.url.starts_with("https://") {
        // `gh` answers with GH_TOKEN, so the token is in no argument.
        c.args(["-c", "credential.helper="])
            .args(["-c", "credential.helper=!gh auth git-credential"])
            .args(["-c", "http.lowSpeedLimit=1000"])
            .args(["-c", "http.lowSpeedTime=60"]);
    }
    c.args(args)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GH_PROMPT_DISABLED", "1")
        .env("LC_ALL", "C")
        .stdin(Stdio::null());
    if let Some(t) = &job.token {
        c.env("GH_TOKEN", t);
    }
    let o = c.output().map_err(|e| format!("git: {e}"))?;
    let merging = args.contains(&"merge-tree");
    match o.status.code() {
        Some(0) => Ok((false, String::from_utf8_lossy(&o.stdout).into_owned())),
        // Exit 1 with a tree on its first line: merged, with conflicts.
        Some(1) if merging && !o.stdout.is_empty() => Ok((true, String::new())),
        _ => Err(format!(
            "git {}: {}",
            args.iter().find(|a| !a.starts_with('-')).unwrap_or(&""),
            String::from_utf8_lossy(&o.stderr)
                .lines()
                .next()
                .unwrap_or("failed")
        )),
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// A repository with pull-request refs: 1 and 2 change one line each
    /// their own way, 3 changes another file.
    fn forge(dir: &Path) -> BTreeMap<u64, String> {
        let g = |args: &[&str]| {
            let o = Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(["-c", "user.name=ana", "-c", "user.email=ana@example.org"])
                .args(["-c", "commit.gpgsign=false"])
                .args(args)
                .output()
                .unwrap();
            assert!(o.status.success(), "{args:?}: {o:?}");
            String::from_utf8(o.stdout).unwrap().trim().to_owned()
        };
        std::fs::create_dir_all(dir).unwrap();
        g(&["init", "-q", "-b", "main"]);
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        std::fs::write(dir.join("b.txt"), "one\n").unwrap();
        g(&["add", "."]);
        g(&["commit", "-q", "-m", "base"]);
        let mut heads = BTreeMap::new();
        for (n, file, text) in [
            (1, "a.txt", "two\n"),
            (2, "a.txt", "three\n"),
            (3, "b.txt", "x\n"),
        ] {
            g(&["checkout", "-q", "--detach", "main"]);
            std::fs::write(dir.join(file), text).unwrap();
            g(&["commit", "-q", "-a", "-m", "change"]);
            g(&["update-ref", &format!("refs/pull/{n}/head"), "HEAD"]);
            heads.insert(n, g(&["rev-parse", "HEAD"]));
        }
        heads
    }

    #[test]
    fn heads_are_merged_beside_the_pass_and_the_answers_kept() {
        let t = tempfile::tempdir().unwrap();
        let heads = forge(&t.path().join("forge"));
        let dir = t.path().join("git");
        let pair = |a: u64, b: u64| PathPair {
            key: format!("n{a} > n{b} path"),
            repo: "acme/app".into(),
            later: (a, heads[&a].clone()),
            earlier: (b, heads[&b].clone()),
        };
        let mut moved = pair(3, 2);
        moved.later.1 = "0".repeat(40);
        let pairs = [pair(2, 1), pair(3, 1), moved.clone()];
        let (found, mut jobs, errors) = known(&dir, &pairs, None);
        assert_eq!((found.len(), jobs.len(), errors.len()), (0, 1, 0));
        assert_eq!(jobs[0].url, "https://github.com/acme/app.git");
        jobs[0].url = t.path().join("forge").display().to_string();
        run(&jobs[0]).unwrap();

        let (found, jobs, errors) = known(&dir, &pairs, None);
        assert_eq!(errors, Vec::<String>::new());
        assert_eq!(found.get("n2 > n1 path"), Some(&true));
        assert_eq!(found.get("n3 > n1 path"), Some(&false));
        // A head that is not the one at the forge is not answered for.
        assert!(!found.contains_key(&moved.key));
        assert_eq!(jobs.len(), 1);

        // The folder and the mirror are private.
        let mirror = dir.join("acme__app.git");
        for d in [&dir, &mirror] {
            let mode = std::fs::metadata(d).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "{}", d.display());
        }

        // A pull request no pair asks for any more loses its ref.
        let mut job = jobs[0].clone();
        job.url = t.path().join("forge").display().to_string();
        job.pairs = vec![pair(3, 1)];
        run(&job).unwrap();
        let o = Command::new("git")
            .arg(format!("--git-dir={}", mirror.display()))
            .args(["for-each-ref", "--format=%(refname)", "refs/pull/"])
            .output()
            .unwrap();
        let refs = String::from_utf8(o.stdout).unwrap();
        assert_eq!(refs, "refs/pull/1/head\nrefs/pull/3/head\n");
    }

    #[test]
    fn a_forge_that_cannot_be_read_is_named_and_the_pair_stays_unread() {
        let t = tempfile::tempdir().unwrap();
        let p = PathPair {
            key: "b > a path".into(),
            repo: "acme/app".into(),
            later: (2, "2".repeat(40)),
            earlier: (1, "1".repeat(40)),
        };
        let (_, mut jobs, _) = known(t.path(), std::slice::from_ref(&p), None);
        jobs[0].url = t.path().join("nowhere").display().to_string();
        run(&jobs[0]).unwrap();
        let (found, jobs, errors) = known(t.path(), &[p], None);
        assert!(found.is_empty());
        assert_eq!(jobs.len(), 1);
        assert!(errors[0].starts_with("acme/app: git fetch: "), "{errors:?}");
    }
}
