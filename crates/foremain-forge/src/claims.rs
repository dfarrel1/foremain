//! Issue claims without a forge (design 21.5): one file per claimed issue,
//! `<key>.yaml`, on the branch `foremain/claims` of a remote. The branch is
//! written with git plumbing (no checkout, no worktree, trunk untouched) and
//! pushed without force, so two people claiming at once race on a
//! fast-forward: the second push is rejected, the caller re-reads, and sees
//! the first claim.

use std::path::{Path, PathBuf};
use std::time::Duration;

use foremain_core::issue_claim::CLAIMS_BRANCH;
use foremain_git::Outcome;

use crate::{ErrorKind, ForgeError, Result};

const GIT_TIMEOUT: Duration = Duration::from_secs(30);
const NET_TIMEOUT: Duration = Duration::from_secs(120);

/// How many times a rejected push is re-read and retried.
const ATTEMPTS: u32 = 3;

/// The claims branch of one remote.
#[derive(Debug, Clone)]
pub struct ClaimsBranch {
    dir: PathBuf,
    remote: String,
}

/// What one update did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Written {
    /// Pushed as this commit.
    Pushed(String),
    /// The decision changed nothing.
    Unchanged,
}

fn fail(what: impl Into<String>, why: impl Into<String>, fix: impl Into<String>) -> ForgeError {
    ForgeError::new(ErrorKind::Failed, what, why, fix)
}

fn why(o: &Outcome) -> String {
    match o {
        Outcome::Success(_) => "succeeded".into(),
        Outcome::Failed(out) => out.stderr.trim().lines().next().unwrap_or("failed").into(),
        Outcome::NotFound => "git not found on PATH".into(),
        Outcome::TimedOut(d) => format!("timed out after {}s", d.as_secs()),
        Outcome::Error(e) => e.to_string(),
    }
}

impl ClaimsBranch {
    /// The claims branch of `remote`, with git running in `dir`.
    pub fn new(dir: &Path, remote: &str) -> Self {
        Self {
            dir: dir.to_path_buf(),
            remote: remote.to_owned(),
        }
    }

    /// Where the fetched tip is kept locally.
    fn local_ref(&self) -> String {
        format!("refs/foremain/claims/{}", self.remote)
    }

    fn git(&self, args: &[&str], t: Duration) -> Result<String> {
        match foremain_git::git(args, Some(&self.dir), t) {
            Outcome::Success(o) => Ok(o.stdout),
            o => Err(fail(
                format!("git {} failed", args.first().copied().unwrap_or("")),
                why(&o),
                "check the repository and the remote, then re-run",
            )),
        }
    }

    fn git_in(&self, args: &[&str], input: &[u8]) -> Result<String> {
        match foremain_git::run_input("git", args, Some(&self.dir), &[], input, GIT_TIMEOUT) {
            Outcome::Success(o) => Ok(o.stdout),
            o => Err(fail(
                format!("git {} failed", args.first().copied().unwrap_or("")),
                why(&o),
                "check the repository, then re-run",
            )),
        }
    }

    /// Fetch the remote's claims branch; its tip, or `None` when the remote
    /// has no claims yet.
    pub fn fetch(&self) -> Result<Option<String>> {
        let remote_ref = format!("refs/heads/{CLAIMS_BRANCH}");
        let listed = match foremain_git::git(
            ["ls-remote", &self.remote, &remote_ref],
            Some(&self.dir),
            NET_TIMEOUT,
        ) {
            Outcome::Success(o) => o.stdout,
            o => {
                return Err(fail(
                    format!("cannot read claims from remote {}", self.remote),
                    why(&o),
                    format!(
                        "check that {} is reachable (git ls-remote {}), then re-run",
                        self.remote, self.remote
                    ),
                ));
            }
        };
        if listed.trim().is_empty() {
            return Ok(None);
        }
        self.git(
            &[
                "fetch",
                "-q",
                "--no-tags",
                &self.remote,
                &format!("+{remote_ref}:{}", self.local_ref()),
            ],
            NET_TIMEOUT,
        )?;
        let tip = self.git(&["rev-parse", "--verify", &self.local_ref()], GIT_TIMEOUT)?;
        Ok(Some(tip.trim().to_owned()))
    }

    /// The claim files at `tip`: (key, text), sorted by key.
    pub fn read_all(&self, tip: &str) -> Result<Vec<(String, String)>> {
        let mut out = Vec::new();
        for (name, sha) in self.entries(tip)? {
            if let Some(key) = name.strip_suffix(".yaml") {
                let text = self.git(&["cat-file", "blob", &sha], GIT_TIMEOUT)?;
                out.push((key.to_owned(), text));
            }
        }
        out.sort();
        Ok(out)
    }

    /// One claim file's text at `tip`.
    pub fn read(&self, tip: Option<&str>, key: &str) -> Result<Option<String>> {
        let Some(tip) = tip else { return Ok(None) };
        let want = format!("{key}.yaml");
        match self.entries(tip)?.into_iter().find(|(n, _)| *n == want) {
            Some((_, sha)) => Ok(Some(self.git(&["cat-file", "blob", &sha], GIT_TIMEOUT)?)),
            None => Ok(None),
        }
    }

    /// (file name, blob) at the top of `tip`'s tree.
    fn entries(&self, tip: &str) -> Result<Vec<(String, String)>> {
        let out = self.git(&["ls-tree", tip], GIT_TIMEOUT)?;
        Ok(out
            .lines()
            .filter_map(|l| {
                let (meta, name) = l.split_once('\t')?;
                let mut f = meta.split_whitespace();
                (f.next()? == "100644" && f.next()? == "blob")
                    .then(|| (name.to_owned(), f.next().unwrap_or_default().to_owned()))
            })
            .collect())
    }

    /// Read the claim for `key`, let `decide` say what it becomes, and push
    /// that. `decide` gets the current text and returns `Ok(None)` to change
    /// nothing, `Ok(Some(None))` to remove the file, `Ok(Some(Some(text)))`
    /// to write it, or an error (a refusal) that is passed back as it is. A
    /// push rejected because someone else pushed first is re-read and
    /// decided again.
    pub fn update<E: From<ForgeError>>(
        &self,
        key: &str,
        message: &str,
        mut decide: impl FnMut(Option<&str>) -> std::result::Result<Option<Option<String>>, E>,
    ) -> std::result::Result<Written, E> {
        for attempt in 1..=ATTEMPTS {
            let tip = self.fetch()?;
            let current = self.read(tip.as_deref(), key)?;
            let Some(next) = decide(current.as_deref())? else {
                return Ok(Written::Unchanged);
            };
            let commit = self.commit(tip.as_deref(), key, next.as_deref(), message)?;
            match foremain_git::git(
                [
                    "push",
                    "-q",
                    &self.remote,
                    &format!("{commit}:refs/heads/{CLAIMS_BRANCH}"),
                ],
                Some(&self.dir),
                NET_TIMEOUT,
            ) {
                Outcome::Success(_) => return Ok(Written::Pushed(commit)),
                Outcome::Failed(o)
                    if attempt < ATTEMPTS
                        && ["rejected", "fetch first", "non-fast-forward", "stale info"]
                            .iter()
                            .any(|w| o.stderr.contains(w)) => {}
                o => {
                    return Err(fail(
                        format!("pushing the claim for {key} to {} failed", self.remote),
                        why(&o),
                        format!(
                            "check that you may push to {} (the claims branch is {CLAIMS_BRANCH}), then re-run",
                            self.remote
                        ),
                    )
                    .into());
                }
            }
        }
        Err(fail(
            format!("the claim for {key} kept changing under this push"),
            format!("{ATTEMPTS} pushes were rejected because others pushed first"),
            "re-run in a moment",
        )
        .into())
    }

    /// A commit on `tip` with `<key>.yaml` set to `text`, or removed.
    fn commit(
        &self,
        tip: Option<&str>,
        key: &str,
        text: Option<&str>,
        message: &str,
    ) -> Result<String> {
        let file = format!("{key}.yaml");
        let mut lines: Vec<String> = match tip {
            Some(t) => self
                .git(&["ls-tree", t], GIT_TIMEOUT)?
                .lines()
                .filter(|l| l.split_once('\t').is_none_or(|(_, n)| n != file))
                .map(str::to_owned)
                .collect(),
            None => Vec::new(),
        };
        if let Some(text) = text {
            let blob = self.git_in(&["hash-object", "-w", "--stdin"], text.as_bytes())?;
            lines.push(format!("100644 blob {}\t{file}", blob.trim()));
        }
        let mut listing = lines.join("\n");
        if !listing.is_empty() {
            listing.push('\n');
        }
        let tree = self.git_in(&["mktree"], listing.as_bytes())?;
        let mut args = vec!["commit-tree", tree.trim(), "-m", message];
        if let Some(t) = tip {
            args.extend(["-p", t]);
        }
        Ok(self.git(&args, GIT_TIMEOUT)?.trim().to_owned())
    }
}
