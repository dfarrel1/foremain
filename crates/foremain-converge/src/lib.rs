//! Pull-based convergence (design section 22, trust rules in 14.6).
//!
//! This machine follows one desired-state repo. A run fetches it into a
//! private cache, verifies every commit since the last applied one with
//! `git verify-commit` against the allowed signers trusted at that commit's
//! parent, renders the managed entries from the verified commit, and
//! compares them with what was last applied and what is on disk. Without
//! `apply` nothing is written but this module's own state. Drift (a managed
//! file changed on disk since it was applied) is reported and never
//! overwritten unless the person asks with `fix_drift`. Files foremAIn did
//! not write are never touched.
//!
//! The decisions (parse, layering, plan, diff) are in
//! `foremain_core::converge`; this crate runs `git` and touches files.

pub mod peripheral;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use foremain_core::converge::{
    self as model, Action, ConvergeConfig, ConvergeState, Desired, STATE_FILE, Step,
};
use foremain_core::schema::Versioned;
use foremain_core::time::Timestamp;
use foremain_git::Outcome;
use serde::Serialize;

const GIT_TIMEOUT: Duration = Duration::from_secs(60);
const FETCH_TIMEOUT: Duration = Duration::from_secs(120);
const AUDIT_CAP: u64 = 256 * 1024;
const FETCHED_REF: &str = "refs/foremain/fetched";

/// Where convergence keeps its files.
#[derive(Debug, Clone)]
pub struct Paths {
    /// `${XDG_CONFIG_HOME}/foremain`.
    pub config: PathBuf,
    /// `${XDG_STATE_HOME}/foremain`.
    pub state: PathBuf,
}

impl Paths {
    /// `converge/config.json` (`converge-config.v1`).
    pub fn config_file(&self) -> PathBuf {
        self.config.join("converge/config.json")
    }
    /// The out-of-band first allowed-signers list.
    pub fn trust_root(&self) -> PathBuf {
        self.config.join("converge/trust-root.allowed_signers")
    }
    /// Where managed entries are written.
    pub fn managed_root(&self) -> PathBuf {
        self.config.join("converged")
    }
    /// `converge/state.json` (`converge-state.v1`).
    pub fn state_file(&self) -> PathBuf {
        self.state.join("converge/state.json")
    }
    /// The private bare clone of the state repo.
    pub fn cache(&self) -> PathBuf {
        self.state.join("converge/cache.git")
    }
    /// One JSON line per init, apply, refusal, drift and offline run.
    pub fn audit(&self) -> PathBuf {
        self.state.join("converge/audit.log")
    }
    fn signers_dir(&self) -> PathBuf {
        self.state.join("converge/signers")
    }
    fn lock(&self) -> PathBuf {
        self.state.join("converge/run.lock")
    }
}

/// A refusal: what, why, and the command that fixes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// What was refused.
    pub what: String,
    /// Why.
    pub why: String,
    /// The fix.
    pub fix: String,
}

impl Refusal {
    fn new(what: impl Into<String>, why: impl Into<String>, fix: impl Into<String>) -> Self {
        Self {
            what: what.into(),
            why: why.into(),
            fix: fix.into(),
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}\n  why: {}\n  fix: {}", self.what, self.why, self.fix)
    }
}

const NOT_INIT_FIX: &str = "foremain converge init <repo> --signers <allowed_signers file>";

fn io_refusal(what: &str, path: &Path, e: &std::io::Error) -> Refusal {
    Refusal::new(
        format!("could not {what} {}", path.display()),
        e.to_string(),
        "fix the permissions or free space it names, then re-run",
    )
}

fn mkdirs(p: &Path) -> std::io::Result<()> {
    let mut b = fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(p)
}

/// Write a file atomically (temporary file, then rename), mode 0600, its
/// directory created with mode 0700.
fn write_atomic(p: &Path, data: &[u8]) -> Result<(), Refusal> {
    let dir = p.parent().unwrap_or(Path::new("."));
    mkdirs(dir).map_err(|e| io_refusal("create", dir, &e))?;
    let name = p
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let tmp = dir.join(format!(".{name}.foremain-tmp"));
    let _ = fs::remove_file(&tmp);
    let mut o = OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let mut f = o.open(&tmp).map_err(|e| io_refusal("create", &tmp, &e))?;
    f.write_all(data)
        .and_then(|()| f.sync_all())
        .map_err(|e| io_refusal("write", &tmp, &e))?;
    drop(f);
    fs::rename(&tmp, p).map_err(|e| io_refusal("replace", p, &e))
}

fn rfc3339(unix: i64) -> String {
    Timestamp::from_unix(unix).rfc3339_seconds()
}

fn short(sha: &str) -> &str {
    sha.get(..12).unwrap_or(sha)
}

/// A rough age for people: `3d 4h`, `2h 5m`, `40s`.
pub fn age(from_rfc3339: &str, now: i64) -> String {
    let Some(t) = Timestamp::parse(from_rfc3339) else {
        return "unknown".into();
    };
    let s = (now - t.sort_key().0).max(0);
    match s {
        s if s >= 86_400 => format!("{}d {}h", s / 86_400, s % 86_400 / 3600),
        s if s >= 3600 => format!("{}h {}m", s / 3600, s % 3600 / 60),
        s if s >= 60 => format!("{}m", s / 60),
        s => format!("{s}s"),
    }
}

fn audit(p: &Paths, now: i64, event: &str, commit: Option<&str>, detail: &str) {
    let path = p.audit();
    if mkdirs(path.parent().unwrap_or(Path::new("."))).is_err() {
        return;
    }
    if fs::metadata(&path).is_ok_and(|m| m.len() > AUDIT_CAP)
        && let Ok(text) = fs::read_to_string(&path)
    {
        let keep = text.len() / 2;
        let cut = text[keep..].find('\n').map_or(text.len(), |i| keep + i + 1);
        let _ = write_atomic(&path, &text.as_bytes()[cut..]);
    }
    let line = serde_json::json!({
        "time": rfc3339(now),
        "event": event,
        "commit": commit,
        "detail": detail,
    });
    let mut o = OpenOptions::new();
    o.append(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    if let Ok(mut f) = o.open(&path) {
        let _ = writeln!(f, "{line}");
    }
}

/// Holds the run lock until dropped: an OS file lock, released when the
/// process exits however it exits, so a run that died never blocks the next.
#[derive(Debug)]
struct Lock {
    _file: fs::File,
}

fn lock(p: &Paths) -> Result<Lock, Refusal> {
    let path = p.lock();
    let dir = path.parent().unwrap_or(Path::new("."));
    mkdirs(dir).map_err(|e| io_refusal("create", dir, &e))?;
    let mut o = OpenOptions::new();
    o.write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let f = o.open(&path).map_err(|e| io_refusal("create", &path, &e))?;
    match f.try_lock() {
        Ok(()) => Ok(Lock { _file: f }),
        Err(fs::TryLockError::WouldBlock) => Err(Refusal::new(
            "another foremain converge run is in progress",
            format!("{} is locked by a running process", path.display()),
            "wait for it to finish and re-run",
        )),
        Err(fs::TryLockError::Error(e)) => Err(io_refusal("lock", &path, &e)),
    }
}

fn read_config(p: &Paths) -> Result<ConvergeConfig, Refusal> {
    let path = p.config_file();
    let text = match fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(Refusal::new(
                "this machine follows no desired-state repo",
                format!("{} does not exist", path.display()),
                NOT_INIT_FIX,
            ));
        }
        Err(e) => return Err(io_refusal("read", &path, &e)),
    };
    let c: ConvergeConfig = serde_json::from_str(&text).map_err(|e| {
        Refusal::new(
            format!("{} does not parse", path.display()),
            e.to_string(),
            format!("{NOT_INIT_FIX} --replace"),
        )
    })?;
    Ok(c)
}

/// Read the convergence state; a missing file is an empty state.
pub fn read_state(p: &Paths) -> Result<ConvergeState, Refusal> {
    let path = p.state_file();
    match fs::read_to_string(&path) {
        Ok(t) => serde_json::from_str(&t).map_err(|e| {
            Refusal::new(
                format!("{} does not parse", path.display()),
                e.to_string(),
                "move it aside and re-run `foremain converge`; managed files written before are then reported as conflicts, never overwritten",
            )
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(ConvergeState {
            schema_version: <ConvergeState as Versioned>::VERSION,
            ..ConvergeState::default()
        }),
        Err(e) => Err(io_refusal("read", &path, &e)),
    }
}

fn write_state(p: &Paths, s: &ConvergeState) -> Result<(), Refusal> {
    let mut text = serde_json::to_string_pretty(s).unwrap_or_default();
    text.push('\n');
    write_atomic(&p.state_file(), text.as_bytes())
}

/// True when `repo` names something on this machine rather than a URL.
fn is_local(repo: &str) -> bool {
    let scp_like = repo
        .find(':')
        .is_some_and(|c| !repo[..c].contains('/') && c > 1);
    !(repo.contains("://") || scp_like)
}

/// `foremain converge init`: point this machine at a desired-state repo and
/// set its first trust root from a file that came out of band.
pub fn init(
    p: &Paths,
    repo: &str,
    signers: &Path,
    branch: &str,
    machine: &str,
    replace: bool,
    now: i64,
) -> Result<String, Refusal> {
    let repo = if is_local(repo) {
        fs::canonicalize(repo)
            .map_err(|e| {
                Refusal::new(
                    format!("the state repo {repo} cannot be found"),
                    e.to_string(),
                    "give a URL, or the path of an existing repository",
                )
            })?
            .to_string_lossy()
            .into_owned()
    } else {
        repo.to_owned()
    };
    if !model::name_ok(machine) {
        return Err(Refusal::new(
            format!("machine name {machine:?} is not usable"),
            "it picks machines/<machine>.yaml, so only letters, digits, '.', '_' and '-' are allowed",
            format!("{NOT_INIT_FIX} --machine <name>"),
        ));
    }
    if branch.is_empty() || branch.starts_with('-') || branch.contains("..") {
        return Err(Refusal::new(
            format!("branch {branch:?} is not usable"),
            "it must be a branch name, or HEAD for the repo's default branch",
            format!("{NOT_INIT_FIX} --branch main"),
        ));
    }
    let text = fs::read_to_string(signers).map_err(|e| io_refusal("read", signers, &e))?;
    let list = model::parse_allowed_signers(&text).map_err(|e| {
        Refusal::new(
            format!("{} is not an allowed-signers file", signers.display()),
            e,
            "give a file in git's allowed-signers format: `<email> ssh-ed25519 <key>` per line",
        )
    })?;
    if p.config_file().exists() && !replace {
        let old = read_config(p).map_or_default(|c| c.repo);
        return Err(Refusal::new(
            "this machine already follows a desired-state repo",
            format!(
                "{} names {old}; replacing it replaces the trust root",
                p.config_file().display()
            ),
            format!("{NOT_INIT_FIX} --replace"),
        ));
    }
    let cfg = ConvergeConfig {
        schema_version: <ConvergeConfig as Versioned>::VERSION,
        repo: repo.clone(),
        branch: branch.to_owned(),
        machine: machine.to_owned(),
    };
    write_atomic(&p.trust_root(), text.as_bytes())?;
    let mut cfg_text = serde_json::to_string_pretty(&cfg).unwrap_or_default();
    cfg_text.push('\n');
    write_atomic(&p.config_file(), cfg_text.as_bytes())?;
    let mut state = read_state(p)?;
    if state.repo != repo {
        // Managed entries stay managed; the applied commit belonged to
        // another repo's history, so the next run verifies from the start.
        state.applied_commit = None;
        state.applied_at = None;
        state.held_to = None;
    }
    state.repo.clone_from(&repo);
    state.schema_version = <ConvergeState as Versioned>::VERSION;
    write_state(p, &state)?;
    audit(
        p,
        now,
        "init",
        None,
        &format!("{repo} branch {branch}, {} signer(s)", list.len()),
    );
    Ok(format!(
        "converge: this machine ({machine}) follows {repo} ({branch}); trust root: {} signer(s) from {}\n  next: `foremain converge` shows the plan; `foremain converge --apply` applies it",
        list.len(),
        signers.display()
    ))
}

/// Run git on the private cache, naming it with `--git-dir` and with the
/// repository-locating variables removed: a `GIT_DIR` or `GIT_WORK_TREE`
/// inherited from the caller (a git hook sets them) would otherwise point git
/// at another repository, or break a fetch from a local path.
fn cache_git<'a>(cache: &Path, args: impl IntoIterator<Item = &'a str>, t: Duration) -> Outcome {
    let mut all = vec![format!("--git-dir={}", cache.display())];
    all.extend(args.into_iter().map(str::to_owned));
    foremain_git::git_isolated(all, Some(cache), t)
}

fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    git_t(dir, args, GIT_TIMEOUT)
}

fn git_t(dir: &Path, args: &[&str], t: Duration) -> Result<String, String> {
    match cache_git(dir, args.iter().copied(), t) {
        Outcome::Success(o) => Ok(o.stdout),
        Outcome::Failed(o) => Err(o
            .stderr
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("failed")
            .trim()
            .to_owned()),
        Outcome::NotFound => Err("git not found on PATH".into()),
        Outcome::TimedOut(d) => Err(format!("timed out after {}s", d.as_secs())),
        Outcome::Error(e) => Err(e.to_string()),
    }
}

fn is_ancestor(cache: &Path, a: &str, b: &str) -> Result<bool, String> {
    match cache_git(cache, ["merge-base", "--is-ancestor", a, b], GIT_TIMEOUT) {
        Outcome::Success(_) => Ok(true),
        Outcome::Failed(o) if o.code == Some(1) => Ok(false),
        Outcome::Failed(o) => Err(o.stderr.trim().to_owned()),
        Outcome::NotFound => Err("git not found on PATH".into()),
        Outcome::TimedOut(d) => Err(format!("timed out after {}s", d.as_secs())),
        Outcome::Error(e) => Err(e.to_string()),
    }
}

fn fetch(p: &Paths, cfg: &ConvergeConfig) -> Result<String, String> {
    let cache = p.cache();
    if !cache.join("HEAD").exists() {
        mkdirs(&cache).map_err(|e| e.to_string())?;
        git(&cache, &["init", "--quiet", "--bare"])?;
    }
    let spec = format!("+{}:{FETCHED_REF}", cfg.branch);
    git_t(
        &cache,
        &["fetch", "--quiet", "--no-tags", "--", &cfg.repo, &spec],
        FETCH_TIMEOUT,
    )?;
    Ok(git(&cache, &["rev-parse", "--verify", FETCHED_REF])?
        .trim()
        .to_owned())
}

fn file_at(cache: &Path, commit: &str, path: &str) -> Result<Option<String>, String> {
    let spec = format!("{commit}:{path}");
    match cache_git(cache, ["cat-file", "-e", spec.as_str()], GIT_TIMEOUT) {
        Outcome::Success(_) => git(cache, &["cat-file", "blob", &spec]).map(Some),
        Outcome::Failed(_) => Ok(None),
        other => Err(format!("git cat-file: {other:?}")),
    }
}

/// The allowed-signers text trusted for commits whose parent is `parent`.
fn signers_at(cache: &Path, parent: &str) -> Result<String, String> {
    let state = file_at(cache, parent, STATE_FILE)?;
    let path =
        model::signers_path(state.as_deref()).map_err(|e| format!("{e} (at {})", short(parent)))?;
    match file_at(cache, parent, &path)? {
        Some(t) => Ok(t),
        None => Err(format!(
            "{path} is missing at {}, so nobody may sign its children",
            short(parent)
        )),
    }
}

fn subject(cache: &Path, c: &str) -> String {
    git(cache, &["log", "-1", "--format=%s", c]).map_or_default(|s| s.trim().to_owned())
}

/// Verify every commit reachable from `target` and not from `from` (all of
/// `target`'s history when `from` is `None`), parents first. Each commit is
/// checked against the allowed signers at each of its parents, or against
/// the trust root for a root commit. Returns how many were checked.
fn verify_one(cache: &Path, commit: &str, signers: &Path) -> Result<(), String> {
    // `git verify-commit` checks an OpenPGP or X.509 signature against the
    // machine's keyrings, not the allowed signers, so only SSH signatures are
    // accepted, and the other verifiers are switched off for the call.
    let object = git(cache, &["cat-file", "commit", commit])
        .map_err(|e| format!("could not read the commit: {e}"))?;
    match model::signature_kind(&object) {
        model::SignatureKind::Unsigned => return Err("the commit is not signed".to_owned()),
        model::SignatureKind::Other => {
            return Err(
                "it carries an OpenPGP or X.509 signature; only SSH signatures listed in the allowed signers are accepted"
                    .to_owned(),
            );
        }
        model::SignatureKind::Ssh => {}
    }
    let allowed = format!("gpg.ssh.allowedSignersFile={}", signers.display());
    match cache_git(
        cache,
        [
            "-c",
            "gpg.openpgp.program=false",
            "-c",
            "gpg.x509.program=false",
            "-c",
            allowed.as_str(),
            "verify-commit",
            commit,
        ],
        GIT_TIMEOUT,
    ) {
        Outcome::Success(_) => Ok(()),
        Outcome::Failed(o) => {
            let err = o.stderr.to_lowercase();
            Err(if err.trim().is_empty() || err.contains("no signature") {
                "the commit is not signed".to_owned()
            } else if err.contains("no principal matched")
                || err.contains("could not verify")
                || err.contains("not trusted")
            {
                "it is signed by a key that is not in the allowed signers trusted at its parent"
                    .to_owned()
            } else {
                format!(
                    "git verify-commit: {}",
                    o.stderr.lines().next().unwrap_or("failed").trim()
                )
            })
        }
        other => Err(format!("git verify-commit did not finish: {other:?}")),
    }
}

fn verify(paths: &Paths, from: Option<&str>, target: &str, now: i64) -> Result<usize, Refusal> {
    let cache = paths.cache();
    let range = from.map_or_else(|| target.to_owned(), |f| format!("{f}..{target}"));
    let list = git(
        &cache,
        &["rev-list", "--reverse", "--topo-order", "--parents", &range],
    )
    .map_err(|e| {
        Refusal::new(
            "could not list the commits to verify",
            e,
            "re-run; if it repeats, remove the cache directory named in `foremain converge status`",
        )
    })?;
    let root = fs::read_to_string(paths.trust_root())
        .map_err(|e| io_refusal("read", &paths.trust_root(), &e))?;
    let dir = paths.signers_dir();
    mkdirs(&dir).map_err(|e| io_refusal("create", &dir, &e))?;
    let mut checked = 0;
    let mut files: BTreeMap<String, PathBuf> = BTreeMap::new();
    for line in list.lines() {
        let mut ids = line.split_whitespace();
        let Some(commit) = ids.next() else { continue };
        let parents: Vec<&str> = ids.collect();
        let refuse = |why: String| {
            let sub = subject(&cache, commit);
            let r = Refusal::new(
                format!(
                    "refused the whole update to {}: commit {} ({sub:?}) does not verify",
                    short(target),
                    short(commit)
                ),
                why,
                format!(
                    "have a listed signer revert or re-sign commit {} in the state repo, then re-run `foremain converge`; this machine keeps its last applied state meanwhile",
                    short(commit)
                ),
            );
            audit(paths, now, "refused", Some(commit), &r.why);
            r
        };
        let mut lists = Vec::new();
        if parents.is_empty() {
            lists.push(root.clone());
        }
        for par in &parents {
            lists.push(signers_at(&cache, par).map_err(&refuse)?);
        }
        let mut seen = BTreeSet::new();
        for text in lists {
            if model::parse_allowed_signers(&text).is_err() {
                return Err(refuse(
                    "the allowed-signers list at its parent lists no valid signer".into(),
                ));
            }
            let hash = model::sha256_hex(text.as_bytes());
            if !seen.insert(hash.clone()) {
                continue;
            }
            let file = if let Some(f) = files.get(&hash) {
                f.clone()
            } else {
                let f = dir.join(format!("{}.allowed", &hash[..16]));
                write_atomic(&f, text.as_bytes())?;
                files.insert(hash.clone(), f.clone());
                f
            };
            verify_one(&cache, commit, &file).map_err(&refuse)?;
        }
        checked += 1;
    }
    Ok(checked)
}

/// Every regular file of `commit`'s tree, as text. Symbolic links and
/// submodules are reported, never followed.
fn tree(cache: &Path, commit: &str) -> Result<(BTreeMap<String, String>, Vec<String>), String> {
    let out = git(cache, &["ls-tree", "-r", "-z", "--full-tree", commit])?;
    let mut files = BTreeMap::new();
    let mut skipped = Vec::new();
    for rec in out.split('\0').filter(|r| !r.is_empty()) {
        let Some((meta, path)) = rec.split_once('\t') else {
            continue;
        };
        let mut m = meta.split_whitespace();
        let (mode, kind, sha) = (m.next(), m.next(), m.next());
        match (mode, kind, sha) {
            (Some("100644" | "100755"), Some("blob"), Some(sha)) => {
                files.insert(path.to_owned(), git(cache, &["cat-file", "blob", sha])?);
            }
            _ => skipped.push(format!("{path}: not a regular file, not read")),
        }
    }
    Ok((files, skipped))
}

/// Hash of the file at `path`, `None` when absent. A symbolic link or a
/// directory where a file should be is reported as an unknown hash, which
/// the plan treats as drift or conflict, so it is never written through.
fn disk_hash(path: &Path) -> Option<String> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() => fs::read(path).ok().map(|b| model::sha256_hex(&b)),
        Ok(_) => Some("not-a-regular-file".into()),
        Err(_) => None,
    }
}

/// One step as reported.
#[derive(Debug, Clone, Serialize)]
pub struct StepReport {
    /// Managed entry.
    pub entry: String,
    /// What the plan does.
    pub action: Action,
    /// For a drift, the change it holds back.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub held: Option<Action>,
    /// The file it is written to.
    pub path: String,
    /// Line diff for an add or change.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff: Option<String>,
}

/// What a run found and did.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Report {
    /// Always 1.
    pub schema_version: u32,
    /// The state repo.
    pub repo: String,
    /// Branch followed.
    pub branch: String,
    /// This machine's name.
    pub machine: String,
    /// Set when the fetch failed: nothing changed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offline: Option<String>,
    /// The fetched branch head.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    /// The commit converged to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    /// Its subject line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_subject: Option<String>,
    /// Set while an older commit is held with `--to`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub held_to: Option<String>,
    /// The commit applied before this run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous: Option<String>,
    /// When it was applied.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub previous_at: Option<String>,
    /// Commits verified in this run.
    pub verified: usize,
    /// Every managed entry and what happens to it.
    pub steps: Vec<StepReport>,
    /// Lock violations and missing group files.
    pub notes: Vec<String>,
    /// Paths in the commit this version does not apply.
    pub ignored: Vec<String>,
    /// True when the plan was applied.
    pub applied: bool,
    /// The peripheral entries (design 30.4), when this run placed them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peripheral: Option<peripheral::PeripheralReport>,
}

impl Report {
    fn count(&self, a: &Action) -> usize {
        self.steps.iter().filter(|s| &s.action == a).count()
    }

    /// The managed entries held back by drift.
    pub fn drift(&self) -> Vec<&str> {
        self.steps
            .iter()
            .filter(|s| s.action == Action::Drift)
            .map(|s| s.entry.as_str())
            .collect()
    }

    /// Text for a person.
    pub fn render(&self, now: i64) -> String {
        let mut o = format!(
            "converge: {} ({}) on machine {}\n",
            self.repo, self.branch, self.machine
        );
        if let Some(why) = &self.offline {
            o.push_str(&format!(
                "  offline: the fetch failed ({why}); nothing changed\n"
            ));
            match (&self.previous, &self.previous_at) {
                (Some(c), Some(at)) => o.push_str(&format!(
                    "  in force: {} applied {at} ({} ago)\n",
                    short(c),
                    age(at, now)
                )),
                _ => o.push_str("  in force: nothing has been applied yet\n"),
            }
            o.push_str("  fix: check that the repo is reachable from this machine, then re-run `foremain converge`\n");
            return o;
        }
        let target = self.target.as_deref().unwrap_or("");
        o.push_str(&format!(
            "  target: {} {:?}{}\n",
            short(target),
            self.target_subject.as_deref().unwrap_or(""),
            match (&self.head, &self.held_to) {
                (Some(h), Some(_)) if h != target =>
                    format!(" (held with --to; head is {}; release with `foremain converge --apply --to head`)", short(h)),
                _ => String::new(),
            }
        ));
        o.push_str(&format!(
            "  verified: {} commit(s) since {}, each against the allowed signers at its parent\n",
            self.verified,
            self.previous
                .as_deref()
                .map_or("the start of history", short)
        ));
        o.push_str(&format!(
            "  plan: {} add, {} change, {} remove, {} unchanged, {} drift, {} conflict\n",
            self.count(&Action::Add),
            self.count(&Action::Change),
            self.count(&Action::Remove),
            self.count(&Action::Unchanged),
            self.count(&Action::Drift),
            self.count(&Action::Conflict),
        ));
        for s in &self.steps {
            match s.action {
                Action::Unchanged => {}
                Action::Add | Action::Change | Action::Remove => {
                    let mark = match s.action {
                        Action::Add => '+',
                        Action::Change => '~',
                        _ => '-',
                    };
                    o.push_str(&format!("  {mark} {} -> {}\n", s.entry, s.path));
                    if let Some(d) = &s.diff {
                        for l in d.lines() {
                            o.push_str(&format!("      {l}\n"));
                        }
                    }
                }
                Action::Drift => o.push_str(&format!(
                    "  ! drift: {} was changed on disk since it was applied; not overwritten{}\n      fix: keep yours by changing the state repo in a signed commit, or take the repo's with `foremain converge --apply --fix-drift`\n",
                    s.path,
                    s.held.as_ref().map_or(String::new(), |h| format!(" (held back: {h:?})").to_lowercase()),
                )),
                Action::Conflict => o.push_str(&format!(
                    "  ! conflict: {} exists and foremAIn did not write it; not touched\n      fix: move it aside if the repo's version should be used, then re-run\n",
                    s.path
                )),
            }
        }
        if let Some(pr) = &self.peripheral {
            o.push_str(&pr.render());
        }
        for n in &self.notes {
            o.push_str(&format!("  note: {n}\n"));
        }
        for n in &self.ignored {
            o.push_str(&format!("  not applied: {n}\n"));
        }
        if self.applied {
            o.push_str(&format!("  applied {}\n", short(target)));
        } else {
            o.push_str("  report only: nothing applied. Apply with `foremain converge --apply`\n");
        }
        o
    }
}

/// Options for one run.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Apply the plan.
    pub apply: bool,
    /// With `apply`: also take the repo's version of drifted entries.
    pub fix_drift: bool,
    /// Converge to this commit instead of the head (`head` releases a hold).
    pub to: Option<String>,
    /// Unix seconds, now.
    pub now: i64,
    /// This machine's harness directories, for the peripheral entries
    /// (design 30.4); without them those entries are reported, not placed.
    pub targets: Option<foremain_core::converge_peripheral::Targets>,
}

/// `foremain converge [--apply] [--to <commit>]`.
///
/// One sequence (verify, plan, apply, record) kept in one place so the
/// order of its refusals reads top to bottom.
#[allow(clippy::too_many_lines)]
pub fn converge(p: &Paths, opts: &Options) -> Result<Report, Refusal> {
    let now = opts.now;
    if opts.fix_drift && !opts.apply {
        return Err(Refusal::new(
            "--fix-drift without --apply",
            "fixing drift writes files; a report-only run writes none",
            "foremain converge --apply --fix-drift",
        ));
    }
    let cfg = read_config(p)?;
    let _lock = lock(p)?;
    let mut state = read_state(p)?;
    let mut r = Report {
        schema_version: 1,
        repo: cfg.repo.clone(),
        branch: cfg.branch.clone(),
        machine: cfg.machine.clone(),
        previous: state.applied_commit.clone(),
        previous_at: state.applied_at.clone(),
        ..Report::default()
    };
    state.last_checked_at = Some(rfc3339(now));
    let head = match fetch(p, &cfg) {
        Ok(h) => h,
        Err(e) => {
            audit(p, now, "offline", state.applied_commit.as_deref(), &e);
            write_state(p, &state)?;
            r.offline = Some(e);
            return Ok(r);
        }
    };
    state.last_fetch_ok_at = Some(rfc3339(now));
    let cache = p.cache();
    let target = resolve_target(&cache, &cfg, &state, opts.to.as_deref(), &head)?;
    r.head = Some(head.clone());
    let from = verify_from(p, &state, &target, now)?;
    r.verified = verify(p, from.as_deref(), &target, now)?;
    r.target = Some(target.clone());
    r.target_subject = Some(subject(&cache, &target));
    let (files, skipped) = tree(&cache, &target)
        .map_err(|e| Refusal::new("could not read the verified commit", e, "re-run"))?;
    let (pfiles, files): (BTreeMap<String, String>, BTreeMap<String, String>) = files
        .into_iter()
        .partition(|(k, _)| foremain_core::converge_peripheral::is_peripheral(k));
    let machine_file = files
        .get(&format!("machines/{}.yaml", cfg.machine))
        .cloned();
    let Desired {
        entries,
        notes,
        mut ignored,
        ..
    } = model::desired(&files, &cfg.machine).map_err(|e| {
        let r = Refusal::new(
            format!(
                "commit {} is not a usable desired-state commit",
                short(&target)
            ),
            e,
            "fix it in the state repo with a signed commit, then re-run",
        );
        audit(p, now, "refused", Some(&target), &r.why);
        r
    })?;
    ignored.extend(skipped);
    if opts.targets.is_none() && !pfiles.is_empty() {
        ignored.push(format!(
            "{} peripheral file(s) (instructions/user/, memory/, plugins/): not placed, no harness directories given",
            pfiles.len()
        ));
    }
    r.notes = notes;
    r.ignored = ignored;
    let root = p.managed_root();
    let mut keys: BTreeSet<&String> = entries.keys().collect();
    keys.extend(state.entries.keys());
    let disk: BTreeMap<String, Option<String>> = keys
        .into_iter()
        .map(|k| (k.clone(), disk_hash(&root.join(k))))
        .collect();
    let steps: Vec<Step> = model::plan(&entries, &state.entries, &disk);
    r.steps = step_reports(&root, &steps, &entries, opts.fix_drift);
    let drift: Vec<String> = r.drift().iter().map(|s| (*s).to_owned()).collect();
    if !drift.is_empty() {
        audit(p, now, "drift", Some(&target), &drift.join(", "));
    }
    state.drift.clone_from(&drift);
    if opts.apply {
        if let Err(e) = apply(p, &mut state, &steps, &entries, opts.fix_drift) {
            // Record the entries written before the failure, so the next run
            // sees them as applied rather than as drift.
            audit(p, now, "apply-failed", Some(&target), &e.what);
            write_state(p, &state)?;
            return Err(e);
        }
        if let Some(t) = &opts.targets {
            match peripheral::run(p, &pfiles, machine_file.as_deref(), t, true, opts.fix_drift) {
                Ok(pr) => r.peripheral = Some(pr),
                Err(e) => {
                    audit(p, now, "apply-failed", Some(&target), &e.what);
                    write_state(p, &state)?;
                    return Err(e);
                }
            }
        }
        state.applied_commit = Some(target.clone());
        state.applied_at = Some(rfc3339(now));
        state.held_to = (target != head).then(|| target.clone());
        if opts.fix_drift {
            state.drift.clear();
        }
        r.applied = true;
        let changed = steps.iter().filter(|s| s.action != Action::Unchanged);
        let detail = format!(
            "{} step(s), {} drift held",
            changed.count(),
            state.drift.len()
        );
        audit(p, now, "applied", Some(&target), &detail);
    } else if let Some(t) = &opts.targets {
        r.peripheral = Some(peripheral::run(
            p,
            &pfiles,
            machine_file.as_deref(),
            t,
            false,
            false,
        )?);
    }
    r.held_to.clone_from(&state.held_to);
    write_state(p, &state)?;
    Ok(r)
}

fn resolve_target(
    cache: &Path,
    cfg: &ConvergeConfig,
    state: &ConvergeState,
    to: Option<&str>,
    head: &str,
) -> Result<String, Refusal> {
    let cache = cache.to_path_buf();
    let head = head.to_owned();
    let wanted = match to {
        Some("head") => head.clone(),
        Some(c) => c.to_owned(),
        None => state.held_to.clone().unwrap_or_else(|| head.clone()),
    };
    let target = git(
        &cache,
        &[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("{wanted}^{{commit}}"),
        ],
    )
    .map(|s| s.trim().to_owned())
    .map_err(|_| {
        Refusal::new(
            format!("{wanted} is not a commit in the state repo"),
            "--to takes a commit fetched from the state repo, or `head`",
            "foremain converge --to <commit from `git log` in the state repo>",
        )
    })?;
    if !is_ancestor(&cache, &target, &head)
        .map_err(|e| Refusal::new("could not compare commits", e, "re-run"))?
    {
        return Err(Refusal::new(
            format!(
                "{} is not on the followed branch {}",
                short(&target),
                cfg.branch
            ),
            "only commits in the branch's history can be applied",
            "foremain converge --to <commit on the branch>",
        ));
    }
    Ok(target)
}

/// Where verification starts: a commit at or behind the last applied one
/// was verified when that was applied; anything else must descend from it.
fn verify_from(
    p: &Paths,
    state: &ConvergeState,
    target: &str,
    now: i64,
) -> Result<Option<String>, Refusal> {
    let cache = p.cache();
    let target = target.to_owned();
    Ok(match state.applied_commit.as_deref() {
        None => None,
        Some(last) => {
            let behind = is_ancestor(&cache, &target, last).unwrap_or(false);
            if behind {
                Some(target.clone())
            } else if is_ancestor(&cache, last, &target).unwrap_or(false) {
                Some(last.to_owned())
            } else {
                let why = format!(
                    "the last applied commit {} is not in the history of {}: the state repo's history was rewritten",
                    short(last),
                    short(&target)
                );
                audit(p, now, "refused", Some(&target), &why);
                return Err(Refusal::new(
                    format!("refused the update to {}", short(&target)),
                    why,
                    "restore the old history in the state repo (revert instead of rewriting), or point this machine at it afresh with `foremain converge init <repo> --signers <file> --replace`",
                ));
            }
        }
    })
}

fn step_reports(
    root: &Path,
    steps: &[Step],
    entries: &BTreeMap<String, String>,
    fix_drift: bool,
) -> Vec<StepReport> {
    let mut out = Vec::new();
    for s in steps {
        let path = root.join(&s.entry);
        let take = s.action == Action::Drift && fix_drift;
        let diff = match (&s.action, take) {
            (Action::Add | Action::Change, _) | (Action::Drift, true) => {
                entries.get(&s.entry).map(|new| {
                    let old = fs::read_to_string(&path).unwrap_or_default();
                    model::line_diff(&old, new)
                })
            }
            _ => None,
        };
        out.push(StepReport {
            entry: s.entry.clone(),
            action: s.action.clone(),
            held: s.held.as_deref().cloned(),
            path: path.display().to_string(),
            diff,
        });
    }
    out
}

fn remove_empty_parents(root: &Path, mut dir: &Path) {
    while dir != root && dir.starts_with(root) {
        if fs::remove_dir(dir).is_err() {
            break;
        }
        match dir.parent() {
            Some(p) => dir = p,
            None => break,
        }
    }
}

fn apply(
    p: &Paths,
    state: &mut ConvergeState,
    steps: &[Step],
    entries: &BTreeMap<String, String>,
    fix_drift: bool,
) -> Result<(), Refusal> {
    let root = p.managed_root();
    for s in steps {
        let path = root.join(&s.entry);
        let effective = match (&s.action, fix_drift) {
            (Action::Drift, true) => s.held.as_deref().cloned().unwrap_or(Action::Unchanged),
            (a, _) => a.clone(),
        };
        let fixing = s.action == Action::Drift && fix_drift;
        match effective {
            Action::Add | Action::Change => {
                let content = &entries[&s.entry];
                write_atomic(&path, content.as_bytes())?;
                state
                    .entries
                    .insert(s.entry.clone(), model::sha256_hex(content.as_bytes()));
            }
            Action::Unchanged if fixing => {
                let content = &entries[&s.entry];
                write_atomic(&path, content.as_bytes())?;
                state
                    .entries
                    .insert(s.entry.clone(), model::sha256_hex(content.as_bytes()));
            }
            Action::Unchanged => {
                if let Some(c) = entries.get(&s.entry) {
                    state
                        .entries
                        .insert(s.entry.clone(), model::sha256_hex(c.as_bytes()));
                }
            }
            Action::Remove => {
                match fs::symlink_metadata(&path) {
                    Ok(m) if m.is_file() => {
                        fs::remove_file(&path).map_err(|e| io_refusal("remove", &path, &e))?;
                    }
                    Ok(_) => continue, // not a file: leave it and keep it managed (drift next run)
                    Err(_) => {}
                }
                state.entries.remove(&s.entry);
                if let Some(parent) = path.parent() {
                    remove_empty_parents(&root, parent);
                }
            }
            Action::Drift | Action::Conflict => {}
        }
    }
    Ok(())
}

/// What `foremain converge status` shows.
#[derive(Debug, Clone, Serialize)]
pub struct Status {
    /// The config, when initialised.
    pub config: ConvergeConfig,
    /// The recorded state.
    pub state: ConvergeState,
    /// Age of the applied commit, for people.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub applied_age: Option<String>,
    /// Age of the last successful fetch.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fetch_age: Option<String>,
    /// The cache directory.
    pub cache: String,
    /// Where managed entries are written.
    pub managed_root: String,
}

/// `foremain converge status`: no fetch, no writes.
pub fn status(p: &Paths, now: i64) -> Result<Status, Refusal> {
    let config = read_config(p)?;
    let state = read_state(p)?;
    Ok(Status {
        applied_age: state.applied_at.as_deref().map(|a| age(a, now)),
        fetch_age: state.last_fetch_ok_at.as_deref().map(|a| age(a, now)),
        config,
        state,
        cache: p.cache().display().to_string(),
        managed_root: p.managed_root().display().to_string(),
    })
}

impl Status {
    /// Text for a person.
    pub fn render(&self) -> String {
        let s = &self.state;
        let mut o = format!(
            "converge: {} ({}) on machine {}\n",
            self.config.repo, self.config.branch, self.config.machine
        );
        match (&s.applied_commit, &s.applied_at) {
            (Some(c), Some(at)) => o.push_str(&format!(
                "  applied: {} at {at} ({} ago){}\n",
                short(c),
                self.applied_age.as_deref().unwrap_or("?"),
                s.held_to
                    .as_ref()
                    .map_or(String::new(), |_| " (held with --to)".into())
            )),
            _ => o.push_str("  applied: nothing yet; `foremain converge` shows the plan\n"),
        }
        o.push_str(&format!(
            "  last fetch: {}\n",
            s.last_fetch_ok_at
                .as_ref()
                .map_or("never".to_owned(), |a| format!(
                    "{a} ({} ago)",
                    self.fetch_age.as_deref().unwrap_or("?")
                ))
        ));
        o.push_str(&format!(
            "  managed: {} entr(ies) under {}\n",
            s.entries.len(),
            self.managed_root
        ));
        if s.drift.is_empty() {
            o.push_str("  drift: none at the last run\n");
        } else {
            o.push_str(&format!("  drift: {}\n", s.drift.join(", ")));
        }
        o
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_and_remote_repos_are_told_apart() {
        assert!(is_local("/srv/state"));
        assert!(is_local("./state"));
        assert!(is_local("C"));
        assert!(!is_local("https://example.com/team/state.git"));
        assert!(!is_local("git@example.com:team/state.git"));
        assert!(!is_local("ssh://git@example.com/team/state.git"));
    }

    #[test]
    fn ages_read_for_people() {
        let t = rfc3339(1_000_000);
        assert_eq!(age(&t, 1_000_040), "40s");
        assert_eq!(age(&t, 1_000_000 + 7_500), "2h 5m");
        assert_eq!(age(&t, 1_000_000 + 90_000), "1d 1h");
        assert_eq!(age("nonsense", 0), "unknown");
    }

    #[test]
    fn atomic_writes_are_private() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("a/b/state.json");
        write_atomic(&f, b"x").unwrap();
        assert_eq!(fs::read(&f).unwrap(), b"x");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&f).unwrap().permissions().mode() & 0o777,
                0o600
            );
            assert_eq!(
                fs::metadata(f.parent().unwrap())
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o700
            );
        }
    }
}
