//! `foremain hook --harness <h> <event>` (design 8.1 and 9): one process per
//! hook event runs every handler for that event.
//!
//! The adapter turns the harness's stdin JSON into a core event; this module
//! gathers facts (git, marker, environment, clock), lets the core decide, and
//! hands the outcome back to the adapter for printing. A handler that fails
//! internally allows and writes one line to `foremain.log` (design 13.3).

pub(crate) mod facts;
pub(crate) mod inchworm;
pub(crate) mod issue;
pub(crate) mod placement;
pub(crate) mod state;
pub(crate) mod verify;
pub(crate) mod wait;
mod wired;

use foremain_adapters::HarnessExt as _;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use foremain_adapters::{Harness, PLANNED};
use foremain_core::event::{Event, EventKind, Outcome, Tool};
use foremain_core::guard::{self, AgentRefsMode, GuardContext, RepoFacts};
use foremain_core::handlers::{self, names};
use foremain_core::marker_keys::{MarkerKeys, MarkerVersion};
use foremain_core::path;

use facts::{GitFacts, Tree};

/// Largest hook input read from stdin. A tool call's input carries the
/// whole content of a write, so this is well above any real file an agent
/// writes; past it, a `tool.before` is refused, never allowed unread.
const MAX_INPUT: u64 = 64 * 1024 * 1024;

/// Claude Code's user settings file, under `${CLAUDE_CONFIG_DIR:-~/.claude}`.
const CLAUDE_USER_SETTINGS: &str = "settings.json"; // no-personal: allow

/// How long one hook run may take before optional handlers are skipped and
/// git calls are cut short. The guard decision always runs.
const DEFAULT_BUDGET: Duration = Duration::from_millis(2000);

/// Default handoff-nudge window, in minutes.
const HANDOFF_WINDOW_MIN: u64 = 30;

/// Everything the hook reads from its process: environment and clock.
#[derive(Debug, Clone)]
pub struct HookEnv {
    vars: foremain_sys::ctx::Vars,
    /// Seconds since the Unix epoch.
    pub now: i64,
    /// The process's working directory.
    pub process_cwd: Option<PathBuf>,
    /// When this hook run's budget ends.
    pub deadline: std::time::Instant,
    /// The user config, read on first use; defaults when it is missing or
    /// does not parse (a hook never fails a harness over it), beside why a
    /// file that is there cannot be used.
    user_config: std::sync::OnceLock<(foremain_core::user_config::UserConfig, Option<String>)>,
}

impl HookEnv {
    /// The real environment and clock.
    pub fn from_process() -> Self {
        let sys = foremain_sys::ctx::Ctx::from_process();
        let budget = sys
            .vars
            .raw("FOREMAIN_HOOK_BUDGET_MS")
            .and_then(|v| v.parse::<u64>().ok())
            .map_or(DEFAULT_BUDGET, Duration::from_millis);
        Self {
            vars: sys.vars,
            now: sys.now,
            process_cwd: std::env::current_dir().ok(),
            deadline: std::time::Instant::now() + budget,
            user_config: std::sync::OnceLock::new(),
        }
    }

    /// A hook environment holding only `vars`, for tests.
    #[cfg(test)]
    pub(crate) fn from_vars(vars: &[(&str, &str)]) -> Self {
        Self {
            vars: foremain_sys::ctx::Vars::from_pairs(vars.iter().copied()),
            now: 0,
            process_cwd: None,
            deadline: std::time::Instant::now() + DEFAULT_BUDGET,
            user_config: std::sync::OnceLock::new(),
        }
    }

    /// Time left of this hook's budget (`FOREMAIN_HOOK_BUDGET_MS`, default
    /// 2000 ms, counted from the start of the process's hook run).
    fn left(&self) -> Duration {
        self.deadline
            .saturating_duration_since(std::time::Instant::now())
    }

    /// The user config, read once per hook run.
    pub(crate) fn user_config(&self) -> &foremain_core::user_config::UserConfig {
        &self.read_user_config().0
    }

    /// Why the user config file cannot be used, naming it; `None` when it
    /// is missing or parses.
    fn user_config_broken(&self) -> Option<&str> {
        self.read_user_config().1.as_deref()
    }

    fn read_user_config(&self) -> &(foremain_core::user_config::UserConfig, Option<String>) {
        self.user_config.get_or_init(|| {
            let l = crate::user_config::load(&self.vars);
            (l.or_default(), l.broken().map(str::to_owned))
        })
    }

    fn get(&self, k: &str) -> Option<&str> {
        self.vars.get(k)
    }

    /// The first of `keys` that is set.
    fn first(&self, keys: &[&str]) -> Option<&str> {
        keys.iter().find_map(|k| self.get(k))
    }

    fn home(&self) -> Option<&str> {
        self.get("HOME")
    }

    /// `${XDG_CONFIG_HOME:-~/.config}` (the base, without `foremain`).
    fn config_dir(&self) -> Option<PathBuf> {
        foremain_sys::paths::Paths::from_lookup(|k| self.get(k).map(str::to_owned))
            .base(foremain_sys::paths::Base::Config)
            .ok()
            .map(Path::to_path_buf)
    }

    fn state_dir(&self) -> Option<PathBuf> {
        state::state_dir_in(|k| self.get(k).map(str::to_owned))
    }
}

fn truthy(v: &str) -> bool {
    matches!(
        v.trim().to_ascii_lowercase().as_str(),
        "on" | "1" | "true" | "yes" | "refuse"
    )
}

/// The repo the session works in, with its marker.
struct RepoView {
    tree: Tree,
    marker: Option<(PathBuf, MarkerVersion, MarkerKeys)>,
}

impl RepoView {
    fn keys(&self) -> Option<&MarkerKeys> {
        self.marker.as_ref().map(|(_, _, k)| k)
    }

    fn facts(&self) -> RepoFacts {
        let keys = self.keys();
        RepoFacts {
            master_root: self.tree.main.display().to_string(),
            marker: keys.is_some(),
            master_readonly: keys.is_none_or(|k| k.master_readonly),
            worktrees_dir: keys.map_or_else(
                || ".claude/worktrees".to_owned(),
                |k| k.worktrees_dir.clone(),
            ),
        }
    }
}

/// The Claude Code hook event a core event arrives as.
fn claude_event(kind: EventKind) -> &'static str {
    match kind {
        EventKind::SessionStart => "SessionStart",
        EventKind::PromptSubmit => "UserPromptSubmit",
        EventKind::ToolBefore => "PreToolUse",
        EventKind::TurnEnd => "Stop",
        EventKind::ContextCompact => "PreCompact",
        EventKind::SessionEnd => "SessionEnd",
    }
}

/// The hook commands the person's own Claude Code settings wire for
/// `event`. Only the user-level file counts: a repository's
/// `.claude/settings*.json` arrives with a clone and must never be able to
/// switch a foremAIn guard off.
fn user_hook_commands(env: &HookEnv, event: &str) -> Vec<String> {
    let dir = Harness::ClaudeCode.config_dir(&|k| env.get(k).map(str::to_owned));
    let Some(text) = dir.and_then(|d| std::fs::read_to_string(d.join(CLAUDE_USER_SETTINGS)).ok())
    else {
        return Vec::new();
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    v.get("hooks")
        .and_then(|h| h.get(event))
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|group| group.get("hooks").and_then(serde_json::Value::as_array))
        .flatten()
        .filter_map(|h| h.get("command").and_then(serde_json::Value::as_str))
        .map(str::to_owned)
        .collect()
}

/// True when hook `command` is the one `needle` names: a legacy script by
/// its file name (a word of the command whose last path component is
/// exactly the script), anything else as text in the command.
fn wires(command: &str, needle: &str) -> bool {
    if Path::new(needle).extension().is_some_and(|x| x == "sh") {
        command.split_whitespace().any(|w| {
            Path::new(w.trim_matches(|c| c == '"' || c == '\''))
                .file_name()
                .is_some_and(|n| n == needle)
        })
    } else {
        command.contains(needle)
    }
}

/// Inputs every handler shares.
struct Run<'a> {
    env: &'a HookEnv,
    harness: &'a str,
    event: &'a Event,
    /// The harness's hook input, as received.
    input: &'a str,
    cwd: PathBuf,
    repo: Option<RepoView>,
    from_plugin: bool,
    git_missing: bool,
    /// The bus named on the command line (`--bus`).
    bus: Option<&'a str>,
    /// The current branch, read once.
    branch: std::cell::OnceCell<Option<String>>,
    /// The person's own hook commands for this event, read once.
    user_hooks: std::cell::OnceCell<Vec<String>>,
}

impl Run<'_> {
    /// The handler stays silent: the plugin copy defers to the person's own
    /// settings when they wire foremAIn, or the legacy script this handler
    /// replaces, for this same event. A repository's settings never count.
    fn deferred(&self, legacy: &[&str]) -> bool {
        if !self.from_plugin {
            return false;
        }
        let commands = self
            .user_hooks
            .get_or_init(|| user_hook_commands(self.env, claude_event(self.event.kind)));
        let mut needles = vec!["foremain hook --harness claude-code"];
        needles.extend_from_slice(legacy);
        commands.iter().any(|c| needles.iter().any(|n| wires(c, n)))
    }

    fn marker(&self) -> Option<&MarkerKeys> {
        self.repo.as_ref().and_then(RepoView::keys)
    }

    fn log(&self, handler: &str, msg: &str) {
        if let Some(dir) = self.env.state_dir() {
            let line = format!(
                "{} {} {} {handler}: {msg}",
                foremain_core::session::rfc3339(self.env.now),
                self.harness,
                self.event.kind.name()
            );
            let _ = state::append_log(&dir.join("foremain.log"), &line);
        }
    }

    fn session_id(&self) -> Option<String> {
        self.event
            .session_id
            .clone()
            .or_else(|| self.env.first(&["FOREMAIN_SESSION_ID"]).map(str::to_owned))
    }

    /// True when `handler` may still run; past the budget it is skipped
    /// and the skip is logged.
    fn in_budget(&self, handler: &str) -> bool {
        if self.env.left().is_zero() {
            self.log(
                handler,
                "skipped: over the hook budget (FOREMAIN_HOOK_BUDGET_MS)",
            );
            false
        } else {
            true
        }
    }

    /// The current branch, read once per hook run.
    fn branch(&self) -> Option<String> {
        self.branch
            .get_or_init(|| self.repo.as_ref().and_then(|r| r.tree.branch()))
            .clone()
    }

    fn guard_context(&self) -> GuardContext {
        let mut ctx = GuardContext::new(&self.cwd.display().to_string());
        ctx.home = self.env.home().map(str::to_owned);
        ctx.repo = self.repo.as_ref().map(RepoView::facts);
        ctx.container_vm = self.container_vm_on();
        ctx.agent_refs = self
            .env
            .first(&["FOREMAIN_AGENT_REFS"])
            .map(str::to_owned)
            .or_else(|| self.marker().and_then(|k| k.agent_refs.clone()))
            .map_or(AgentRefsMode::Off, |m| AgentRefsMode::parse(&m));
        ctx.tmpdir = self.env.first(&["TMPDIR"]).map(str::to_owned);
        ctx.env_allow = guard::overrides_in(self.env.vars.iter());
        ctx
    }

    /// The container-VM guard: the person's environment, then the repo
    /// marker turn it on; an opt-out variable or
    /// sentinel file turns it off again.
    fn container_vm_on(&self) -> bool {
        let env = self.env;
        let cfg = env.config_dir();
        let on = match env.get("FOREMAIN_CONTAINER_VM_GUARD") {
            Some(v) => truthy(v),
            None => self.marker().and_then(|k| k.container_vm).unwrap_or(false),
        };
        if !on {
            return false;
        }
        if env.get("FOREMAIN_CONTAINER_VM_OK") == Some("1") {
            return false;
        }
        let mut sentinels: Vec<PathBuf> = Vec::new();
        if let Some(c) = &cfg {
            sentinels.push(c.join("foremain/container-vm-allowed"));
        }
        for s in env
            .get("FOREMAIN_CONTAINER_VM_SENTINELS")
            .unwrap_or("")
            .split(':')
            .filter(|s| !s.is_empty())
        {
            if let Some(p) = path::expand_tilde(s, env.home()) {
                sentinels.push(PathBuf::from(p));
            }
        }
        !sentinels.iter().any(|p| p.is_file())
    }
}

/// Options from the `foremain hook` command line.
#[derive(Debug, Clone, Default)]
pub struct Opts {
    /// Set by the Claude Code plugin's wiring.
    pub from_plugin: bool,
    /// `--bus`: the bus to deliver from.
    pub bus: Option<String>,
    /// `--repo`: the repository, for hooks that run outside it.
    pub repo: Option<String>,
    /// `--session`: the session id, in place of the hook input's.
    pub session: Option<String>,
}

/// Run one hook.
pub fn run(harness: &str, event_name: &str, opts: &Opts) -> ExitCode {
    let Some(kind) = EventKind::parse(event_name) else {
        eprintln!(
            "foremain hook: unknown event '{event_name}'\nwhy: the core events are {}\nfix: foremain hook --harness <harness> <event>",
            EventKind::ALL.map(EventKind::name).join(", ")
        );
        return ExitCode::from(1);
    };
    if Harness::parse(harness).is_none() {
        let built = Harness::ALL.map(Harness::name).join(", ");
        if PLANNED.iter().any(|(h, _)| *h == harness) {
            eprintln!(
                "foremain hook: the {harness} adapter is {} (design 17)\nwhy: the built adapters are {built}\nfix: use one of those, or the git fallback: foremain adapter install git",
                foremain_core::NOT_BUILT,
            );
        } else {
            let known: Vec<&str> = Harness::ALL
                .map(Harness::name)
                .into_iter()
                .chain(PLANNED.iter().map(|(h, _)| *h))
                .collect();
            eprintln!(
                "foremain hook: unknown harness '{harness}'\nwhy: known harnesses are {}\nfix: foremain hook --harness claude-code <event>",
                known.join(", ")
            );
        }
        return ExitCode::from(1);
    }
    let mut raw = Vec::new();
    let read = std::io::stdin()
        .take(MAX_INPUT + 1)
        .read_to_end(&mut raw)
        .map_err(|e| format!("reading hook input failed: {e}"));
    let input = read.and_then(|_| input_text(&raw));
    let env = HookEnv::from_process();
    // Every child this hook starts (git, bus, ps) ends by the budget.
    foremain_sys::proc::set_deadline(env.deadline);
    // A panic is reported in foremain.log, never on standard error, which a
    // harness may hand to the agent beside a refusal (design 13.3).
    std::panic::set_hook(Box::new(|_| {}));
    let rendered = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        handle(
            harness,
            kind,
            input.as_ref().copied().map_err(String::as_str),
            &env,
            opts,
        )
    })) {
        Ok(r) => r,
        Err(p) => {
            // A handler that fails internally allows (design 13.3).
            log_to(
                &env,
                harness,
                kind,
                "hook",
                &format!("panicked: {}", panic_text(&*p)),
            );
            foremain_adapters::Rendered::default()
        }
    };
    if !rendered.stdout.is_empty() {
        print!("{}", rendered.stdout);
    }
    if !rendered.stderr.is_empty() {
        eprint!("{}", rendered.stderr);
    }
    ExitCode::from(rendered.exit)
}

/// The hook input as text, or why it cannot be read.
fn input_text(raw: &[u8]) -> Result<&str, String> {
    if raw.len() as u64 > MAX_INPUT {
        return Err(format!(
            "hook input is over the {} MiB limit",
            MAX_INPUT / (1024 * 1024)
        ));
    }
    std::str::from_utf8(raw).map_err(|e| format!("hook input is not UTF-8: {e}"))
}

/// Parse a harness's hook input. A name with no built adapter is an error,
/// never another harness's format.
fn parse(harness: &str, kind: EventKind, input: &str) -> Result<Event, String> {
    Harness::parse(harness)
        .ok_or_else(|| format!("no adapter for harness '{harness}'"))?
        .parse_input(kind, input)
}

/// Render an outcome in a harness's format; nothing for a name with no
/// built adapter (`run` refuses those before any input is read).
fn render(harness: &str, kind: EventKind, outcome: &Outcome) -> foremain_adapters::Rendered {
    Harness::parse(harness).map_or_else(foremain_adapters::Rendered::default, |h| {
        h.render(kind, outcome)
    })
}

/// `--repo`: a hook that runs outside the project (Hermes's gateway) reports
/// the gateway's directory. The named repository replaces it, unless the
/// event's directory is inside the same repository (a worktree of it).
fn apply_repo(event: &mut Event, repo: &str) {
    let named = PathBuf::from(repo);
    let same = event
        .cwd
        .as_deref()
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .and_then(|p| facts::tree_of(&p))
        .zip(facts::tree_of(&named))
        .is_some_and(|(a, b)| a.main == b.main);
    if !same {
        event.cwd = Some(named.display().to_string());
    }
}

/// Handle one hook input (`Err` when it could not be read) and render the
/// harness's output.
pub fn handle(
    harness: &str,
    kind: EventKind,
    input: Result<&str, &str>,
    env: &HookEnv,
    opts: &Opts,
) -> foremain_adapters::Rendered {
    let started = std::time::Instant::now();
    let started_at = std::time::SystemTime::now();
    let from_plugin = opts.from_plugin;
    let parsed = input.map_err(str::to_owned).and_then(|input| {
        parse(harness, kind, input).map(|mut e| {
            if let Some(s) = opts.session.as_deref().filter(|s| !s.is_empty()) {
                e.session_id = Some(s.to_owned());
            }
            if let Some(r) = opts.repo.as_deref().filter(|r| !r.is_empty()) {
                apply_repo(&mut e, r);
            }
            (input, e)
        })
    });
    let (input, event) = match parsed {
        Ok(p) => p,
        Err(e) => {
            log_to(env, harness, kind, "input", &e);
            if kind == EventKind::ToolBefore {
                return refuse_unread(harness, kind, env, &e);
            }
            return foremain_adapters::Rendered::default();
        }
    };
    let cwd = event
        .cwd
        .as_deref()
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| env.process_cwd.clone())
        .unwrap_or_else(|| PathBuf::from("/"));
    let git_missing =
        event.kind == EventKind::SessionStart && !facts::on_path("git", env.get("PATH"));
    let repo = facts::tree_of(&cwd).map(|tree| {
        let mut dirs: Vec<&Path> = vec![&tree.toplevel, &tree.main];
        let project = env.get("CLAUDE_PROJECT_DIR").map(PathBuf::from);
        if let Some(p) = &project {
            dirs.push(p);
        }
        let marker = facts::find_marker(&dirs);
        RepoView { tree, marker }
    });
    let run = Run {
        env,
        harness,
        event: &event,
        input,
        cwd,
        repo,
        from_plugin,
        git_missing,
        bus: opts.bus.as_deref().filter(|b| !b.is_empty()),
        branch: std::cell::OnceCell::new(),
        user_hooks: std::cell::OnceCell::new(),
    };
    if run.deferred(&[]) {
        // The repo wires foremAIn itself; the plugin copy stays silent.
        return foremain_adapters::Rendered::default();
    }
    let outcome = dispatch(&run);
    record_lens(&run, &outcome);
    // The event as parsed: a Hermes first turn is a session start.
    let rendered = render(harness, event.kind, &outcome);
    // Bookkeeping runs after the decision is rendered, so a failure in it
    // cannot cost the hook a refusal.
    if let Some(r) = &outcome.refusal {
        contain(&run, "audit", || audit(&run, r));
    }
    let latency = started.elapsed();
    contain(&run, "otel.spool", || {
        otel_spool(&run, &outcome, started_at, latency);
    });
    if let Some(e) = env.user_config_broken() {
        run.log("user-config", &format!("{e}; this hook used the defaults"));
    }
    rendered
}

/// The live path of design 26.3: one spool line per event when an OTLP
/// endpoint is set, and a detached flush at most once a minute at turn end
/// and session end. Fails open: errors go to the log, never to the decision.
fn otel_spool(run: &Run, outcome: &Outcome, started_at: std::time::SystemTime, latency: Duration) {
    let (Some(state), Some(id)) = (run.env.state_dir(), run.session_id()) else {
        return;
    };
    let config = run.env.config_dir().map(|c| c.join("foremain"));
    if crate::otel::send::endpoint(|k| run.env.get(k).map(str::to_owned), config.as_deref())
        .is_none()
    {
        return;
    }
    let dir = crate::otel::live::dir(&state);
    let (decision, guard) = if let Some(r) = &outcome.refusal {
        ("deny", r.guard.id().to_owned())
    } else if outcome.send_back.is_some() {
        ("send-back", String::new())
    } else if run.event.kind == EventKind::ToolBefore {
        ("allow", String::new())
    } else {
        ("info", String::new())
    };
    let mut line = crate::otel::live::SpoolLine {
        ts_ns: started_at
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(0)),
        machine: crate::usage::machine(),
        harness: run.harness.to_owned(),
        session: id,
        kind: run.event.kind.name().to_owned(),
        decision: decision.to_owned(),
        guard,
        latency_us: u64::try_from(latency.as_micros()).unwrap_or(u64::MAX),
        ..Default::default()
    };
    if let Some(t) = &run.event.tool {
        line.tool(t);
    }
    if let Err(e) = crate::otel::live::spool(&dir, &line) {
        run.log("otel.spool", &e.to_string());
    }
    if matches!(run.event.kind, EventKind::TurnEnd | EventKind::SessionEnd)
        && let Err(e) = crate::otel::live::maybe_flush(&dir, run.env.now)
    {
        run.log("otel.flush", &e.to_string());
    }
}

/// A tool call whose input could not be read or parsed is refused: the
/// guards cannot see what it would do, and an unread call is never allowed.
fn refuse_unread(
    harness: &str,
    kind: EventKind,
    env: &HookEnv,
    why: &str,
) -> foremain_adapters::Rendered {
    let refusal = guard::Refusal {
        guard: guard::GuardId::HookInput,
        what: "a tool call whose hook input could not be read".to_owned(),
        text: format!(
            "Refused: a tool call whose hook input foremAIn could not read.\n\nWhy: {why}. Without the input the guards cannot see what the tool would do, so the call is refused rather than run unchecked.\n\nInstead: retry the call smaller (split a very large write into parts). If it repeats, run `foremain doctor` and read foremain.log."
        ),
    };
    let outcome = Outcome {
        refusal: Some(refusal),
        ..Outcome::default()
    };
    let rendered = render(harness, kind, &outcome);
    if let (Some(dir), Some(r)) = (env.state_dir(), &outcome.refusal) {
        let line = serde_json::json!({
            "schema_version": 1,
            "at": foremain_core::session::rfc3339(env.now),
            "kind": "guard.refusal",
            "harness": harness,
            "session_id": serde_json::Value::Null,
            "guard": r.guard.id(),
            "what": r.what,
        });
        let _ = contained(|| {
            let _ = state::append_log(&dir.join("audit.jsonl"), &line.to_string());
        });
    }
    rendered
}

/// Run one bookkeeping step (registry, audit) so that a panic in it is
/// logged and the hook goes on to its decision.
fn contain(run: &Run, what: &str, f: impl FnOnce()) {
    if let Some(msg) = contained(f) {
        run.log(what, &format!("panicked: {msg}"));
    }
}

/// Run `f` and keep its value; a panic is logged and gives `None`.
fn contained_value<T>(run: &Run, what: &str, f: impl FnOnce() -> T) -> Option<T> {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(v) => Some(v),
        Err(p) => {
            run.log(what, &format!("panicked: {}", panic_text(&*p)));
            None
        }
    }
}

/// Run `f`; the panic message when it panicked.
fn contained(f: impl FnOnce()) -> Option<String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
        .err()
        .map(|p| panic_text(&*p))
}

/// The message a panic carried.
fn panic_text(p: &(dyn std::any::Any + Send)) -> String {
    p.downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "no message".to_owned())
}

/// One line in `foremain.log`, for failures before a [`Run`] exists.
fn log_to(env: &HookEnv, harness: &str, kind: EventKind, handler: &str, msg: &str) {
    if let Some(dir) = env.state_dir() {
        let line = format!(
            "{} {harness} {} {handler}: {msg}",
            foremain_core::session::rfc3339(env.now),
            kind.name()
        );
        let _ = state::append_log(&dir.join("foremain.log"), &line);
    }
}

/// Owner and party for the registry (design 20.1), looked up once, at
/// session start; later events keep what the entry already holds.
fn identity(run: &Run) -> Option<foremain_core::team::Attribution> {
    if run.event.kind != EventKind::SessionStart {
        return None;
    }
    let env = foremain_bus::env::Env::from_pairs(run.env.vars.iter());
    let owner = foremain_bus::identity::owner(&env, &run.cwd);
    let party =
        foremain_bus::location::load_config(&env).map_or_else(|_| String::new(), |c| c.party);
    Some(foremain_core::team::Attribution::new(&owner, &party))
}

fn record_lens(run: &Run, outcome: &Outcome) {
    let (Some(dir), Some(id)) = (run.env.state_dir(), run.session_id()) else {
        return;
    };
    let branch = run.branch();
    let track = branch
        .as_deref()
        .and_then(handlers::track_of_branch)
        .map(str::to_owned);
    let ev = foremain_core::lens::from_hook(
        run.env.now,
        run.harness,
        &id,
        &run.cwd.display().to_string(),
        branch,
        track,
        run.event,
        outcome,
    );
    if let Err(e) = state::record_lens_event(&dir, &ev) {
        run.log("lens.record", &e.to_string());
    }
}

fn heartbeat(run: &Run) {
    contain(run, names::REGISTRY_HEARTBEAT, || heartbeat_inner(run));
}

fn heartbeat_inner(run: &Run) {
    let (Some(dir), Some(id)) = (run.env.state_dir(), run.session_id()) else {
        return;
    };
    let repo = run.repo.as_ref();
    let track = run
        .branch()
        .and_then(|b| handlers::track_of_branch(&b).map(str::to_owned));
    if let Err(e) = state::heartbeat(
        &dir,
        run.harness,
        &id,
        run.event.kind,
        run.env.now,
        repo.map(|r| r.tree.main.display().to_string()),
        repo.map(|r| r.tree.toplevel.display().to_string()),
        track,
        identity(run),
        &run.env.vars,
    ) {
        run.log(names::REGISTRY_HEARTBEAT, &e.to_string());
    }
}

fn dispatch(run: &Run) -> Outcome {
    let mut out = Outcome::default();
    match run.event.kind {
        EventKind::SessionStart => {
            heartbeat(run);
            continuity_record(run);
            if run.in_budget(names::VERIFY_CHECK) {
                contain(run, names::VERIFY_CHECK, || verify::remember_start(run));
            }
            if !run.deferred(&["session-bus-tail.sh"]) && run.in_budget(names::BUS_DELIVER) {
                wired::bus_deliver(run, &mut out);
            }
            if let Some(k) = run.marker()
                && !run.deferred(&["Concurrency governance", "context-concurrency.sh"])
            {
                out.context.push(handlers::track_context(&k.tracker_dir));
                claim_warnings(run, &k.tracker_dir, &mut out);
            }
            if !run.deferred(&["session-start-coldstart.sh"]) && run.in_budget("coldstart.fire") {
                let fired = crate::tools::coldstart::fire_for(&run.cwd, &run.env.vars);
                out.notices.extend(fired.notice);
                out.context.extend(fired.context);
            }
            if !run.deferred(&["scratch-sweep-hook.sh"]) && run.in_budget("scratch.stale") {
                wired::scratch_stale(run, &mut out);
            }
            if run.in_budget("issue.check") {
                contain(run, "issue.check", || issue::session_start(run, &mut out));
            }
            if let Some(k) = run.marker().filter(|k| k.load_error.is_none())
                && !k.ignored_keys.is_empty()
            {
                out.notices.push(format!(
                    "foremain: .foremain.yaml has keys this version does not read ({}); they are ignored and the other keys apply.\nfix: upgrade foremain",
                    k.ignored_keys.join(", ")
                ));
            }
            if let Some(err) = run.marker().and_then(|k| k.load_error.as_ref()) {
                out.notices.push(format!(
                    "foremain: the repo marker did not load; the guards use their defaults (main checkout read-only).\n{err}"
                ));
            }
            if run.git_missing {
                out.notices.push(
                    "foremain: git was not found on PATH.\nwhy: the guards read git facts to decide; without git the main-checkout guard cannot tell a worktree from the main checkout.\nfix: install git and put it on PATH, then run foremain doctor".into(),
                );
            }
            let tab_title = run.marker().is_some_and(|k| k.tab_title)
                || run.env.get("FOREMAIN_TAB_TITLE").is_some_and(truthy);
            if tab_title && !run.deferred(&["Session tab title naming", "context-tab-title.sh"]) {
                out.context.push(handlers::TAB_TITLE_CONTEXT.to_owned());
            }
        }
        EventKind::PromptSubmit => {
            heartbeat(run);
            continuity_record(run);
            if !run.deferred(&["session-bus-tail.sh"]) && run.in_budget(names::BUS_DELIVER) {
                wired::bus_deliver(run, &mut out);
            }
            if run.in_budget(names::ASKS_DELIVER) {
                asks_deliver(run, &mut out);
            }
            if !run.deferred(&["scratch-sweep-hook.sh"]) && run.in_budget("scratch.watch") {
                wired::scratch_watch(run, &mut out);
            }
        }
        EventKind::ToolBefore => {
            heartbeat(run);
            tool_before(run, &mut out);
        }
        EventKind::TurnEnd => {
            heartbeat(run);
            // The check is the point of this hook and has its own time
            // limit (`check_timeout`), so the hook budget does not skip it.
            contain(run, names::VERIFY_CHECK, || verify::check(run, &mut out));
            if run.in_budget(names::HANDOFF_NUDGE) {
                turn_end_nudges(run, &mut out);
            }
        }
        EventKind::ContextCompact => {
            heartbeat(run);
            if let Some(repo) = &run.repo
                && repo.marker.is_some()
                && !run.deferred(&["precompact-handoff.sh"])
            {
                let on_track = run
                    .branch()
                    .is_some_and(|b| handlers::track_of_branch(&b).is_some());
                if on_track || facts::dirty(&repo.tree.toplevel) {
                    out.context.push(handlers::COMPACT_NUDGE.to_owned());
                }
            }
        }
        EventKind::SessionEnd => {
            heartbeat(run);
            continuity_record(run);
            if !run.deferred(&["scratch-sweep-hook.sh"]) {
                wired::scratch_remove_own(run);
            }
        }
    }
    out
}

/// Other people's claims on the paths of this branch's track (design 20.2),
/// read from the bus at session start.
fn claim_warnings(run: &Run, tracker_dir: &str, out: &mut Outcome) {
    let Some(name) = run
        .branch()
        .and_then(|b| handlers::track_of_branch(&b).map(str::to_owned))
    else {
        return;
    };
    let Some((top, _)) = foremain_bus::location::git_roots(&run.cwd) else {
        return;
    };
    let Ok(bytes) = std::fs::read(top.join(tracker_dir).join(format!("{name}.yaml"))) else {
        return;
    };
    let Ok(t) = foremain_core::track::Track::parse(&bytes) else {
        return;
    };
    let paths = if t.paths.is_empty() { t.scope } else { t.paths };
    let env = foremain_bus::Env::from_vars(&run.env.vars);
    for w in crate::claims::context_warnings(&env, &run.cwd, &paths) {
        out.context.push(format!("Claim overlap: {w}"));
    }
}

/// `continuity.record` (design 36.2): keep this session's ledger entry.
fn continuity_record(run: &Run) {
    // A session's end is recorded even past the budget: it is the last
    // chance to close the entry.
    if run.event.kind != EventKind::SessionEnd && !run.in_budget("continuity.record") {
        return;
    }
    contain(run, "continuity.record", || continuity_record_inner(run));
}

fn continuity_record_inner(run: &Run) {
    let sid = run.session_id();
    let cwd = run.event.cwd.clone();
    if let Err(e) = crate::sessions::ledger::from_hook_event(
        run.event.kind,
        sid.as_deref(),
        cwd.as_deref(),
        run.input,
        run.harness,
    ) {
        run.log("continuity.record", &e);
    }
}

/// `asks.deliver` (design 9): answers to this session's asks, delivered
/// exactly once into its next turn.
fn asks_deliver(run: &Run, out: &mut Outcome) {
    let (Some(dir), Some(id)) = (run.env.state_dir(), run.session_id()) else {
        return;
    };
    // An answer given on another machine (the phone page, the person's
    // other computer, the teammate the ask was routed to) is recorded here
    // first, so it is delivered like a local one.
    let env = foremain_bus::Env::from_vars(&run.env.vars);
    let remote = crate::sessions::ask_sync::open(&env, &run.cwd).and_then(|o| {
        o.map(|o| crate::sessions::ask_sync::team(&env).map(|t| (o, t)))
            .transpose()
    });
    match remote {
        Ok(Some((opened, team))) => {
            let events = crate::sessions::ask_sync::events(
                &opened,
                &crate::sessions::ask_sync::namespaces(team.as_ref()),
            );
            crate::sessions::ask_sync::apply_remote(
                &dir.join("asks"),
                &events,
                team.as_ref(),
                run.env.now,
            );
        }
        Ok(None) => {}
        Err(e) => {
            run.log(names::ASKS_DELIVER, &e);
            out.context
                .push(format!("Answers from other machines were not read: {e}"));
        }
    }
    match crate::sessions::asks::deliver(&dir.join("asks"), run.harness, &id, run.env.now) {
        Ok(Some(text)) => out.context.push(text),
        Ok(None) => {}
        Err(e) => run.log(names::ASKS_DELIVER, &e),
    }
}

fn tool_before(run: &Run, out: &mut Outcome) {
    let Some(tool) = &run.event.tool else { return };
    let ctx = run.guard_context();
    let facts = GitFacts::default();
    let refusal = match tool {
        Tool::Shell { command } if !command.trim().is_empty() => {
            let parsed = foremain_shell::parse(command);
            let mut r = guard::check_shell(&parsed, &ctx, &facts);
            // A plugin copy defers to the repo's own wiring of that guard.
            if let Some(ref_) = &r {
                let legacy: &[&str] = match ref_.guard {
                    guard::GuardId::DestructiveGit => &["pretooluse-destructive-git-guard.sh"],
                    guard::GuardId::MainCheckout => &["pretooluse-master-worktree-git-guard.sh"],
                    guard::GuardId::ContainerVm => &[
                        "pretooluse-docker-desktop-guard.sh",
                        "pretooluse-destructive-git-guard.sh",
                    ],
                    guard::GuardId::AgentRefs => &[
                        "pretooluse-agent-reference-guard.sh",
                        "pretooluse-destructive-git-guard.sh",
                    ],
                    guard::GuardId::IssueClaim
                    | guard::GuardId::Inchworm
                    | guard::GuardId::WorktreePath
                    | guard::GuardId::WaitInTurn
                    | guard::GuardId::BuildPlacement
                    | guard::GuardId::HomeRoot
                    | guard::GuardId::HookInput => &[],
                };
                if run.deferred(legacy) {
                    r = None;
                }
            }
            // guard.inchworm runs after the safety guards, and a fault in it
            // allows (design 13.3).
            if r.is_none() && !run.deferred(&["inchworm-gate.py"]) {
                r = contained_value(run, "guard.inchworm", || {
                    inchworm::check(run, command, &parsed)
                })
                .flatten();
            }
            // guard.wait-in-turn, only where the harness can run the call
            // in the background (design 9); a fault in it allows.
            if r.is_none()
                && let Some(call) = run.event.shell_call
                && !run.deferred(&["pretooluse-wait-in-turn-guard.sh"])
            {
                r = contained_value(run, "guard.wait-in-turn", || {
                    wait::check(run, command, &parsed, call, &ctx, &facts)
                })
                .flatten();
            }
            // guard.build-placement: heavy work on a machine marked
            // interactive goes to a build machine (design 30.9); a fault in
            // it allows.
            if r.is_none()
                && let Some(v) = contained_value(run, "guard.build-placement", || {
                    placement::check(run.env, command, &parsed, &ctx)
                })
            {
                r = v.refusal;
                out.notices.extend(v.notes);
                for o in &v.overrides {
                    contain(run, "audit", || {
                        let guard = guard::GuardId::BuildPlacement;
                        audit_line(run, "guard.override", guard, &o.what, Some(&o.reason));
                    });
                }
            }
            r
        }
        Tool::Write { tool, path } => guard::check_write(path, tool, &ctx)
            .filter(|_| !run.deferred(&["pretooluse-master-worktree-write-guard.sh"])),
        Tool::Writes { tool, paths } => paths
            .iter()
            .find_map(|p| guard::check_write(p, tool, &ctx))
            .filter(|_| !run.deferred(&["pretooluse-master-worktree-write-guard.sh"])),
        _ => None,
    };
    let refusal = refusal.or_else(|| issue::tool_before(run, tool, out));
    let mut refusal = refusal;
    if let (Some(r), Some(err)) = (
        &mut refusal,
        run.marker().and_then(|k| k.load_error.as_ref()),
    ) && r.guard == guard::GuardId::MainCheckout
    {
        r.text.push_str(&format!(
            "\n\nThe repo marker did not load, so the main-checkout guard uses its defaults:\n{err}"
        ));
    }
    out.refusal = refusal;
}

/// Append a refusal to the local audit log (design 14.3).
fn audit(run: &Run, r: &guard::Refusal) {
    audit_line(run, "guard.refusal", r.guard, &r.what, None);
}

/// One line of the audit log: a refusal, or an override with its reason.
fn audit_line(run: &Run, kind: &str, guard: guard::GuardId, what: &str, reason: Option<&str>) {
    let Some(dir) = run.env.state_dir() else {
        return;
    };
    let mut line = serde_json::json!({
        "schema_version": 1,
        "at": foremain_core::session::rfc3339(run.env.now),
        "kind": kind,
        "harness": run.harness,
        "session_id": run.session_id(),
        "guard": guard.id(),
        "what": what,
    });
    if let Some(reason) = reason {
        line["reason"] = reason.into();
    }
    if let Err(e) = state::append_log(&dir.join("audit.jsonl"), &line.to_string()) {
        run.log("audit", &e.to_string());
    }
}

fn turn_end_nudges(run: &Run, out: &mut Outcome) {
    let Some(repo) = &run.repo else { return };
    let Some(keys) = repo.keys() else { return };
    let Some(branch) = run.branch() else { return };
    let Some(track) = handlers::track_of_branch(&branch) else {
        return;
    };
    // handoff.nudge: a dirty track branch, at most once per window.
    if !run.deferred(&["stop-handoff-throttle.sh"]) && facts::dirty(&repo.tree.toplevel) {
        let window = run
            .env
            .first(&[
                "FOREMAIN_HANDOFF_STOP_THROTTLE_MIN",
                "HANDOFF_STOP_THROTTLE_MIN",
            ])
            .and_then(|v| v.parse().ok())
            .unwrap_or(HANDOFF_WINDOW_MIN);
        let baton_age = facts::last_baton(&repo.tree.toplevel, track)
            .map(|t| u64::try_from(run.env.now - t).unwrap_or(0))
            .into_iter()
            .chain(state::age_secs(
                &repo
                    .tree
                    .toplevel
                    .join(".claude/handoff")
                    .join(format!("{track}.last")),
                run.env.now,
            ))
            .min();
        let stamp = run
            .env
            .state_dir()
            .zip(run.session_id())
            .and_then(|(d, id)| {
                foremain_core::session::file_name(run.harness, &id)
                    .map(|n| d.join("throttle").join(format!("handoff-nudge-{n}")))
            });
        let nudge_age = stamp.as_ref().and_then(|s| state::age_secs(s, run.env.now));
        if handlers::handoff_due(baton_age, nudge_age, window) {
            out.notices.push(handlers::stop_nudge(track, window));
            if let Some(s) = &stamp
                && let Err(e) = state::write_volatile(s, b"")
            {
                run.log(names::HANDOFF_NUDGE, &e.to_string());
            }
        }
    }
    // track.release-reminder: only when this session holds a track, read as
    // a track branch whose record exists.
    let record = Path::new(&keys.tracker_dir).join(format!("{track}.yaml"));
    let holds = [&repo.tree.toplevel, &repo.tree.main]
        .iter()
        .any(|d| d.join(&record).is_file());
    if holds && !run.deferred(&["Concurrency governance", "stop-release-reminder.sh"]) {
        out.notices.push(handlers::release_reminder(track));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_over_the_limit_or_not_utf8_is_unreadable() {
        assert_eq!(input_text(b"{}"), Ok("{}"));
        assert!(input_text(b"{\xff}").unwrap_err().contains("not UTF-8"));
        let big = vec![b' '; usize::try_from(MAX_INPUT).unwrap() + 1];
        assert!(
            input_text(&big)
                .unwrap_err()
                .contains("over the 64 MiB limit")
        );
    }

    #[test]
    fn a_panicking_step_is_contained_and_reported() {
        let mut after = false;
        assert_eq!(
            contained(|| panic!("boom {}", 1)),
            Some("boom 1".to_owned())
        );
        assert_eq!(
            contained(|| std::panic::panic_any(7_u8)),
            Some("no message".to_owned())
        );
        assert_eq!(contained(|| after = true), None);
        assert!(after);
    }
}
