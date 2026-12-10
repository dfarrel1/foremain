//! `foremain git-hook <name> [args...]` (design 4.4 and 8.1): one git hook
//! dispatcher for every repo, reached through a global `core.hooksPath`
//! whose files each call it under their hook's name.
//!
//! It runs foremAIn's checks for the hook, then the repo's own hook
//! (`<common git dir>/hooks/<name>`) with the same arguments and standard
//! input, and returns its exit status. A global `core.hooksPath` makes git
//! ignore `.git/hooks`; chaining keeps every per-repo hook (pre-commit
//! frameworks, LFS, hand-written hooks) running.
//!
//! | Hook | foremAIn's check |
//! |---|---|
//! | `pre-commit` | Refuse a commit in a read-only main checkout that is off the trunk |
//! | `commit-msg` | On `track/<name>` in a linked worktree, warn when the message lacks `[track: <name>]`; refuse agent references when `policies.agent_refs` is on |
//! | `pre-push` | Run the repo's `check:`; refuse a branch a lane leased to another machine lists (design 45.4); run the configured secret scan (`git config foremain.prePushScan`) |
//! | `post-checkout` | Warn when the main checkout leaves the trunk. Never moves HEAD, the index or the tree |
//!
//! The main-checkout checks are skipped while a rebase, bisect, merge,
//! cherry-pick or revert is in progress, and when the repo's own hook still
//! carries today's copy of them. Bypass foremAIn's checks for one command:
//! `FOREMAIN_GIT_HOOKS=off git ...` (the repo's own hook still runs).

use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{ExitCode, Stdio};
use std::time::Duration;

use foremain_core::guard::{self, AgentRefsMode};
use foremain_core::marker_keys::MarkerKeys;
use foremain_sys::ctx::{Ctx, Vars};

use crate::hook::facts;

/// The hooks the dispatcher is installed for: every client-side hook git
/// runs from `core.hooksPath`, so every repo hook keeps being chained.
pub const HOOK_NAMES: &[&str] = &[
    "applypatch-msg",
    "commit-msg",
    "post-applypatch",
    "post-checkout",
    "post-commit",
    "post-index-change",
    "post-merge",
    "post-rewrite",
    "pre-applypatch",
    "pre-auto-gc",
    "pre-commit",
    "pre-merge-commit",
    "pre-push",
    "pre-rebase",
    "prepare-commit-msg",
    "push-to-checkout",
    "reference-transaction",
    "sendemail-validate",
];

/// Set while the dispatcher runs a hook, so a repo hook that links back to
/// the dispatcher does not run foremAIn's checks twice.
const DISPATCHED: &str = "FOREMAIN_GIT_HOOK_DISPATCHED";

const GIT_TIMEOUT: Duration = Duration::from_secs(10);

/// Default time limit of the pre-push check.
const DEFAULT_CHECK_TIMEOUT_SECS: i64 = 600;

fn env_off(vars: &Vars, keys: &[&str]) -> bool {
    keys.iter()
        .any(|k| vars.raw(k).is_some_and(|v| v.eq_ignore_ascii_case("off")))
}

fn git_out(dir: &Path, args: &[&str]) -> Option<String> {
    match foremain_git::git(args, Some(dir), GIT_TIMEOUT) {
        foremain_git::Outcome::Success(o) => Some(o.stdout.trim_end_matches('\n').to_owned()),
        _ => None,
    }
}

fn canonical(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// Where the hook runs: the repository's directories and its marker.
struct Where {
    toplevel: Option<PathBuf>,
    git_dir: PathBuf,
    common: PathBuf,
    keys: Option<MarkerKeys>,
}

impl Where {
    fn find(cwd: &Path) -> Option<Self> {
        let out = git_out(
            cwd,
            &[
                "rev-parse",
                "--path-format=absolute",
                "--git-dir",
                "--git-common-dir",
            ],
        )?;
        let mut lines = out.lines();
        let git_dir = canonical(Path::new(lines.next()?.trim()));
        let common = canonical(Path::new(lines.next()?.trim()));
        let toplevel = git_out(cwd, &["rev-parse", "--show-toplevel"])
            .filter(|s| !s.is_empty())
            .map(|s| canonical(Path::new(&s)));
        let main = common
            .file_name()
            .is_some_and(|n| n == ".git")
            .then(|| common.parent().map(Path::to_path_buf))
            .flatten();
        let mut dirs: Vec<&Path> = Vec::new();
        if let Some(t) = &toplevel {
            dirs.push(t);
        }
        if let Some(m) = &main {
            dirs.push(m);
        }
        let keys = facts::find_marker(&dirs).map(|(_, _, k)| k);
        Some(Self {
            toplevel,
            git_dir,
            common,
            keys,
        })
    }

    fn is_main_checkout(&self) -> bool {
        self.git_dir == self.common
    }

    fn op_in_progress(&self) -> bool {
        let g = &self.git_dir;
        g.join("rebase-merge").is_dir()
            || g.join("rebase-apply").is_dir()
            || [
                "BISECT_LOG",
                "MERGE_HEAD",
                "CHERRY_PICK_HEAD",
                "REVERT_HEAD",
            ]
            .iter()
            .any(|f| g.join(f).is_file())
    }

    fn repo_hook(&self, name: &str) -> PathBuf {
        self.common.join("hooks").join(name)
    }
}

/// HEAD's full ref name, `None` when detached.
fn head_ref(dir: &Path) -> Option<String> {
    git_out(dir, &["symbolic-ref", "--quiet", "HEAD"]).filter(|s| !s.is_empty())
}

/// What foremAIn's checks decided.
enum Verdict {
    Pass,
    Refuse,
}

fn main_checkout_checks(
    vars: &Vars,
    name: &str,
    args: &[OsString],
    w: &Where,
    keys: &MarkerKeys,
    cwd: &Path,
) -> Verdict {
    if !w.is_main_checkout() || w.op_in_progress() {
        return Verdict::Pass;
    }
    let trunk = &keys.trunk;
    let target = head_ref(cwd);
    let on_trunk = target.as_deref() == Some(&format!("refs/heads/{trunk}"));
    let where_ = target
        .as_deref()
        .and_then(|t| t.strip_prefix("refs/heads/"))
        .map_or_else(|| "a detached HEAD".to_owned(), str::to_owned);
    let hint = format!(
        "  use: foremain track start <name>   or   git worktree add {}/<name> -b track/<name>",
        keys.worktrees_dir
    );
    match name {
        "post-checkout" => {
            // The third argument is 1 for a branch checkout, 0 for a file
            // checkout (HEAD did not move).
            if args.get(2).and_then(|a| a.to_str()) != Some("1") || on_trunk {
                return Verdict::Pass;
            }
            eprintln!(
                "master-guard: warning: the main checkout is now on {where_}, not {trunk}. Commits here are refused.\n  return with: git checkout {trunk}   (your uncommitted changes were not touched)\n{hint}"
            );
            Verdict::Pass
        }
        "pre-commit" if !on_trunk => {
            if guard::overrides_in(vars.iter()).contains(&guard::GuardId::MainCheckout) {
                return Verdict::Pass;
            }
            eprintln!(
                "master-guard: refusing commit: the main checkout is on {where_}, not {trunk}\n\
why: this repo keeps its main checkout on the trunk (master_readonly); work happens in a track worktree, so no session commits onto a branch another session has checked out here\n\
fix: git checkout {trunk}, and commit from a worktree instead:\n{hint}\n\
If this is truly intended: FOREMAIN_ALLOW=main-checkout git commit ..."
            );
            Verdict::Refuse
        }
        _ => Verdict::Pass,
    }
}

/// The commit message without git's comment lines.
fn message_text(raw: &str) -> String {
    raw.lines()
        .filter(|l| !l.starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n")
}

fn commit_msg_checks(
    vars: &Vars,
    args: &[OsString],
    w: &Where,
    keys: Option<&MarkerKeys>,
    cwd: &Path,
) -> Verdict {
    let Some(file) = args.first().map(PathBuf::from) else {
        return Verdict::Pass;
    };
    let Ok(raw) = std::fs::read_to_string(&file) else {
        return Verdict::Pass;
    };
    let text = message_text(&raw);
    // Agent references: opt-in, from the environment or the marker.
    let mode = vars
        .raw("FOREMAIN_AGENT_REFS")
        .map(str::to_owned)
        .or_else(|| keys.and_then(|k| k.agent_refs.clone()))
        .map_or(AgentRefsMode::Off, |m| AgentRefsMode::parse(&m));
    let allowed = guard::overrides_in(vars.iter()).contains(&guard::GuardId::AgentRefs);
    if !allowed && let Some(r) = guard::check_message(&text, "the commit message", mode) {
        eprintln!("{}", r.text);
        return Verdict::Refuse;
    }
    // Track trailer: a warning, never a refusal.
    if keys.is_some_and(|k| k.master_readonly) && !w.is_main_checkout() {
        let branch = head_ref(cwd)
            .and_then(|r| r.strip_prefix("refs/heads/").map(str::to_owned))
            .unwrap_or_default();
        if let Some(track) = branch.strip_prefix("track/") {
            let has = text.lines().any(|l| {
                let l = l.trim();
                l.strip_prefix("[track:")
                    .and_then(|r| r.strip_suffix(']'))
                    .is_some_and(|n| n.trim() == track)
            });
            if !has {
                eprintln!(
                    "warning: commit on {branch} lacks [track: {track}]. Add it with: git commit --amend --trailer \"track: {track}\"  (or use: foremain track commit --paths ...)"
                );
            }
        }
    }
    Verdict::Pass
}

fn timeout_secs(keys: &MarkerKeys) -> u64 {
    let s = foremain_core::track_rules::parse_duration(&keys.check_timeout)
        .filter(|s| *s > 0)
        .unwrap_or(DEFAULT_CHECK_TIMEOUT_SECS);
    u64::try_from(s).unwrap_or(600)
}

/// Run a shell command line in `dir` with `input` on standard input,
/// standard output to standard error (a hook's standard output is git's).
fn run_shell(
    line: &str,
    dir: &Path,
    input: Option<&[u8]>,
    timeout: Duration,
    args: &[OsString],
) -> Result<i32, String> {
    let mut c = std::process::Command::new("/bin/sh");
    let script = if args.is_empty() {
        line.to_owned()
    } else {
        format!("{line} \"$@\"")
    };
    c.arg("-c")
        .arg(script)
        .arg("foremain-pre-push")
        .args(args)
        .current_dir(dir)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(std::io::stderr())
        .stderr(Stdio::inherit());
    let mut child = c.spawn().map_err(|e| e.to_string())?;
    if let (Some(data), Some(mut sin)) = (input, child.stdin.take()) {
        let _ = sin.write_all(data);
    }
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(s)) => return Ok(s.code().unwrap_or(1)),
            Ok(None) if start.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("timed out after {}s", timeout.as_secs()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return Err(e.to_string()),
        }
    }
}

fn pre_push_checks(vars: &Vars, args: &[OsString], refs: &[u8], w: &Where, cwd: &Path) -> Verdict {
    let dir = w.toplevel.clone().unwrap_or_else(|| cwd.to_path_buf());
    // The repo's check (design 4.4, 15.1).
    if let Some(k) = &w.keys
        && !k.check.trim().is_empty()
        && !env_off(vars, &["FOREMAIN_PRE_PUSH_CHECK"])
    {
        let t = Duration::from_secs(timeout_secs(k));
        match run_shell(&k.check, &dir, None, t, &[]) {
            Ok(0) => {}
            Ok(code) => {
                eprintln!(
                    "pre-push: refusing the push: the repo's check failed (exit {code}): {}\n\
why: .foremain.yaml names this check, and a branch is pushed only when it passes\n\
fix: make the check pass, then push again; to skip it once: FOREMAIN_PRE_PUSH_CHECK=off git push ...",
                    k.check
                );
                return Verdict::Refuse;
            }
            Err(e) => {
                eprintln!(
                    "pre-push: refusing the push: the repo's check did not finish: {e}: {}\n\
why: a check that did not run is not a pass\n\
fix: raise check_timeout in .foremain.yaml or fix the check; to skip it once: FOREMAIN_PRE_PUSH_CHECK=off git push ...",
                    k.check
                );
                return Verdict::Refuse;
            }
        }
    }
    // Leases (design 45.4): a branch a lane leased to another machine lists.
    if !env_off(vars, &["FOREMAIN_PRE_PUSH_LEASE"]) {
        let url = args
            .get(1)
            .map_or_else(String::new, |a| a.to_string_lossy().into_owned());
        if let Some(why) = crate::fleet_cmd::push_refusal(vars, &url, refs) {
            eprintln!(
                "pre-push: refusing the push: {why}; to skip it once: FOREMAIN_PRE_PUSH_LEASE=off git push ..."
            );
            return Verdict::Refuse;
        }
    }
    // The secret scan hook point: a command named in git config, usually
    // set for a family of remotes with includeIf "hasconfig:remote.*.url:".
    if env_off(vars, &["FOREMAIN_PRE_PUSH_SCAN"]) {
        return Verdict::Pass;
    }
    let scan = git_out(cwd, &["config", "--get", "foremain.prePushScan"])
        .or_else(|| git_out(cwd, &["config", "--get", "agent.prePushScan"]))
        .filter(|s| !s.trim().is_empty());
    let Some(scan) = scan else {
        return Verdict::Pass;
    };
    let scan = match (scan.strip_prefix("~/"), vars.raw("HOME")) {
        (Some(rest), Some(h)) => format!("{h}/{rest}"),
        _ => scan,
    };
    if !Path::new(&scan).is_file() {
        eprintln!(
            "pre-push: refusing the push: foremain.prePushScan names {scan}, which is not a file\n\
why: a configured scan that cannot run is not a pass\n\
fix: point foremain.prePushScan at an executable scanner, or unset it: git config --unset foremain.prePushScan"
        );
        return Verdict::Refuse;
    }
    let quoted = foremain_adapters::codex::shell_quote(&scan);
    match run_shell(&quoted, &dir, Some(refs), Duration::from_secs(600), args) {
        Ok(0) => Verdict::Pass,
        Ok(code) => {
            eprintln!(
                "pre-push: refusing the push: the secret scan {scan} exited {code}\n\
why: the scan configured for this remote found something, or failed\n\
fix: read the scan's output above and remove what it found; to skip it once: FOREMAIN_PRE_PUSH_SCAN=off git push ..."
            );
            Verdict::Refuse
        }
        Err(e) => {
            eprintln!(
                "pre-push: refusing the push: the secret scan {scan} did not run: {e}\nfix: check the scanner, then push again"
            );
            Verdict::Refuse
        }
    }
}

/// True when the repo's own hook still carries today's copy of the
/// main-checkout checks: let that one run alone.
fn repo_hook_has_legacy_checks(p: &Path) -> bool {
    std::fs::read_to_string(p)
        .is_ok_and(|t| t.contains("master-guard") || t.contains("track-trailer"))
}

fn is_executable(p: &Path) -> bool {
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
}

/// Run the repo's own hook with git's arguments; standard input is the
/// captured data when given, else inherited untouched.
fn chain(hook: &Path, name: &str, args: &[OsString], stdin_data: Option<&[u8]>) -> i32 {
    let mut c = std::process::Command::new(hook);
    c.args(args).env(DISPATCHED, name);
    if stdin_data.is_some() {
        c.stdin(Stdio::piped());
    }
    let mut child = match c.spawn() {
        Ok(ch) => ch,
        Err(e) => {
            eprintln!(
                "foremain git-hook {name}: could not run the repo's hook {}: {e}\nfix: make it executable (chmod +x) or remove it",
                hook.display()
            );
            return 1;
        }
    };
    if let (Some(d), Some(mut sin)) = (stdin_data, child.stdin.take()) {
        let _ = sin.write_all(d);
    }
    child.wait().map_or(1, |s| s.code().unwrap_or(1))
}

/// Run the dispatcher for hook `name`.
pub fn run(name: &str, args: &[OsString]) -> ExitCode {
    run_in(&Ctx::from_process(), name, args)
}

/// Run the dispatcher for hook `name` in these surroundings.
pub fn run_in(ctx: &Ctx, name: &str, args: &[OsString]) -> ExitCode {
    let vars = &ctx.vars;
    if vars.raw(DISPATCHED).is_some_and(|v| v == name) {
        // A repo hook that links back here.
        return ExitCode::SUCCESS;
    }
    let cwd = ctx.cwd.clone();
    let Some(w) = Where::find(&cwd) else {
        return ExitCode::SUCCESS;
    };
    let repo_hook = w.repo_hook(name);
    let own_on = !env_off(vars, &["FOREMAIN_GIT_HOOKS"]);

    // pre-push: git hands the refs on standard input once; keep them so the
    // scan and the repo's own hook both read the same list.
    let mut refs: Option<Vec<u8>> = None;
    if name == "pre-push" {
        let mut buf = Vec::new();
        let _ = std::io::stdin().read_to_end(&mut buf);
        refs = Some(buf);
    }

    let mut verdict = Verdict::Pass;
    if own_on {
        let legacy = repo_hook_has_legacy_checks(&repo_hook);
        let guarded = w.keys.as_ref().filter(|k| k.master_readonly);
        verdict = match name {
            "post-checkout" | "pre-commit" => match guarded {
                Some(k) if !legacy => main_checkout_checks(vars, name, args, &w, k, &cwd),
                _ => Verdict::Pass,
            },
            "commit-msg" if !legacy => commit_msg_checks(vars, args, &w, w.keys.as_ref(), &cwd),
            "pre-push" => {
                pre_push_checks(vars, args, refs.as_deref().unwrap_or_default(), &w, &cwd)
            }
            _ => Verdict::Pass,
        };
    }
    if matches!(verdict, Verdict::Refuse) && name != "post-checkout" {
        return ExitCode::from(1);
    }
    // Chain the repo's own hook, unless it is one of foremAIn's own files
    // (a repo whose hooks directory is the dispatcher's).
    if is_executable(&repo_hook) && !is_foremain_hook(&repo_hook) {
        let code = chain(&repo_hook, name, args, refs.as_deref());
        return ExitCode::from(u8::try_from(code).unwrap_or(1));
    }
    ExitCode::SUCCESS
}

/// The marker line every hook file `foremain adapter install git` writes.
pub const HOOK_FILE_MARKER: &str = "# foremain-managed git hook";

fn is_foremain_hook(p: &Path) -> bool {
    std::fs::read_to_string(p).is_ok_and(|t| t.contains(HOOK_FILE_MARKER))
}

/// The hook file `foremain adapter install git` writes for `name`. It calls
/// the binary at `exe`, then `foremain` on `PATH`; when neither exists it
/// still runs the repo's own hook, so a missing binary never stops a commit
/// silently or drops a repo's hooks.
pub fn hook_file(name: &str, exe: &Path) -> String {
    let exe = foremain_adapters::codex::shell_quote(&exe.display().to_string());
    format!(
        "#!/bin/sh\n\
{HOOK_FILE_MARKER} (foremain adapter install git); removed by: foremain adapter uninstall git\n\
F={exe}\n\
if [ -x \"$F\" ]; then exec \"$F\" git-hook {name} \"$@\"; fi\n\
if command -v foremain >/dev/null 2>&1; then exec foremain git-hook {name} \"$@\"; fi\n\
echo \"foremain: binary not found; running only this repo's own {name} hook. fix: reinstall foremain, or: foremain adapter uninstall git\" >&2\n\
d=$(git rev-parse --git-common-dir 2>/dev/null) && [ -x \"$d/hooks/{name}\" ] && exec \"$d/hooks/{name}\" \"$@\"\n\
exit 0\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_text_drops_comments() {
        assert_eq!(message_text("a\n# c\nb\n"), "a\nb");
    }

    #[test]
    fn hook_file_calls_the_dispatcher() {
        let f = hook_file("pre-push", Path::new("/opt/x y/foremain"));
        assert!(f.starts_with("#!/bin/sh\n"));
        assert!(f.contains(HOOK_FILE_MARKER));
        assert!(f.contains("F='/opt/x y/foremain'"));
        assert!(f.contains("git-hook pre-push \"$@\""));
    }
}
