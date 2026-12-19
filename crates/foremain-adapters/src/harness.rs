//! What foremAIn knows about each [`Harness`]: one [`HarnessSpec`] per
//! adapter module, read through [`HarnessExt`], so callers ask the spec
//! instead of comparing strings with a default arm. The harness list itself
//! is `foremain_core::harness::Harness`.
//!
//! A `Harness` value is always a built adapter. Harnesses that `foremain
//! run` can start but that have no adapter yet are in [`PLANNED`].

use std::path::{Path, PathBuf};

use foremain_core::event::{EventKind, Outcome};

use crate::files::FileWiring;
use crate::{Rendered, antigravity, claude_code, codex, gemini, hermes, pi};

pub use foremain_core::harness::Harness;

/// Harnesses with no adapter yet, and the program `foremain run` starts for
/// each (design 17, phase 12).
pub const PLANNED: &[(&str, &str)] = &[
    ("cursor", "cursor-agent"),
    ("opencode", "opencode"),
    ("aider", "aider"),
];

/// Where a harness keeps its configuration: a variable that names the
/// directory, else a directory under the home directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConfigDir {
    /// The variable (`CLAUDE_CONFIG_DIR`); empty counts as unset.
    pub var: &'static str,
    /// The default under `HOME` (`.claude`).
    pub under_home: &'static str,
}

/// How foremAIn starts the harness itself: Overwatch, the headless
/// reviews, `foremain loop` and `foremain drive`.
#[derive(Debug, Clone, Copy)]
pub struct Launch {
    /// The flag that skips the harness's permission prompts.
    pub skip_permissions: &'static str,
    /// The flag that starts a session with an id the caller chooses;
    /// `None` where the harness always makes its own.
    pub session_id: Option<&'static str>,
    /// The argv of a headless run of a prompt, with a turn limit where the
    /// harness takes one.
    pub headless: fn(&str, u32) -> Vec<String>,
    /// The argv of an interactive session with a name, where the harness
    /// names sessions.
    pub interactive: fn(&str) -> Vec<String>,
    /// The argv of a `foremain review` turn: it reads and searches and can
    /// change nothing.
    pub review: fn(&ReviewTurn<'_>) -> Vec<String>,
    /// The argv of a `foremain loop` turn: it edits the work tree without
    /// asking.
    pub loop_turn: fn(&LoopTurn<'_>) -> Vec<String>,
    /// The argv of a turn `foremain drive` runs for another computer.
    pub driven: fn(&DrivenTurn<'_>) -> Vec<String>,
    /// Whether a driven turn with `resume` continues the session, so a
    /// driven session takes further messages.
    pub driven_resumes: bool,
}

/// What a `foremain review` turn is given.
#[derive(Debug, Clone, Copy)]
pub struct ReviewTurn<'a> {
    /// The program started in place of the harness's own.
    pub program: Option<&'a str>,
    /// The work tree under review.
    pub dir: &'a Path,
    /// The model, where one is named.
    pub model: Option<&'a str>,
    /// The spending cap in US dollars, as given on the command line.
    pub budget: &'a str,
    /// The prompt.
    pub prompt: &'a str,
}

/// What a `foremain loop` turn is given.
#[derive(Debug, Clone, Copy)]
pub struct LoopTurn<'a> {
    /// The program started in place of the harness's own.
    pub program: Option<&'a str>,
    /// The loop's work tree.
    pub dir: &'a Path,
    /// The spending cap in US dollars.
    pub max_budget_usd: f64,
    /// The turn limit.
    pub max_turns: u32,
    /// The prompt.
    pub prompt: &'a str,
}

/// What a turn `foremain drive` runs is given.
#[derive(Debug, Clone, Copy)]
pub struct DrivenTurn<'a> {
    /// What the turn may do; no mode skips permission checks.
    pub mode: foremain_core::drive::Mode,
    /// The turn limit.
    pub max_turns: u32,
    /// The spending cap in US dollars.
    pub max_budget_usd: f64,
    /// The harness's own session id.
    pub session: &'a str,
    /// The worktree the turn runs in.
    pub dir: &'a str,
    /// The message.
    pub text: &'a str,
    /// Whether the turn continues the session rather than starting it.
    pub resume: bool,
}

/// Where a harness keeps its own session files, and how a file names its
/// session.
#[derive(Debug, Clone, Copy)]
pub struct TranscriptDir {
    /// The directory under the harness's configuration directory
    /// (`projects`).
    pub under_config: &'static str,
    /// How many folders below that directory a session file sits, least and
    /// most: one folder per project for Claude Code and pi (1, 1), dated
    /// folders for Codex (0 to 4).
    pub depth: (u8, u8),
    /// The session id in a session file's name; `None` for any other file.
    pub session_id: fn(&str) -> Option<&str>,
    /// The configuration directories [`Self::under_config`] is read under.
    pub roots: TranscriptRoots,
}

/// The configuration directories a harness's session files are read under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranscriptRoots {
    /// Every Claude Code account's configuration directory.
    ClaudeAccounts,
    /// The harness's own directory: the variable when it holds an absolute
    /// path, else the directory under the home directory.
    Own(ConfigDir),
}

/// The hook that puts bus events into a session's context: which hook
/// events start a session, and how the hook's output wraps the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeliveryHook {
    /// How the hook's standard output carries the text.
    pub format: DeliveryFormat,
    /// Hook events, besides `SessionStart`, that start a session.
    pub extra_session_start_events: &'static [&'static str],
    /// Whether a hook input marked as the session's first turn starts a
    /// session.
    pub first_turn_starts_session: bool,
}

impl DeliveryHook {
    /// Whether `event`, or a first turn, starts a session by this hook's
    /// own rule (`SessionStart` does for every harness).
    pub fn starts_session(&self, event: &str, first_turn: bool) -> bool {
        self.extra_session_start_events.contains(&event)
            || (self.first_turn_starts_session && first_turn)
    }

    /// `text` as the hook prints it for hook event `event`.
    pub fn wrap(&self, event: &str, text: String) -> String {
        match self.format {
            DeliveryFormat::Plain => text,
            DeliveryFormat::HermesContext => {
                format!("{}\n", serde_json::json!({ "context": text }))
            }
            DeliveryFormat::GeminiAdditionalContext => format!(
                "{}\n",
                serde_json::json!({"hookSpecificOutput": {"hookEventName": event, "additionalContext": text}})
            ),
        }
    }
}

/// How a delivery hook's standard output carries the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryFormat {
    /// The text as is.
    Plain,
    /// `{"context": text}` and a newline; the string is added to the turn's
    /// user message.
    HermesContext,
    /// `{"hookSpecificOutput": {"hookEventName": event, "additionalContext":
    /// text}}` and a newline; the CLI rejects any other text on standard
    /// output.
    GeminiAdditionalContext,
}

/// How `adapter install|uninstall|status` wires a harness.
#[derive(Debug, Clone, Copy)]
pub enum Wiring {
    /// foremAIn is the harness's plugin: the command writes nothing and
    /// prints this text for the verb it was given.
    Plugin(fn(&str) -> String),
    /// Config files the command reads, changes and checks.
    Files(FileWiring),
}

/// A harness's per-session temp root from a variable lookup and the user id.
pub type ScratchRoot = fn(&dyn Fn(&str) -> Option<String>, u32) -> PathBuf;

/// Everything foremAIn knows about one harness's adapter: each adapter
/// module has one, `SPEC`, and [`spec`] finds it. Adding a harness is one
/// module with its `SPEC` and one arm in [`spec`].
#[derive(Debug)]
pub struct HarnessSpec {
    /// The harness.
    pub harness: Harness,
    /// The program `foremain run <harness>` starts by default.
    pub program: &'static str,
    /// The harness version whose hook format the adapter targets, where the
    /// adapter names one.
    pub target_version: Option<&'static str>,
    /// The pre-tool matcher the harness's wiring carries; `None` when its
    /// extension forwards every tool call.
    pub pre_tool_matcher: Option<&'static str>,
    /// The harness's hook input for a kind of event as a core event.
    pub parse_input: fn(EventKind, &str) -> Result<foremain_core::event::Event, String>,
    /// An outcome in the harness's output format for a kind of event.
    pub render: fn(EventKind, &Outcome) -> Rendered,
    /// The tool names the adapter turns into a shell command or a file
    /// write.
    pub parsed_tools: fn() -> Vec<&'static str>,
    /// The reader for the harness's own session files; `None` where
    /// foremAIn has no reader yet (design 4.5).
    pub transcript: Option<TranscriptKind>,
    /// The user skills directory foremAIn copies its skills into, under the
    /// home directory; `None` when the harness loads them another way.
    pub skills_dir: Option<&'static str>,
    /// The harness's per-session temp root, where it has one, from a
    /// variable lookup and the user id.
    pub scratch_root: Option<ScratchRoot>,
    /// Where the harness keeps its configuration; `None` where foremAIn
    /// does not read it.
    pub config_dir: Option<ConfigDir>,
    /// How foremAIn starts the harness; `None` where it does not yet.
    pub launch: Option<Launch>,
    /// The instruction files the harness loads from a project folder.
    pub project_instructions: &'static [&'static str],
    /// Where the harness keeps its session files; `None` where foremAIn has
    /// no reader for them (design 4.5).
    pub transcript_dir: Option<TranscriptDir>,
    /// The hook that delivers bus events into a session; `None` where the
    /// harness has no hook output foremAIn can deliver through.
    pub delivery: Option<DeliveryHook>,
    /// Whether the harness's hook input names the session, the event and
    /// the directory as Claude Code's does (`session_id`, a Claude Code
    /// `hook_event_name`, `cwd`), so bus delivery reads it as received.
    pub claude_shaped_hook_input: bool,
    /// What a named account's configuration directory under the home
    /// directory starts with (`.claude-acct-` for `~/.claude-acct-<name>`);
    /// the `default` account's is [`ConfigDir::under_home`]. `None` where
    /// foremAIn keeps no accounts for the harness.
    pub account_dirs: Option<&'static str>,
    /// The account every session of the harness shows in the sessions view,
    /// where the view reads one account per configuration directory
    /// (Codex: one per `CODEX_HOME`); `None` where a session's account is
    /// read from the session.
    pub session_account: Option<&'static str>,
    /// How `adapter install|uninstall|status` wires the harness.
    pub wiring: Wiring,
}

/// The spec of `h`'s adapter.
pub fn spec(h: Harness) -> &'static HarnessSpec {
    match h {
        Harness::ClaudeCode => &claude_code::SPEC,
        Harness::Codex => &codex::SPEC,
        Harness::Gemini => &gemini::SPEC,
        Harness::Antigravity => &antigravity::SPEC,
        Harness::Pi => &pi::SPEC,
        Harness::Hermes => &hermes::SPEC,
        #[cfg(feature = "test-harness")]
        Harness::Testbed => &crate::testbed::SPEC,
    }
}

/// The program foremAIn starts for `harness`: a built adapter's, or a
/// planned harness's.
pub fn program_for(harness: &str) -> Option<&'static str> {
    Harness::parse(harness)
        .map(|h| spec(h).program)
        .or_else(|| PLANNED.iter().find(|(h, _)| *h == harness).map(|(_, p)| *p))
}

/// Every harness name foremAIn can start, built adapters first.
pub fn startable() -> Vec<&'static str> {
    Harness::ALL
        .map(Harness::name)
        .into_iter()
        .chain(PLANNED.iter().map(|(h, _)| *h))
        .collect()
}

/// Which reader understands a harness's own session files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranscriptKind {
    /// Claude Code's `projects/<dir>/<id>.jsonl`.
    Claude,
    /// Codex CLI rollout files.
    Codex,
    /// pi session files.
    Pi,
}

/// What foremAIn knows about a harness's adapter.
pub trait HarnessExt: Copy {
    /// The program `foremain run <harness>` starts by default.
    fn program(self) -> &'static str;
    /// The harness version whose hook format the adapter targets, where the
    /// adapter names one.
    fn target_version(self) -> Option<&'static str>;
    /// The harness's hook input for `kind` as a core event.
    fn parse_input(
        self,
        kind: EventKind,
        input: &str,
    ) -> Result<foremain_core::event::Event, String>;
    /// An outcome in the harness's output format for `kind`.
    fn render(self, kind: EventKind, outcome: &Outcome) -> Rendered;
    /// The pre-tool matcher the harness's wiring carries; `None` for pi,
    /// whose extension forwards every tool call.
    fn pre_tool_matcher(self) -> Option<&'static str>;
    /// The tool names the adapter turns into a shell command or a file
    /// write.
    fn parsed_tools(self) -> Vec<&'static str>;
    /// The reader for the harness's own session files; `None` where
    /// foremAIn has no reader yet (design 4.5).
    fn transcript(self) -> Option<TranscriptKind>;
    /// The user skills directory foremAIn copies its skills into; `None` for
    /// Claude Code (its plugin loads `skills/` in place) and Hermes.
    fn skills_dir(self, home: &Path) -> Option<PathBuf>;
    /// The harness's per-session temp root, where it has one: Claude Code's
    /// `${CLAUDE_CODE_TMPDIR:-/tmp}/claude-<uid>`. `env` looks a variable up.
    fn scratch_root(self, env: &dyn Fn(&str) -> Option<String>, uid: u32) -> Option<PathBuf>;
    /// The harness's configuration directory: its variable when set and not
    /// empty, else its directory under `HOME`. `env` looks a variable up;
    /// `None` when neither is known.
    fn config_dir(self, env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf>;
    /// The directory the harness keeps its session files in, under its
    /// configuration directory `config_dir`; `None` where foremAIn has no
    /// reader for them.
    fn transcript_dir(self, config_dir: &Path) -> Option<PathBuf>;
    /// The hook that delivers bus events into a session; `None` where the
    /// harness has none.
    fn delivery(self) -> Option<DeliveryHook>;
    /// The configuration directory of `account` under `home`: the default
    /// account's for `default`, else the named account's. `None` where
    /// foremAIn keeps no accounts for the harness.
    fn account_dir(self, home: &Path, account: &str) -> Option<PathBuf>;
    /// The account every session of the harness shows in the sessions view;
    /// `None` where a session's account is read from the session.
    fn session_account(self) -> Option<&'static str>;
}

impl HarnessExt for Harness {
    fn program(self) -> &'static str {
        spec(self).program
    }

    fn target_version(self) -> Option<&'static str> {
        spec(self).target_version
    }

    fn parse_input(
        self,
        kind: EventKind,
        input: &str,
    ) -> Result<foremain_core::event::Event, String> {
        (spec(self).parse_input)(kind, input)
    }

    fn render(self, kind: EventKind, outcome: &Outcome) -> Rendered {
        (spec(self).render)(kind, outcome)
    }

    fn pre_tool_matcher(self) -> Option<&'static str> {
        spec(self).pre_tool_matcher
    }

    fn parsed_tools(self) -> Vec<&'static str> {
        (spec(self).parsed_tools)()
    }

    fn transcript(self) -> Option<TranscriptKind> {
        spec(self).transcript
    }

    fn skills_dir(self, home: &Path) -> Option<PathBuf> {
        spec(self).skills_dir.map(|d| home.join(d))
    }

    fn scratch_root(self, env: &dyn Fn(&str) -> Option<String>, uid: u32) -> Option<PathBuf> {
        spec(self).scratch_root.map(|f| f(env, uid))
    }

    fn config_dir(self, env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
        let c = spec(self).config_dir?;
        let set = |k: &str| env(k).filter(|v| !v.is_empty());
        set(c.var)
            .map(PathBuf::from)
            .or_else(|| set("HOME").map(|h| Path::new(&h).join(c.under_home)))
    }

    fn transcript_dir(self, config_dir: &Path) -> Option<PathBuf> {
        spec(self)
            .transcript_dir
            .map(|t| config_dir.join(t.under_config))
    }

    fn delivery(self) -> Option<DeliveryHook> {
        spec(self).delivery
    }

    fn account_dir(self, home: &Path, account: &str) -> Option<PathBuf> {
        let s = spec(self);
        let named = s.account_dirs?;
        let default = s.config_dir?.under_home;
        Some(if account == "default" {
            home.join(default)
        } else {
            home.join(format!("{named}{account}"))
        })
    }

    fn session_account(self) -> Option<&'static str> {
        spec(self).session_account
    }
}

/// The harness named `s`, or why there is none: a planned adapter is
/// designed, not built; any other name is unknown.
pub fn parse_named(s: &str) -> Result<Harness, String> {
    Harness::parse(s).ok_or_else(|| {
        let planned = PLANNED.iter().any(|(n, _)| *n == s);
        if planned {
            format!("the {s} adapter is designed, not built")
        } else {
            format!(
                "unknown harness '{s}'; built: {}",
                Harness::ALL.map(Harness::name).join(", ")
            )
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::{FileState, Place, Scope, Step, UNPARSED};

    #[test]
    fn config_dir_prefers_its_variable_then_home() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| (*v).to_owned())
            }
        };
        let c = Harness::ClaudeCode;
        assert_eq!(
            c.config_dir(&env(&[("CLAUDE_CONFIG_DIR", "/c"), ("HOME", "/h")])),
            Some(PathBuf::from("/c"))
        );
        assert_eq!(
            c.config_dir(&env(&[("CLAUDE_CONFIG_DIR", ""), ("HOME", "/h")])),
            Some(PathBuf::from("/h/.claude"))
        );
        assert_eq!(c.config_dir(&env(&[])), None);
        assert_eq!(
            Harness::Codex.config_dir(&env(&[("HOME", "/h")])),
            Some(PathBuf::from("/h/.codex"))
        );
        assert_eq!(Harness::Pi.config_dir(&env(&[("HOME", "/h")])), None);
    }

    #[test]
    fn transcript_dirs_are_where_each_harness_writes() {
        let c = Path::new("/c");
        let dir = |h: Harness| h.transcript_dir(c);
        assert_eq!(dir(Harness::ClaudeCode), Some(PathBuf::from("/c/projects")));
        assert_eq!(dir(Harness::Codex), Some(PathBuf::from("/c/sessions")));
        assert_eq!(dir(Harness::Pi), Some(PathBuf::from("/c/sessions")));
        for h in [Harness::Gemini, Harness::Antigravity, Harness::Hermes] {
            assert_eq!(dir(h), None, "{h}");
        }
        let t = |h: Harness| spec(h).transcript_dir.unwrap();
        assert_eq!(t(Harness::ClaudeCode).depth, (1, 1));
        assert_eq!(t(Harness::Codex).depth, (0, 4));
        assert_eq!(t(Harness::Pi).depth, (1, 1));
        let id = |h: Harness, name: &'static str| (t(h).session_id)(name);
        assert_eq!(id(Harness::ClaudeCode, "0193a1b2.jsonl"), Some("0193a1b2"));
        assert_eq!(id(Harness::ClaudeCode, ".jsonl"), None);
        assert_eq!(
            id(
                Harness::Codex,
                "rollout-2027-01-15T07-00-00-0193a1b2-c3d4-7e8f-9a0b-1c2d3e4f5a6b.jsonl"
            ),
            Some("0193a1b2-c3d4-7e8f-9a0b-1c2d3e4f5a6b")
        );
        assert_eq!(
            id(Harness::Pi, "2026-11-12T10-00-00-000Z_0198abcd-1111.jsonl"),
            Some("0198abcd-1111")
        );
        for h in Harness::ALL {
            assert_eq!(
                spec(h).transcript_dir.is_some(),
                h.transcript().is_some(),
                "{h}: a transcript directory goes with a reader"
            );
        }
    }

    #[test]
    fn transcript_roots_are_claude_accounts_or_the_harness_own_directory() {
        let roots: Vec<(&str, Option<TranscriptRoots>)> = Harness::ALL
            .iter()
            .map(|h| (h.name(), spec(*h).transcript_dir.map(|t| t.roots)))
            .collect();
        let own = |var, under_home| Some(TranscriptRoots::Own(ConfigDir { var, under_home }));
        assert_eq!(
            roots,
            [
                ("claude-code", Some(TranscriptRoots::ClaudeAccounts)),
                ("codex", own("CODEX_HOME", ".codex")),
                ("gemini", None),
                ("antigravity", None),
                ("pi", own("PI_CODING_AGENT_DIR", ".pi/agent")),
                ("hermes", None),
                #[cfg(feature = "test-harness")]
                ("testbed", None),
            ]
        );
    }

    #[test]
    fn delivery_hooks_start_sessions_and_wrap_as_each_harness_reads() {
        let plain = DeliveryHook {
            format: DeliveryFormat::Plain,
            extra_session_start_events: &[],
            first_turn_starts_session: false,
        };
        assert_eq!(Harness::ClaudeCode.delivery(), Some(plain));
        assert_eq!(Harness::Codex.delivery(), Some(plain));
        assert_eq!(Harness::Pi.delivery(), Some(plain));
        assert_eq!(
            Harness::Gemini.delivery(),
            Some(DeliveryHook {
                format: DeliveryFormat::GeminiAdditionalContext,
                ..plain
            })
        );
        assert_eq!(
            Harness::Hermes.delivery(),
            Some(DeliveryHook {
                format: DeliveryFormat::HermesContext,
                extra_session_start_events: &["on_session_start"],
                first_turn_starts_session: true,
            })
        );
        assert_eq!(Harness::Antigravity.delivery(), None);

        // Only Hermes adds session starts: its own event, or a first turn.
        for h in Harness::ALL {
            let Some(d) = h.delivery() else { continue };
            let hermes = h == Harness::Hermes;
            assert_eq!(d.starts_session("on_session_start", false), hermes, "{h}");
            assert_eq!(d.starts_session("UserPromptSubmit", true), hermes, "{h}");
            assert!(!d.starts_session("UserPromptSubmit", false), "{h}");
        }

        let wrap = |h: Harness| {
            h.delivery()
                .unwrap()
                .wrap("BeforeAgent", "a \"b\"\n".into())
        };
        for h in [Harness::ClaudeCode, Harness::Codex, Harness::Pi] {
            assert_eq!(wrap(h), "a \"b\"\n", "{h}");
        }
        assert_eq!(wrap(Harness::Hermes), "{\"context\":\"a \\\"b\\\"\\n\"}\n");
        assert_eq!(
            wrap(Harness::Gemini),
            "{\"hookSpecificOutput\":{\"additionalContext\":\"a \\\"b\\\"\\n\",\"hookEventName\":\"BeforeAgent\"}}\n"
        );
    }

    #[test]
    fn account_dirs_and_session_accounts_are_each_harness_own() {
        let home = Path::new("/h");
        let dir = |h: Harness, a: &str| h.account_dir(home, a);
        assert_eq!(
            dir(Harness::ClaudeCode, "default"),
            Some(PathBuf::from("/h/.claude"))
        );
        assert_eq!(
            dir(Harness::ClaudeCode, "work"),
            Some(PathBuf::from("/h/.claude-acct-work"))
        );
        assert_eq!(
            dir(Harness::Codex, "default"),
            Some(PathBuf::from("/h/.codex"))
        );
        assert_eq!(
            dir(Harness::Codex, "work"),
            Some(PathBuf::from("/h/.codex-acct-work"))
        );
        for h in [
            Harness::Gemini,
            Harness::Antigravity,
            Harness::Pi,
            Harness::Hermes,
        ] {
            assert_eq!(dir(h, "default"), None, "{h}");
            assert_eq!(h.session_account(), None, "{h}");
        }
        assert_eq!(Harness::Codex.session_account(), Some("codex"));
        assert_eq!(Harness::ClaudeCode.session_account(), None);
    }

    #[test]
    fn claude_code_codex_and_testbed_hook_input_reads_as_claude_codes() {
        for h in Harness::ALL {
            let want = matches!(h.name(), "claude-code" | "codex" | "testbed");
            assert_eq!(spec(h).claude_shaped_hook_input, want, "{h}");
        }
    }

    #[test]
    fn review_argvs_are_each_harness_own() {
        let launch = |h: Harness| spec(h).launch.unwrap();
        let review = |h: Harness, model: Option<&str>| {
            (launch(h).review)(&ReviewTurn {
                program: None,
                dir: Path::new("/w"),
                model,
                budget: "1",
                prompt: "P",
            })
        };
        assert_eq!(
            review(Harness::Codex, Some("m")),
            [
                "codex",
                "exec",
                "--sandbox",
                "read-only",
                "--ephemeral",
                "-C",
                "/w",
                "-m",
                "m",
                "P"
            ]
        );
        assert_eq!(
            review(Harness::ClaudeCode, Some("m")),
            [
                "claude",
                "-p",
                "--tools",
                "Read,Grep,Glob",
                "--strict-mcp-config",
                "--max-budget-usd",
                "1",
                "--model",
                "m",
                "P"
            ]
        );
        let alt = (launch(Harness::Codex).review)(&ReviewTurn {
            program: Some("/bin/x"),
            dir: Path::new("/w"),
            model: None,
            budget: "1",
            prompt: "P",
        });
        assert_eq!(alt[0], "/bin/x");
        assert_eq!(alt.last().map(String::as_str), Some("P"));
    }

    #[test]
    fn loop_argvs_are_each_harness_own() {
        let launch = |h: Harness| spec(h).launch.unwrap();
        let lp = |h: Harness| {
            (launch(h).loop_turn)(&LoopTurn {
                program: None,
                dir: Path::new("/w"),
                max_budget_usd: 0.5,
                max_turns: 30,
                prompt: "P",
            })
        };
        assert_eq!(
            lp(Harness::Codex),
            [
                "codex",
                "exec",
                "--sandbox",
                "workspace-write",
                "--ephemeral",
                "-C",
                "/w",
                "P"
            ]
        );
        assert_eq!(
            lp(Harness::ClaudeCode),
            [
                "claude",
                "-p",
                "--permission-mode",
                "acceptEdits",
                "--max-budget-usd",
                "0.5",
                "--max-turns",
                "30",
                "P"
            ]
        );
    }

    #[test]
    fn driven_argvs_are_each_harness_own() {
        use foremain_core::drive::Mode;
        let launch = |h: Harness| spec(h).launch.unwrap();
        let driven = |h: Harness, mode: Mode, resume: bool| {
            (launch(h).driven)(&DrivenTurn {
                mode,
                max_turns: 3,
                max_budget_usd: 2.0,
                session: "S",
                dir: "/w",
                text: "T",
                resume,
            })
        };
        for (mode, sandbox) in [
            (Mode::Plan, "read-only"),
            (Mode::Ask, "read-only"),
            (Mode::Edits, "workspace-write"),
        ] {
            for resume in [false, true] {
                assert_eq!(
                    driven(Harness::Codex, mode, resume),
                    ["codex", "exec", "--sandbox", sandbox, "-C", "/w", "T"]
                );
            }
        }
        for (mode, pm) in [
            (Mode::Plan, "plan"),
            (Mode::Ask, "default"),
            (Mode::Edits, "acceptEdits"),
        ] {
            for (resume, flag) in [(false, "--session-id"), (true, "--resume")] {
                assert_eq!(
                    driven(Harness::ClaudeCode, mode, resume),
                    [
                        "claude",
                        "-p",
                        flag,
                        "S",
                        "--permission-mode",
                        pm,
                        "--max-turns",
                        "3",
                        "--max-budget-usd",
                        "2",
                        "T"
                    ]
                );
            }
        }
        assert!(launch(Harness::ClaudeCode).driven_resumes);
        assert!(!launch(Harness::Codex).driven_resumes);
    }

    #[test]
    fn programs_cover_built_and_planned_harnesses() {
        assert_eq!(program_for("claude-code"), Some("claude"));
        assert_eq!(program_for("hermes"), Some("hermes"));
        assert_eq!(program_for("cursor"), Some("cursor-agent"));
        assert_eq!(program_for("nope"), None);
        let names = startable();
        assert_eq!(names.len(), Harness::ALL.len() + PLANNED.len());
        assert!(names.iter().all(|n| program_for(n).is_some()));
    }

    fn file_wiring(h: Harness) -> FileWiring {
        match spec(h).wiring {
            Wiring::Files(w) => w,
            other @ Wiring::Plugin(_) => panic!("{h}: {other:?}"),
        }
    }

    /// A place in `root` (project scope) or, with none, in user scope.
    fn place<'a>(
        root: Option<&'a Path>,
        home: Option<&'a Path>,
        env: &'a dyn Fn(&str) -> Option<String>,
    ) -> Place<'a> {
        let scope = if root.is_some() {
            Scope::Project
        } else {
            Scope::User
        };
        Place::bare(scope, root, home, env)
    }

    fn wired_paths(
        h: Harness,
        root: Option<&Path>,
        env: &dyn Fn(&str) -> Option<String>,
    ) -> Vec<PathBuf> {
        let place = place(root, Some(Path::new("/h")), env);
        file_wiring(h)
            .files_in(place.scope)
            .map(|f| (f.path)(&place).unwrap())
            .collect()
    }

    #[test]
    fn wiring_is_each_harness_own() {
        let kinds: Vec<(&str, &str)> = Harness::ALL
            .iter()
            .map(|h| {
                let kind = match spec(*h).wiring {
                    Wiring::Plugin(_) => "plugin",
                    Wiring::Files(_) => "files",
                };
                (h.name(), kind)
            })
            .collect();
        assert_eq!(
            kinds,
            [
                ("claude-code", "plugin"),
                ("codex", "files"),
                ("gemini", "files"),
                ("antigravity", "files"),
                ("pi", "files"),
                ("hermes", "files"),
                #[cfg(feature = "test-harness")]
                ("testbed", "files"),
            ]
        );
        let Wiring::Plugin(note) = spec(Harness::ClaudeCode).wiring else {
            panic!("claude-code is a plugin");
        };
        assert!(note("install").ends_with("`adapter install` writes nothing for it."));
        for h in [Harness::Codex, Harness::Gemini, Harness::Antigravity] {
            assert_eq!(
                file_wiring(h).scopes(),
                [Scope::Project, Scope::User],
                "{h}"
            );
        }
        for h in [Harness::Pi, Harness::Hermes] {
            assert_eq!(file_wiring(h).scopes(), [Scope::Project], "{h}");
        }
        let instructions = |h: Harness| file_wiring(h).instructions;
        assert_eq!(instructions(Harness::Codex), Some("AGENTS.md"));
        assert_eq!(instructions(Harness::Gemini), Some("GEMINI.md"));
        assert_eq!(instructions(Harness::Antigravity), Some("AGENTS.md"));
        assert_eq!(instructions(Harness::Pi), Some("AGENTS.md"));
        assert_eq!(instructions(Harness::Hermes), Some("AGENTS.md"));
    }

    #[test]
    fn wired_paths_follow_the_scope_home_and_variables() {
        let unset = |_: &str| None;
        let codex_home = |k: &str| (k == "CODEX_HOME").then(|| "/c".to_owned());
        let empty = |k: &str| (k == "CODEX_HOME").then(String::new);
        let r = Some(Path::new("/r"));
        assert_eq!(
            wired_paths(Harness::Codex, r, &codex_home),
            [PathBuf::from("/r/.codex/hooks.json")]
        );
        assert_eq!(
            wired_paths(Harness::Codex, None, &unset),
            [PathBuf::from("/h/.codex/hooks.json")]
        );
        assert_eq!(
            wired_paths(Harness::Codex, None, &empty),
            [PathBuf::from("/h/.codex/hooks.json")]
        );
        assert_eq!(
            wired_paths(Harness::Codex, None, &codex_home),
            [PathBuf::from("/c/hooks.json")]
        );
        assert_eq!(
            wired_paths(Harness::Gemini, r, &unset),
            [PathBuf::from("/r/.gemini/settings.json")]
        );
        assert_eq!(
            wired_paths(Harness::Gemini, None, &unset),
            [PathBuf::from("/h/.gemini/settings.json")]
        );
        assert_eq!(
            wired_paths(Harness::Antigravity, r, &unset),
            [PathBuf::from("/r/.agents/hooks.json")]
        );
        assert_eq!(
            wired_paths(Harness::Antigravity, None, &unset),
            [
                PathBuf::from("/h/.gemini/config/hooks.json"),
                PathBuf::from("/h/.gemini/config/mcp_config.json")
            ]
        );
        let homeless = place(None, None, &unset);
        for h in [Harness::Codex, Harness::Gemini, Harness::Antigravity] {
            for f in file_wiring(h).files_in(Scope::User) {
                assert_eq!(
                    (f.path)(&homeless),
                    Err("HOME is not set".to_owned()),
                    "{h}"
                );
            }
        }
    }

    #[test]
    fn file_wiring_notes_are_each_harness_own() {
        let unset = |_: &str| None;
        let at = place(Some(Path::new("/r")), Some(Path::new("/h")), &unset);
        let codex = file_wiring(Harness::Codex);
        assert_eq!(
            (codex.installed_note.unwrap())(&[], &at),
            format!("\n{}", codex::TRUST_NOTE)
        );
        let line = (codex.status_note.unwrap())(&[], &at);
        assert!(
            line.starts_with("codex: hook format targeted: Codex 0.172; Codex runs these hooks"),
            "{line}"
        );
        for h in [Harness::Gemini, Harness::Antigravity] {
            let w = file_wiring(h);
            assert_eq!(
                (w.installed_note.is_some(), w.status_note.is_some()),
                (false, false),
                "{h}"
            );
        }
        for h in [Harness::Codex, Harness::Gemini, Harness::Antigravity] {
            let w = file_wiring(h);
            assert_eq!(
                (w.without_repository, w.unplaced, w.refused),
                (None, None, UNPARSED),
                "{h}"
            );
        }
        let off = FileState {
            path: PathBuf::from("/h/.gemini/config/hooks.json"),
            text: Some("{\"foremain\": {\"enabled\": false}}".into()),
        };
        let step = Step {
            install: true,
            force_enable: false,
            scope: Scope::User,
        };
        let agy = file_wiring(Harness::Antigravity);
        let hooks = &agy.files[0];
        let (_, note) = (hooks.change)(&off, step, &at).unwrap();
        assert!(
            note.contains("install antigravity --user --force-enable"),
            "{note}"
        );
        let codex_hooks = &codex.files[0];
        let (_, note) = (codex_hooks.change)(&off, step, &at).unwrap();
        assert_eq!(note, "");
        let mcp = &agy.files[1];
        assert!(mcp.unreadable_is_absent);
        assert!(!hooks.unreadable_is_absent);
    }

    #[test]
    fn each_spec_belongs_to_its_harness() {
        for h in Harness::ALL {
            assert_eq!(spec(h).harness, h);
        }
    }

    #[test]
    fn names_round_trip_and_planned_ones_are_not_harnesses() {
        for h in Harness::ALL {
            assert_eq!(Harness::parse(h.name()), Some(h));
            assert_eq!(parse_named(h.name()), Ok(h));
            assert_eq!(h.to_string(), h.name());
        }
        for (n, _) in PLANNED {
            assert_eq!(Harness::parse(n), None);
            assert!(parse_named(n).unwrap_err().contains("designed, not built"));
        }
        assert!(parse_named("nope").unwrap_err().contains("unknown harness"));
    }

    #[test]
    fn every_harness_renders_a_refusal_and_no_allow() {
        use foremain_core::guard::{GuardId, Refusal};
        let refused = Outcome {
            refusal: Some(Refusal {
                guard: GuardId::DestructiveGit,
                what: "x".into(),
                text: "Refused: x".into(),
            }),
            ..Outcome::default()
        };
        for h in Harness::ALL {
            let r = h.render(EventKind::ToolBefore, &refused);
            let blocks = r.exit == 2 || r.stdout.contains("\"deny\"");
            assert!(blocks, "{h}: a refusal must block: {r:?}");
            for kind in EventKind::ALL {
                let quiet = h.render(kind, &Outcome::default());
                for bad in ["\"allow\"", "\"approve\"", "permissionDecision"] {
                    assert!(
                        !quiet.stdout.contains(bad),
                        "{h} {kind:?}: {}",
                        quiet.stdout
                    );
                }
                assert_ne!(
                    quiet.stdout.trim(),
                    "{}",
                    "{h} {kind:?}: `{{}}` is a refusal in agy"
                );
            }
        }
    }

    #[test]
    fn scratch_root_only_for_claude_code() {
        let env = |k: &str| (k == "CLAUDE_CODE_TMPDIR").then(|| "/t".to_owned());
        assert_eq!(
            Harness::ClaudeCode.scratch_root(&env, 501),
            Some(PathBuf::from("/t/claude-501"))
        );
        let unset = |_: &str| None;
        assert_eq!(
            Harness::ClaudeCode.scratch_root(&unset, 0),
            Some(PathBuf::from("/tmp/claude-0"))
        );
        for h in Harness::ALL
            .into_iter()
            .filter(|h| *h != Harness::ClaudeCode)
        {
            assert_eq!(h.scratch_root(&env, 1), None);
        }
    }

    #[test]
    fn matchers_and_parsed_tools_agree() {
        for h in Harness::ALL {
            let tools = h.parsed_tools();
            assert!(!tools.is_empty(), "{h}");
            if let Some(m) = h.pre_tool_matcher() {
                let alts: Vec<&str> = m
                    .trim_start_matches("^(")
                    .trim_end_matches(")$")
                    .split('|')
                    .collect();
                for t in tools {
                    assert!(alts.contains(&t), "{h}: {t} not in {m}");
                }
            }
        }
    }
}
