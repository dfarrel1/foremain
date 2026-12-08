//! The plain-git floor (design 21.4): a bare repository over SSH, or any
//! forge used only as a git remote. No pull requests, no forge reviews, no
//! branch protection. What replaces them:
//!
//! | Lost | Replacement here |
//! |---|---|
//! | Pull requests | The pushed branch, plus a [`ReviewRequest`] the caller posts on the bus |
//! | Reviews | `Reviewed-by:` trailers (shown, never counted) and signed notes under `refs/notes/review` |
//! | Required checks | Signed notes under `refs/notes/checks` |
//! | Branch protection | Not available: the SSH access list is the only gate |
//!
//! A note is one JSON line per result, signed with the person's own git SSH
//! signing key (`user.signingkey`, through `ssh-keygen -Y sign`) and checked
//! against the person's `gpg.ssh.allowedSignersFile`. foremAIn never reads
//! key material: `ssh-keygen` does, exactly as `git commit -S` would. A note
//! that does not verify is shown as unverified and never counted.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use foremain_git::Outcome;
use serde::{Deserialize, Serialize};

use crate::{
    Check, CheckState, Created, ErrorKind, Forge, ForgeError, Issue, Kind, MergedProof, NewPr, Op,
    Pr, PrQuery, PrState, Protection, Result, Review, ReviewRequest, ReviewState, Source,
    StateFilter, Support, short,
};

const GIT_TIMEOUT: Duration = Duration::from_secs(60);
const NET_TIMEOUT: Duration = Duration::from_secs(120);
const SIGN_TIMEOUT: Duration = Duration::from_secs(120);

/// Which notes ref.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum NoteKind {
    /// `refs/notes/review`.
    Review,
    /// `refs/notes/checks`.
    Checks,
}

impl NoteKind {
    /// The notes ref.
    pub fn local_ref(self) -> &'static str {
        match self {
            Self::Review => "refs/notes/review",
            Self::Checks => "refs/notes/checks",
        }
    }

    fn word(self) -> &'static str {
        match self {
            Self::Review => "review",
            Self::Checks => "checks",
        }
    }

    /// The `ssh-keygen -Y` namespace, so a review signature can never be
    /// replayed as a check result or as a commit signature.
    pub fn namespace(self) -> &'static str {
        match self {
            Self::Review => "foremain-review",
            Self::Checks => "foremain-checks",
        }
    }
}

/// One signed note line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteRecord {
    /// Always 1.
    pub v: u32,
    /// Which ref it belongs in.
    pub kind: NoteKind,
    /// The commit it is about.
    pub commit: String,
    /// A check's name; empty for a review.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// `approved`, `changes-requested`, `commented` for a review;
    /// `success`, `failure`, `pending`, `error`, `skipped` for a check.
    pub state: String,
    /// The signer's principal (their `user.email`), as listed in the
    /// allowed-signers file.
    pub by: String,
    /// Unix seconds when it was written; the latest per signer and name wins.
    pub at: u64,
    /// The armored SSH signature over [`NoteRecord::signed_text`].
    pub sig: String,
}

impl NoteRecord {
    /// The exact bytes the signature covers.
    pub fn signed_text(&self) -> String {
        format!(
            "foremain-note v{}\nkind {}\ncommit {}\nname {}\nstate {}\nby {}\nat {}\n",
            self.v,
            self.kind.word(),
            self.commit,
            self.name,
            self.state,
            self.by,
            self.at
        )
    }
}

/// The plain-git floor for one remote.
#[derive(Debug, Clone)]
pub struct PlainGit {
    dir: PathBuf,
    remote: String,
    trunk: String,
}

static TMP_SEQ: AtomicU32 = AtomicU32::new(0);

fn fail(what: impl Into<String>, why: impl Into<String>, fix: impl Into<String>) -> ForgeError {
    ForgeError::new(ErrorKind::Failed, what, why, fix)
}

fn describe(o: &Outcome) -> String {
    match o {
        Outcome::Success(_) => "succeeded".into(),
        Outcome::Failed(out) => {
            let e = out.stderr.trim();
            e.lines().next().unwrap_or("failed").to_owned()
        }
        Outcome::NotFound => "program not found on PATH".into(),
        Outcome::TimedOut(d) => format!("timed out after {}s", d.as_secs()),
        Outcome::Error(e) => e.to_string(),
    }
}

impl PlainGit {
    /// The floor for `remote` of the repository at `dir`, trunk `trunk`.
    pub fn new(dir: &Path, remote: &str, trunk: &str) -> Self {
        Self {
            dir: dir.to_path_buf(),
            remote: remote.to_owned(),
            trunk: trunk.to_owned(),
        }
    }

    fn git_t(&self, args: &[&str], t: Duration) -> Result<String> {
        match foremain_git::git(args, Some(&self.dir), t) {
            Outcome::Success(o) => Ok(o.stdout),
            other => Err(fail(
                format!("git {} failed", args.first().copied().unwrap_or("")),
                describe(&other),
                "run the git command by hand in the repository and fix what it reports",
            )),
        }
    }

    fn git(&self, args: &[&str]) -> Result<String> {
        self.git_t(args, GIT_TIMEOUT)
    }

    fn config(&self, key: &str) -> Option<String> {
        match foremain_git::git(
            ["config", "--get", "--path", key],
            Some(&self.dir),
            GIT_TIMEOUT,
        ) {
            Outcome::Success(o) => Some(o.stdout.trim().to_owned()).filter(|s| !s.is_empty()),
            _ => None,
        }
    }

    fn scratch(&self) -> Result<PathBuf> {
        let common = self.git(&["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
        let d = PathBuf::from(common.trim()).join("foremain");
        fs::create_dir_all(&d).map_err(|e| {
            fail(
                "could not create a scratch directory",
                e.to_string(),
                format!("check permissions on {}", d.display()),
            )
        })?;
        Ok(d)
    }

    fn tmp_file(&self, ext: &str, data: &[u8]) -> Result<PathBuf> {
        let n = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let p = self
            .scratch()?
            .join(format!("tmp-{}-{n}.{ext}", std::process::id()));
        fs::write(&p, data).map_err(|e| {
            fail(
                "could not write a scratch file",
                e.to_string(),
                format!("check permissions on {}", p.display()),
            )
        })?;
        Ok(p)
    }

    /// The remote's branches and their tips.
    fn remote_heads(&self) -> Result<Vec<(String, String)>> {
        let out = self.git_t(&["ls-remote", "--heads", &self.remote], NET_TIMEOUT)?;
        Ok(out
            .lines()
            .filter_map(|l| {
                let (sha, r) = l.split_once('\t')?;
                Some((r.strip_prefix("refs/heads/")?.to_owned(), sha.to_owned()))
            })
            .collect())
    }

    fn fetched_ref(&self, kind: NoteKind) -> String {
        format!("refs/notes/foremain-remote/{}/{}", self.remote, kind.word())
    }

    /// Fetch the remote's notes into a separate ref (never over the local
    /// one). A remote without the ref is not an error.
    pub fn fetch_notes(&self, kind: NoteKind) -> Result<bool> {
        let spec = format!("+{}:{}", kind.local_ref(), self.fetched_ref(kind));
        let heads = self.git_t(&["ls-remote", &self.remote, kind.local_ref()], NET_TIMEOUT)?;
        if heads.trim().is_empty() {
            return Ok(false);
        }
        self.git_t(&["fetch", "--quiet", &self.remote, &spec], NET_TIMEOUT)?;
        Ok(true)
    }

    fn note_lines(&self, notes_ref: &str, commit: &str) -> Result<Vec<String>> {
        match foremain_git::git(
            ["notes", "--ref", notes_ref, "show", commit],
            Some(&self.dir),
            GIT_TIMEOUT,
        ) {
            Outcome::Success(o) => Ok(o
                .stdout
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_owned)
                .collect()),
            Outcome::Failed(o) if o.stderr.contains("no note found") => Ok(Vec::new()),
            // A notes ref that does not exist yet has no notes.
            Outcome::Failed(o) if o.stderr.contains("not a valid") || o.stderr.contains("bad") => {
                Ok(Vec::new())
            }
            other => Err(fail(
                format!("git notes show {}", short(commit)),
                describe(&other),
                "run the git command by hand and fix what it reports",
            )),
        }
    }

    /// Every note record on `commit`, local and fetched, each with whether
    /// its signature verified.
    pub fn read_notes(&self, kind: NoteKind, commit: &str) -> Result<Vec<(NoteRecord, bool)>> {
        let _ = self.fetch_notes(kind);
        let mut lines = BTreeSet::new();
        for r in [kind.local_ref().to_owned(), self.fetched_ref(kind)] {
            lines.extend(self.note_lines(&r, commit)?);
        }
        let allowed = self.config("gpg.ssh.allowedSignersFile");
        let mut out = Vec::new();
        for l in lines {
            let Ok(rec) = serde_json::from_str::<NoteRecord>(&l) else {
                continue;
            };
            if rec.kind != kind || rec.commit != commit {
                // A note copied onto another commit is not about this one.
                continue;
            }
            let ok = match &allowed {
                Some(a) => self.verify(&rec, Path::new(a))?,
                None => false,
            };
            out.push((rec, ok));
        }
        Ok(out)
    }

    fn verify(&self, rec: &NoteRecord, allowed: &Path) -> Result<bool> {
        let sig = self.tmp_file("sig", rec.sig.as_bytes())?;
        let allowed_s = allowed.to_string_lossy().into_owned();
        let sig_s = sig.to_string_lossy().into_owned();
        let o = foremain_git::run_input(
            "ssh-keygen",
            [
                "-Y",
                "verify",
                "-f",
                &allowed_s,
                "-I",
                &rec.by,
                "-n",
                rec.kind.namespace(),
                "-s",
                &sig_s,
            ],
            Some(&self.dir),
            &[],
            rec.signed_text().as_bytes(),
            SIGN_TIMEOUT,
        );
        let _ = fs::remove_file(&sig);
        match o {
            Outcome::Success(_) => Ok(true),
            Outcome::Failed(_) => Ok(false),
            other => Err(fail(
                "ssh-keygen -Y verify could not run",
                describe(&other),
                "install OpenSSH 8.2 or later",
            )),
        }
    }

    /// Sign and add a note to the local notes ref. `now` is Unix seconds.
    pub fn add_note(
        &self,
        kind: NoteKind,
        commit: &str,
        name: &str,
        state: &str,
        now: u64,
    ) -> Result<NoteRecord> {
        let commit = self
            .git(&["rev-parse", "--verify", &format!("{commit}^{{commit}}")])?
            .trim()
            .to_owned();
        let by = self.config("user.email").ok_or_else(|| {
            fail(
                "no user.email in git config",
                "a signed note names its signer by the principal in the allowed-signers file",
                "git config user.email <the address listed for your key in allowed_signers>",
            )
        })?;
        let key = self.config("user.signingkey").ok_or_else(|| {
            fail(
                "no user.signingkey in git config",
                "notes are signed with your own git SSH signing key",
                "git config user.signingkey <path to your SSH key, or key::ssh-ed25519 ...>; git config gpg.format ssh",
            )
        })?;
        let key_file = if let Some(lit) = key.strip_prefix("key::") {
            Some(self.tmp_file("pub", format!("{lit}\n").as_bytes())?)
        } else if key.starts_with("ssh-") || key.starts_with("ecdsa-") || key.starts_with("sk-") {
            Some(self.tmp_file("pub", format!("{key}\n").as_bytes())?)
        } else {
            None
        };
        let key_path = key_file
            .as_ref()
            .map_or_else(|| key.clone(), |p| p.to_string_lossy().into_owned());
        let mut rec = NoteRecord {
            v: 1,
            kind,
            commit,
            name: name.to_owned(),
            state: state.to_owned(),
            by,
            at: now,
            sig: String::new(),
        };
        let o = foremain_git::run_input(
            "ssh-keygen",
            ["-q", "-Y", "sign", "-n", kind.namespace(), "-f", &key_path],
            Some(&self.dir),
            &[],
            rec.signed_text().as_bytes(),
            SIGN_TIMEOUT,
        );
        if let Some(p) = key_file {
            let _ = fs::remove_file(p);
        }
        rec.sig = match o {
            Outcome::Success(out) if out.stdout.contains("BEGIN SSH SIGNATURE") => out.stdout,
            other => {
                return Err(fail(
                    "ssh-keygen -Y sign did not sign the note",
                    describe(&other),
                    "check that user.signingkey names a key ssh-keygen can use (or that your ssh agent holds it)",
                ));
            }
        };
        let line = serde_json::to_string(&rec)
            .map_err(|e| fail("could not encode the note", e.to_string(), "report this"))?;
        self.git(&[
            "notes",
            "--ref",
            kind.local_ref(),
            "append",
            "-m",
            &line,
            &rec.commit,
        ])?;
        Ok(rec)
    }

    /// Push the local notes ref; when the remote moved, fetch and merge its
    /// notes (line union, `cat_sort_uniq`) and push again.
    pub fn push_notes(&self, kind: NoteKind) -> Result<()> {
        let spec = format!("{0}:{0}", kind.local_ref());
        if foremain_git::git(
            ["push", "--quiet", &self.remote, &spec],
            Some(&self.dir),
            NET_TIMEOUT,
        )
        .is_success()
        {
            return Ok(());
        }
        if self.fetch_notes(kind)? {
            self.git(&[
                "notes",
                "--ref",
                kind.local_ref(),
                "merge",
                "--quiet",
                "-s",
                "cat_sort_uniq",
                &self.fetched_ref(kind),
            ])?;
        }
        self.git_t(&["push", "--quiet", &self.remote, &spec], NET_TIMEOUT)?;
        Ok(())
    }

    /// `Reviewed-by:` trailers on the commits of `head` not on the remote's
    /// trunk.
    fn trailers(&self, head: &str) -> Result<Vec<Review>> {
        let base = format!("refs/remotes/{}/{}", self.remote, self.trunk);
        let have_base = foremain_git::git(
            ["rev-parse", "--verify", "--quiet", &base],
            Some(&self.dir),
            GIT_TIMEOUT,
        )
        .is_success();
        let range = if have_base {
            format!("{base}..{head}")
        } else {
            head.to_owned()
        };
        let out = self.git(&[
            "log",
            "--format=%H%x00%(trailers:key=Reviewed-by,valueonly,separator=%x01)",
            &range,
        ])?;
        let mut v = Vec::new();
        for l in out.lines() {
            let Some((sha, who)) = l.split_once('\0') else {
                continue;
            };
            for w in who.split('\u{1}').map(str::trim).filter(|w| !w.is_empty()) {
                v.push(Review {
                    author: w.to_owned(),
                    state: ReviewState::Approved,
                    commit: Some(sha.to_owned()),
                    source: Source::Trailer,
                });
            }
        }
        Ok(v)
    }
}

/// The latest record per (signer, name), so a later result replaces an
/// earlier one from the same signer.
fn latest(recs: Vec<(NoteRecord, bool)>) -> Vec<(NoteRecord, bool)> {
    let mut m: BTreeMap<(String, String), (NoteRecord, bool)> = BTreeMap::new();
    for (r, ok) in recs {
        let k = (r.by.clone(), r.name.clone());
        // A verified record is never replaced by an unverified one.
        match m.get(&k) {
            Some((old, old_ok)) if (*old_ok && !ok) || (old.at > r.at && (*old_ok || !ok)) => {}
            _ => {
                m.insert(k, (r, ok));
            }
        }
    }
    m.into_values().collect()
}

impl Forge for PlainGit {
    fn kind(&self) -> Kind {
        Kind::Git
    }

    fn target(&self) -> String {
        format!("remote {}", self.remote)
    }

    fn support(&self, op: Op) -> Support {
        match op {
            Op::PrCreate => Support::Degraded("branch push plus a review-request bus event"),
            Op::PrList => Support::Degraded("pushed branches stand in for open pull requests"),
            Op::ReviewsList => Support::Degraded(
                "Reviewed-by: trailers (shown, not counted) and signed notes in refs/notes/review",
            ),
            Op::ReviewsRequest => Support::Unavailable(
                "ask with a bus event: foremain bus post info --to <session> \"review requested\"",
            ),
            Op::ChecksList => Support::Degraded("signed check notes in refs/notes/checks"),
            Op::PrGet => Support::Unavailable("no pull request numbers without a forge"),
            Op::MergedProof => Support::Unavailable("not applicable: merge proof is by patch id"),
            Op::PrAutomerge => Support::Unavailable(
                "no merge queue without a forge; merge-train holds the merge slot",
            ),
            Op::ProtectionGet => Support::Unavailable("the SSH access list is the only gate"),
            Op::IssuesGet | Op::IssuesList | Op::IssuesComment => {
                Support::Unavailable("track records only")
            }
            Op::IssuesAssign => Support::Unavailable(
                "claims are claim files on the foremain/claims branch: foremain issue take",
            ),
            Op::EventsPoll => Support::Unavailable("designed, not built (polling of refs)"),
            Op::IdentityLogin => Support::Unavailable("no forge login; the signer is user.email"),
            Op::OrgMember => Support::Unavailable("no organization without a forge"),
            Op::SigningKeys => Support::Unavailable("no published keys without a forge"),
        }
    }

    fn pr_create(&self, new: &NewPr) -> Result<Created> {
        let heads = self.remote_heads()?;
        let Some((_, sha)) = heads.iter().find(|(b, _)| b == &new.head) else {
            return Err(ForgeError::new(
                ErrorKind::NotFound,
                format!("branch {} is not on remote {}", new.head, self.remote),
                "a plain-git review request points at a pushed branch",
                format!("git push {} {}", self.remote, new.head),
            ));
        };
        Ok(Created::ReviewRequest(ReviewRequest {
            remote: self.remote.clone(),
            head: new.head.clone(),
            head_sha: sha.clone(),
            base: new.base.clone(),
            title: new.title.clone(),
            body: new.body.clone(),
        }))
    }

    fn pr_list(&self, q: &PrQuery) -> Result<Vec<Pr>> {
        if !matches!(q.state, StateFilter::Open | StateFilter::All) {
            return Err(ForgeError::unsupported(
                Kind::Git,
                Op::PrList,
                "plain git cannot tell merged or closed branches from open ones; merge proof is by patch id",
            ));
        }
        if q.mine {
            return Err(ForgeError::unsupported(
                Kind::Git,
                Op::PrList,
                "plain git records no branch owner",
            ));
        }
        let mut out: Vec<Pr> = self
            .remote_heads()?
            .into_iter()
            .filter(|(b, _)| b != &self.trunk)
            .filter(|(b, _)| q.head.as_ref().is_none_or(|h| h == b))
            .map(|(b, sha)| Pr {
                number: 0,
                title: b.clone(),
                state: PrState::Open,
                head: b,
                head_sha: Some(sha),
                base: self.trunk.clone(),
                url: None,
                author: None,
                mergeable: None,
                merge_commit: None,
            })
            .collect();
        out.truncate(q.limit as usize);
        Ok(out)
    }

    fn pr_get(&self, _number: u64) -> Result<Pr> {
        Err(ForgeError::unsupported(
            Kind::Git,
            Op::PrGet,
            "no pull request numbers without a forge",
        ))
    }

    fn merged_proof(&self, _branch: &str, _tip: Option<&str>) -> Result<Option<MergedProof>> {
        Err(ForgeError::unsupported(
            Kind::Git,
            Op::MergedProof,
            "merge proof on plain git is the patch-id check `track release` already runs",
        ))
    }

    fn reviews_list(&self, pr: &Pr) -> Result<Vec<Review>> {
        let Some(sha) = pr.head_sha.as_deref() else {
            return Err(fail(
                "no head commit to read reviews for",
                "plain-git reviews are notes on the branch tip",
                format!("git push {} {}", self.remote, pr.head),
            ));
        };
        let mut v = self.trailers(sha)?;
        for (r, ok) in latest(self.read_notes(NoteKind::Review, sha)?) {
            let Some(state) = ReviewState::parse(&r.state) else {
                continue;
            };
            v.push(Review {
                author: r.by,
                state,
                commit: Some(r.commit),
                source: if ok {
                    Source::SignedNote
                } else {
                    Source::UnverifiedNote
                },
            });
        }
        Ok(v)
    }

    fn pr_automerge(&self, _pr: &Pr, _method: Option<&str>) -> Result<()> {
        Err(ForgeError::unsupported(
            Kind::Git,
            Op::PrAutomerge,
            "plain git has no merge queue: merge with the merge-train skill's bus merge slot",
        ))
    }

    fn reviews_request(&self, _pr: &Pr, _reviewer: &str) -> Result<()> {
        Err(ForgeError::unsupported(
            Kind::Git,
            Op::ReviewsRequest,
            "plain git asks for a review with a bus event: `foremain bus post info --to <session> \"review requested ...\"`",
        ))
    }

    fn checks_list(&self, commit: &str, _base: Option<&str>) -> Result<Vec<Check>> {
        let commit = self
            .git(&["rev-parse", "--verify", &format!("{commit}^{{commit}}")])?
            .trim()
            .to_owned();
        // Latest per check name, from verified signers first.
        let mut by_name: BTreeMap<String, Check> = BTreeMap::new();
        let mut recs = latest(self.read_notes(NoteKind::Checks, &commit)?);
        recs.sort_by_key(|(r, ok)| (*ok, r.at));
        for (r, ok) in recs {
            let state = CheckState::parse(&r.state).unwrap_or(CheckState::Error);
            by_name.insert(
                r.name.clone(),
                Check {
                    name: r.name,
                    state,
                    required: false,
                    source: if ok {
                        Source::SignedNote
                    } else {
                        Source::UnverifiedNote
                    },
                },
            );
        }
        Ok(by_name.into_values().collect())
    }

    fn protection_get(&self, _branch: &str) -> Result<Protection> {
        Err(ForgeError::unsupported(
            Kind::Git,
            Op::ProtectionGet,
            "plain git has no branch protection; the SSH access list is the only gate",
        ))
    }

    fn issues_get(&self, _number: u64) -> Result<Issue> {
        Err(ForgeError::unsupported(
            Kind::Git,
            Op::IssuesGet,
            "track records stand in for issues",
        ))
    }

    fn issues_list(&self, _state: &str, _limit: u32) -> Result<Vec<Issue>> {
        Err(ForgeError::unsupported(
            Kind::Git,
            Op::IssuesList,
            "track records stand in for issues",
        ))
    }

    fn issues_comment(&self, _number: u64, _body: &str) -> Result<()> {
        Err(ForgeError::unsupported(
            Kind::Git,
            Op::IssuesComment,
            "track records stand in for issues",
        ))
    }

    fn issues_assign(&self, _number: u64, _logins: &[&str]) -> Result<()> {
        Err(ForgeError::unsupported(
            Kind::Git,
            Op::IssuesAssign,
            "claims live in claim files on the foremain/claims branch; foremain issue take writes them",
        ))
    }

    fn identity_login(&self) -> Result<String> {
        Err(ForgeError::unsupported(
            Kind::Git,
            Op::IdentityLogin,
            "no forge login; notes name user.email",
        ))
    }

    fn org_member(&self, _org: &str, _login: &str) -> Result<bool> {
        Err(ForgeError::unsupported(
            Kind::Git,
            Op::OrgMember,
            "no organization without a forge",
        ))
    }

    fn signing_keys(&self, _login: &str) -> Result<Vec<String>> {
        Err(ForgeError::unsupported(
            Kind::Git,
            Op::SigningKeys,
            "no published keys without a forge",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(by: &str, name: &str, at: u64) -> NoteRecord {
        NoteRecord {
            v: 1,
            kind: NoteKind::Checks,
            commit: "c".into(),
            name: name.into(),
            state: "success".into(),
            by: by.into(),
            at,
            sig: String::new(),
        }
    }

    #[test]
    fn latest_per_signer_and_name_and_verified_wins() {
        let out = latest(vec![
            (rec("a", "ci", 1), true),
            (rec("a", "ci", 3), true),
            (rec("a", "ci", 5), false),
            (rec("b", "ci", 2), false),
        ]);
        assert_eq!(out.len(), 2);
        let a = out.iter().find(|(r, _)| r.by == "a").unwrap();
        assert_eq!(
            (a.0.at, a.1),
            (3, true),
            "an unverified later line does not replace a verified one"
        );
    }

    #[test]
    fn signed_text_covers_every_field() {
        let r = rec("a@example.com", "ci", 7);
        let t = r.signed_text();
        for part in [
            "kind checks",
            "commit c",
            "name ci",
            "state success",
            "by a@example.com",
            "at 7",
        ] {
            assert!(t.contains(part), "{t}");
        }
    }
}
