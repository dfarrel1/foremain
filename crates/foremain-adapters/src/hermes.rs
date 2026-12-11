//! The Hermes adapter (design 4.3, 5.1): shell hooks in a Hermes profile's
//! `config.yaml` call `foremain hook --harness hermes ... <event>` with
//! Hermes's hook JSON on standard input.
//!
//! Target: Hermes Agent [`TARGET_VERSION`] and its shell-hook format.
//!
//! | Hermes hook | Core event | Notes |
//! |---|---|---|
//! | `pre_llm_call` with `extra.is_first_turn` | `session.start` | the context goes into the first turn; cold start runs here |
//! | `pre_llm_call` | `prompt.submit` | |
//! | `pre_tool_call` | `tool.before` | `terminal` (`command`, `workdir`), `write_file` and `patch` (`path`, or a patch envelope) |
//! | `on_session_end` | `session.end` | |
//!
//! Hermes has no end-of-turn hook foremAIn uses; verification falls back to
//! `pre-push` and `foremain run` (design 5.1). A Hermes version without
//! `pre_tool_call` skips that entry with a warning, and the `git` shim and
//! git hooks (`foremain adapter install git`) remain the guard.
//!
//! Hooks, tools and MCP servers run in a gateway process that outlives one
//! chat and keeps the environment of the chat that started it, outside the
//! project directory. So every command names the repository (`--repo`), the
//! bus (`--bus`) and the session (`--session`) explicitly, and the session is
//! the profile: one entry per profile in the registry, and one profile
//! (`HERMES_HOME`) per concurrent session.
//!
//! Input: `hook_event_name`, `tool_name`, `tool_input`, `session_id`, `cwd`,
//! `profile`, `extra`. Output: `{"context": ...}` adds text to the turn;
//! a refusal is `{"action": "block", "message": ...}` on standard output,
//! the text on standard error, and exit 2.
//!
//! Config writes (design 12, 13.5): every line foremAIn adds to
//! `config.yaml` ends with the comment [`TAG`], so `uninstall` removes
//! exactly those lines, and a mapping key foremAIn created stays when the
//! person has since put entries of their own under it.

use std::path::{Path, PathBuf};

use foremain_core::event::{Event, EventKind, Outcome, Tool};
use serde_json::{Value, json};

use crate::Rendered;
use crate::codex::{patch_paths, shell_quote};
use crate::common::{self, str_field};
use crate::files::{
    self, FileChange, FileState, FileWiring, Place, Refused, Scope, Status, WiredFile,
};

/// The harness name on the command line.
pub const HARNESS: &str = foremain_core::harness::Harness::Hermes.name();

/// What foremAIn knows about this harness ([`crate::HarnessSpec`]).
pub const SPEC: crate::HarnessSpec = crate::HarnessSpec {
    harness: foremain_core::harness::Harness::Hermes,
    program: "hermes",
    target_version: Some(TARGET_VERSION),
    pre_tool_matcher: Some(TOOL_MATCHER),
    parse_input,
    render,
    parsed_tools,
    transcript: None,
    skills_dir: None,
    scratch_root: None,
    config_dir: Some(crate::harness::ConfigDir {
        var: "HERMES_HOME",
        under_home: ".hermes",
    }),
    launch: None,
    project_instructions: &["AGENTS.md"],
    transcript_dir: None,
    delivery: Some(crate::harness::DeliveryHook {
        format: crate::harness::DeliveryFormat::HermesContext,
        extra_session_start_events: &["on_session_start"],
        first_turn_starts_session: true,
    }),
    claude_shaped_hook_input: false,
    account_dirs: None,
    session_account: None,
    wiring: crate::harness::Wiring::Files(WIRING),
};

/// How `adapter install|uninstall|status hermes` wires Hermes: the tagged
/// lines in the profile's `config.yaml` ([`Plan`]), then the repository's
/// `AGENTS.md` block.
pub const WIRING: FileWiring = FileWiring {
    files: &[WiredFile {
        scopes: &[Scope::Project],
        path: |p| plan(p).map(|plan| plan.config),
        change: |f, s, p| files::without_note(config_change(f, s.install, &plan(p)?.params)),
        status: |f, p| match plan(p) {
            Ok(plan) => config_status(f, &plan.params),
            Err(e) => Status {
                lines: vec![e],
                ok: false,
            },
        },
        unreadable_is_absent: false,
    }],
    instructions: Some("AGENTS.md"),
    needs_repository: "Hermes hooks run outside the project, so each names the repository its sessions work in",
    needs_repository_fix: "run inside the repository, or pass --repo <dir>",
    without_repository: None,
    unplaced: Some(Refused {
        why: "neither --hermes-home, HERMES_HOME nor HOME is set",
        fix: "pass --hermes-home <dir>",
    }),
    refused: Refused {
        why: "foremAIn changes only files it can extend line by line, and never replaces one",
        fix: "fix or move the file, then re-run",
    },
    installed_note: Some(installed_note),
    status_note: Some(status_note),
};

/// What `adapter <verb> hermes` works from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// The profile directory, its links resolved when it exists.
    pub profile: String,
    /// The profile's `config.yaml`.
    pub config: PathBuf,
    /// What the entries name.
    pub params: Params,
}

/// The plan for `p`: the profile from `--hermes-home`, else
/// [`profile_dir`]; the bus from `--bus`, else the one the repository
/// declares. The error says what is missing.
pub fn plan(p: &Place<'_>) -> Result<Plan, String> {
    let root = p
        .root
        .ok_or_else(|| "Hermes hooks name a repository; there is none".to_owned())?;
    let home = p.home.map(|h| h.display().to_string());
    let profile = (p.arg)("hermes-home")
        .or_else(|| profile_dir(p.var("HERMES_HOME").as_deref(), home.as_deref()))
        .ok_or_else(|| "no Hermes profile directory".to_owned())?;
    let profile = (p.canonical)(Path::new(&profile)).map_or(profile, |c| c.display().to_string());
    let bus = (p.arg)("bus").or_else(|| (p.declared_bus)());
    Ok(Plan {
        config: Path::new(&profile).join("config.yaml"),
        params: Params {
            repo: root.display().to_string(),
            session: profile_session_id(&profile),
            bus,
        },
        profile,
    })
}

/// `read`'s `config.yaml`, absent when it was not read.
fn config_read(read: &[FileState], plan: &Plan) -> FileState {
    read.first().cloned().unwrap_or_else(|| FileState {
        path: plan.config.clone(),
        text: None,
    })
}

/// Said after `done.` when an install is applied: the notes about the
/// config as it was, approving the hooks, and starting the profile's
/// sessions.
fn installed_note(read: &[FileState], p: &Place<'_>) -> String {
    let plan = match plan(p) {
        Ok(plan) => plan,
        Err(e) => return format!("\n{e}"),
    };
    let notes = config_notes(&config_read(read, &plan), &plan.params);
    let profile = shell_quote(&plan.profile);
    format!(
        "{notes}\nHermes asks you to approve new hooks the first time they run; approve them there (foremAIn never sets hooks_auto_accept). Then restart this profile's gateway so it reads them: HERMES_HOME={profile} hermes gateway stop\nStart this profile's sessions with: HERMES_HOME={profile} foremain run hermes -- chat (so foremain commands from the terminal tool run as session {}). Give each concurrent session its own profile. If this Hermes version has no pre_tool_call hook, the git fallback guards instead: foremain adapter install git --apply",
        plan.params.session
    )
}

/// The lines `adapter status hermes` ends with: the profile's session and
/// bus, the notes about the config, and the hook format targeted.
fn status_note(read: &[FileState], p: &Place<'_>) -> String {
    let plan = match plan(p) {
        Ok(plan) => plan,
        Err(e) => return e,
    };
    let notes = config_notes(&config_read(read, &plan), &plan.params);
    format!(
        "hermes: profile {} is session {}; bus: {}\n{}\nhermes: hook format targeted: Hermes Agent {TARGET_VERSION}; a version without pre_tool_call skips it, and the git shim and git hooks guard instead (foremain adapter install git)",
        plan.profile,
        plan.params.session,
        plan.params.bus.as_deref().unwrap_or("none"),
        notes.trim_start_matches('\n')
    )
}

/// The Hermes Agent version whose hook format this adapter targets.
pub const TARGET_VERSION: &str = "0.22.5";

/// The comment that ends every line foremAIn adds to `config.yaml`.
/// Specific enough that a person's own comment ending in "# foremain" is
/// never taken for one of foremAIn's lines.
pub const TAG: &str = "# foremain:managed";

/// A top-level key foremAIn turned from an empty inline value (`hooks: {}`)
/// into a block; `uninstall` puts the value back.
const WAS: &str = "# foremain-was: ";

/// The tools `pre_tool_call` is matched on.
pub const TOOL_MATCHER: &str = "^(terminal|write_file|patch)$";

/// The tool names this adapter turns into a shell command or a file write.
pub fn parsed_tools() -> Vec<&'static str> {
    vec!["terminal", "write_file", "patch"]
}

/// Parse Hermes's hook JSON for `kind`. The first `pre_llm_call` of a
/// session (`extra.is_first_turn`) is `session.start`. Unknown fields are
/// ignored; empty input is an event with nothing known.
pub fn parse_input(kind: EventKind, input: &str) -> Result<Event, String> {
    let mut ev = Event::new(kind);
    let Some(v) = common::object(input)? else {
        return Ok(ev);
    };
    let first = v["extra"]["is_first_turn"].as_bool().unwrap_or(false)
        || v["hook_event_name"].as_str() == Some("on_session_start");
    if kind == EventKind::PromptSubmit && first {
        ev.kind = EventKind::SessionStart;
    }
    ev.session_id = str_field(&v, "session_id");
    ev.cwd = str_field(&v, "cwd");
    if kind == EventKind::ToolBefore {
        let name = str_field(&v, "tool_name").unwrap_or_default();
        let input = v.get("tool_input").cloned().unwrap_or(Value::Null);
        if let Some(dir) = str_field(&input, "workdir") {
            ev.cwd = Some(common::join_workdir(ev.cwd.as_deref(), dir));
        }
        ev.tool = Some(match name.as_str() {
            "terminal" => Tool::Shell {
                command: str_field(&input, "command").unwrap_or_default(),
            },
            "write_file" | "patch" => {
                let mut paths: Vec<String> = str_field(&input, "path").into_iter().collect();
                if let Some(p) = str_field(&input, "patch") {
                    for q in patch_paths(&p) {
                        if !paths.contains(&q) {
                            paths.push(q);
                        }
                    }
                }
                match paths.len() {
                    0 => Tool::Other { name },
                    1 => Tool::Write {
                        tool: name,
                        path: paths.remove(0),
                    },
                    _ => Tool::Writes { tool: name, paths },
                }
            }
            _ => Tool::Other { name },
        });
    }
    Ok(ev)
}

/// Render an outcome as Hermes reads it for `kind` (the event as parsed:
/// a first `pre_llm_call` is `session.start`).
pub fn render(kind: EventKind, outcome: &Outcome) -> Rendered {
    if let Some(r) = &outcome.refusal {
        return Rendered {
            stdout: format!("{}\n", json!({"action": "block", "message": r.text})),
            stderr: format!("{}\n", r.text),
            exit: 2,
        };
    }
    // `pre_llm_call` is the only hook whose output reaches the turn. Hermes
    // has no separate channel to the person, so notices go in with the
    // context, labelled.
    if !matches!(kind, EventKind::SessionStart | EventKind::PromptSubmit) {
        return Rendered::default();
    }
    let mut parts = outcome.context.clone();
    parts.extend(
        outcome
            .notices
            .iter()
            .map(|n| format!("foremAIn notice for the person:\n{n}")),
    );
    if parts.is_empty() {
        return Rendered::default();
    }
    Rendered {
        stdout: format!("{}\n", json!({"context": parts.join("\n\n")})),
        stderr: String::new(),
        exit: 0,
    }
}

/// The session id of a Hermes profile: every chat of a profile shares one
/// gateway environment, so the profile is the session. Readable, and unique
/// per profile directory.
pub fn profile_session_id(hermes_home: &str) -> String {
    let home = hermes_home.trim_end_matches('/');
    let base: String = home
        .rsplit('/')
        .next()
        .unwrap_or("")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let base = base.trim_matches('-');
    let base = if base.is_empty() { "hermes" } else { base };
    let key = foremain_core::coldstart::marker_key(home);
    format!("profile-{base}-{}", &key[..8])
}

/// The profile directory: `HERMES_HOME`, else `~/.hermes`.
pub fn profile_dir(hermes_home: Option<&str>, home: Option<&str>) -> Option<String> {
    hermes_home
        .filter(|h| !h.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            home.filter(|h| !h.is_empty())
                .map(|h| format!("{}/.hermes", h.trim_end_matches('/')))
        })
}

/// What the `config.yaml` entries name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Params {
    /// The repository the profile's sessions work in.
    pub repo: String,
    /// The profile's session id ([`profile_session_id`]).
    pub session: String,
    /// The bus, when the repository declares one or the person named one.
    pub bus: Option<String>,
}

/// The Hermes hook each core event is wired to, its matcher, and its time
/// limit in seconds.
pub fn wiring() -> Vec<(&'static str, Option<&'static str>, EventKind, u32)> {
    vec![
        ("pre_llm_call", None, EventKind::PromptSubmit, 30),
        (
            "pre_tool_call",
            Some(TOOL_MATCHER),
            EventKind::ToolBefore,
            30,
        ),
        ("on_session_end", None, EventKind::SessionEnd, 10),
    ]
}

/// The command a wired event runs (split by Hermes with `shlex`, no shell).
pub fn command_for(kind: EventKind, p: &Params) -> String {
    let mut w = vec![
        "foremain".to_owned(),
        "hook".into(),
        "--harness".into(),
        HARNESS.into(),
        "--session".into(),
        shell_quote(&p.session),
        "--repo".into(),
        shell_quote(&p.repo),
    ];
    if let Some(b) = &p.bus {
        w.push("--bus".into());
        w.push(shell_quote(b));
    }
    w.push(kind.name().into());
    w.join(" ")
}

/// A YAML double-quoted scalar (JSON string syntax is valid YAML).
fn q(s: &str) -> String {
    Value::String(s.to_owned()).to_string()
}

/// foremAIn's entries: top-level key, then each child key with its lines
/// (indented relative to the child's own items).
type Section = (&'static str, Vec<(&'static str, Vec<String>)>);

fn sections(p: &Params) -> Vec<Section> {
    let mut hooks = Vec::new();
    for (hook, matcher, kind, timeout) in wiring() {
        let mut lines = Vec::new();
        match matcher {
            Some(m) => {
                lines.push(format!("- matcher: {}", q(m)));
                lines.push(format!("  command: {}", q(&command_for(kind, p))));
            }
            None => lines.push(format!("- command: {}", q(&command_for(kind, p)))),
        }
        lines.push(format!("  timeout: {timeout}"));
        hooks.push((hook, lines));
    }
    let mut out = vec![("hooks", hooks)];
    // The MCP server runs in the gateway too, outside the project: it is
    // written only when the bus can be named.
    if let Some(b) = &p.bus {
        out.push((
            "mcp_servers",
            vec![(
                "foremain",
                vec![
                    format!("command: {}", q("foremain")),
                    format!(
                        "args: [{}, {}, {}, {}]",
                        q("bus"),
                        q("mcp"),
                        q("--bus"),
                        q(b)
                    ),
                    "env:".into(),
                    format!("  FOREMAIN_HARNESS: {}", q(HARNESS)),
                    format!("  FOREMAIN_SESSION_ID: {}", q(&p.session)),
                ],
            )],
        ));
    }
    out
}

fn indent(l: &str) -> usize {
    l.len() - l.trim_start_matches(' ').len()
}

fn blank(l: &str) -> bool {
    l.trim().is_empty()
}

fn is_tagged(l: &str) -> bool {
    l.trim_end().ends_with(TAG)
}

fn tag(l: &str) -> String {
    format!("{l}  {TAG}")
}

/// The value after `key:` on a line that is exactly that key at `ind`
/// spaces, comments dropped; `None` when the line is not that key.
fn key_value(l: &str, ind: usize, key: &str) -> Option<String> {
    if indent(l) != ind {
        return None;
    }
    let rest = l[ind..].strip_prefix(key)?.strip_prefix(':')?;
    if !(rest.is_empty() || rest.starts_with(' ') || rest.starts_with('\t')) {
        return None;
    }
    let v = rest.split(" #").next().unwrap_or("").trim();
    Some(if v.starts_with('#') {
        String::new()
    } else {
        v.to_owned()
    })
}

/// The end (exclusive) of the block under the line at `at`: every
/// following line that is blank, more indented, or (for a sequence written
/// at the key's own indent) a `- ` item at `ind`; trailing blank lines are
/// left out.
fn block_end(lines: &[String], at: usize, ind: usize, items_at_key: bool) -> usize {
    let mut end = at + 1;
    let mut last = at + 1;
    while end < lines.len() {
        let l = &lines[end];
        if blank(l) {
            end += 1;
            continue;
        }
        let i = indent(l);
        let inside = i > ind || (items_at_key && i == ind && l[i..].starts_with("- "));
        if !inside {
            break;
        }
        end += 1;
        last = end;
    }
    last
}

/// `config.yaml` with foremAIn's entries added (after removing any earlier
/// copy). Refuses a file whose `hooks` or `mcp_servers` foremAIn cannot
/// extend line by line, and an MCP server named `foremain` it did not write.
pub fn merge_ours(text: &str, p: &Params) -> Result<String, String> {
    let stripped = strip_ours(text);
    let mut lines: Vec<String> = stripped.lines().map(str::to_owned).collect();
    for (top, children) in sections(p) {
        let at = lines.iter().position(|l| key_value(l, 0, top).is_some());
        let Some(at) = at else {
            lines.push(tag(&format!(
                "# {top}: added by foremain adapter install hermes"
            )));
            lines.push(tag(&format!("{top}:")));
            for (child, body) in &children {
                lines.push(tag(&format!("  {child}:")));
                for b in body {
                    lines.push(tag(&format!("    {b}")));
                }
            }
            continue;
        };
        let v = key_value(&lines[at], 0, top).unwrap_or_default();
        match v.as_str() {
            "" => {}
            "{}" | "null" | "~" if lines[at].trim_end() == format!("{top}: {v}") => {
                lines[at] = format!("{top}:  {WAS}{v}");
            }
            _ => {
                return Err(format!(
                    "its top-level `{top}:` is written inline ({v}); write it as an indented block so foremAIn can add its entries line by line"
                ));
            }
        }
        let end = block_end(&lines, at, 0, false);
        let ci = lines[at + 1..end]
            .iter()
            .find(|l| !blank(l) && !l.trim_start().starts_with('#'))
            .map_or(2, |l| indent(l));
        let mut insert_at_end: Vec<String> = Vec::new();
        // Insert into existing children from the bottom up, so indexes hold.
        // New children go at the very end of the block: their insert is
        // applied first, so a last existing child's items land before them.
        let mut inserts: Vec<(usize, Vec<String>)> = vec![(end, Vec::new())];
        for (child, body) in &children {
            let found = (at + 1..end).find(|&i| key_value(&lines[i], ci, child).is_some());
            if let Some(i) = found {
                let cv = key_value(&lines[i], ci, child).unwrap_or_default();
                if top == "mcp_servers" {
                    return Err(format!(
                        "it already has an MCP server named `{child}` that foremAIn did not write"
                    ));
                }
                if !cv.is_empty() {
                    return Err(format!(
                        "its `{top}.{child}:` is written inline ({cv}); write it as an indented list so foremAIn can add its entries line by line"
                    ));
                }
                let cend = block_end(&lines, i, ci, true);
                let ii = lines[i + 1..cend]
                    .iter()
                    .find(|l| !blank(l) && !l.trim_start().starts_with('#'))
                    .map_or(ci + 2, |l| indent(l));
                let pad = " ".repeat(ii);
                inserts.push((
                    cend,
                    body.iter().map(|b| tag(&format!("{pad}{b}"))).collect(),
                ));
            } else {
                let pad = " ".repeat(ci);
                insert_at_end.push(tag(&format!("{pad}{child}:")));
                let pad = " ".repeat(ci + 2);
                for b in body {
                    insert_at_end.push(tag(&format!("{pad}{b}")));
                }
            }
        }
        inserts[0].1 = insert_at_end;
        inserts.sort_by_key(|(i, _)| std::cmp::Reverse(*i));
        for (i, add) in inserts {
            lines.splice(i..i, add);
        }
    }
    let mut out = lines.join("\n");
    out.push('\n');
    Ok(out)
}

/// `config.yaml` without foremAIn's lines. A key line foremAIn added stays
/// (untagged) when lines of the person's remain under it; an inline value
/// foremAIn opened up is put back.
pub fn strip_ours(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<String> = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        if let Some((head, was)) = l.split_once(WAS) {
            out.push(format!("{} {}", head.trim_end(), was.trim()));
            continue;
        }
        if !is_tagged(l) {
            out.push((*l).to_owned());
            continue;
        }
        let body = l.trim_end().strip_suffix(TAG).unwrap_or(l).trim_end();
        if body.trim_start().starts_with('#') || !body.ends_with(':') {
            continue;
        }
        let ind = indent(body);
        let keeps_children = lines[i + 1..]
            .iter()
            .filter(|n| !blank(n))
            .take_while(|n| indent(n) > ind || (indent(n) == ind && n[ind..].starts_with("- ")))
            .any(|n| !is_tagged(n));
        if keeps_children {
            out.push(body.to_owned());
        }
    }
    if out.is_empty() {
        return String::new();
    }
    let mut s = out.join("\n");
    if text.ends_with('\n') {
        s.push('\n');
    }
    s
}

/// Whether foremAIn's entries in `text` are current for `p`: `Some(true)`
/// current, `Some(false)` present but different, `None` absent.
pub fn state(text: &str, p: &Params) -> Option<bool> {
    if !text.lines().any(is_tagged) {
        return None;
    }
    Some(merge_ours(text, p).is_ok_and(|m| m == text))
}

/// True when the profile also runs today's bus hook (`abus deliver`), which
/// would deliver every bus event a second time.
pub fn has_legacy_bus_hook(text: &str) -> bool {
    text.lines()
        .any(|l| !is_tagged(l) && l.contains("abus deliver"))
}

/// The change `install` (or `uninstall`) makes to the profile's
/// `config.yaml`: foremAIn's tagged lines for `p` added ([`merge_ours`]) or
/// removed ([`strip_ours`]). Uninstall removes a file left blank. A merge
/// error names the file.
pub fn config_change(config: &FileState, install: bool, p: &Params) -> Result<FileChange, String> {
    let text = config.text.as_deref().unwrap_or_default();
    let after = if install {
        Some(merge_ours(text, p).map_err(|e| format!("{}: {e}", config.path.display()))?)
    } else {
        let s = strip_ours(text);
        match &config.text {
            None => None,
            Some(_) if s.trim().is_empty() => None,
            Some(_) => Some(s),
        }
    };
    Ok(FileChange {
        path: config.path.clone(),
        before: config.text.clone(),
        after,
    })
}

/// What `status` says about the profile's `config.yaml` for `p`: entries
/// current, out of date, none, or the file absent ([`state`]).
pub fn config_status(config: &FileState, p: &Params) -> Status {
    let path = config.path.display();
    let (line, ok) = match config.text.as_deref().map(|t| state(t, p)) {
        Some(Some(true)) => (format!("{path}: foremAIn's entries current"), true),
        Some(Some(false)) => (
            format!(
                "{path}: foremAIn's entries out of date or for another repo, bus or session (re-run: foremain adapter install hermes --apply)"
            ),
            false,
        ),
        Some(None) => (format!("{path}: no foremAIn entries"), false),
        None => (format!("{path}: absent"), false),
    };
    Status {
        lines: vec![line],
        ok,
    }
}

/// The notes `install` and `status` print about the profile's `config.yaml`
/// for `p`: no bus named, and the agent-bus hook also running
/// ([`has_legacy_bus_hook`]). Each starts with a newline; empty when none
/// applies.
pub fn config_notes(config: &FileState, p: &Params) -> String {
    let mut n = String::new();
    if p.bus.is_none() {
        n.push_str("\nnote: no bus is named (--bus) or declared by the repository, so the hooks deliver no bus events and no MCP server is written. Re-run with --bus <name> to add them.");
    }
    if has_legacy_bus_hook(config.text.as_deref().unwrap_or_default()) {
        n.push_str(&format!("\nnote: {} also runs today's bus hook (abus deliver); with both, each bus event shows twice. Remove that hook entry once foremAIn's is in place.", config.path.display()));
    }
    n
}

#[cfg(test)]
mod tests {
    use foremain_core::guard::{GuardId, Refusal};

    use super::*;

    fn params(bus: Option<&str>) -> Params {
        Params {
            repo: "/w/repo dir".into(),
            session: "profile-a-01234567".into(),
            bus: bus.map(str::to_owned),
        }
    }

    #[test]
    fn first_pre_llm_call_is_session_start() {
        let e = parse_input(
            EventKind::PromptSubmit,
            r#"{"hook_event_name":"pre_llm_call","tool_name":null,"tool_input":null,"session_id":"h1","cwd":"/gw","profile":"default","extra":{"is_first_turn":true}}"#,
        )
        .unwrap();
        assert_eq!(e.kind, EventKind::SessionStart);
        assert_eq!(e.session_id.as_deref(), Some("h1"));
        assert_eq!(e.cwd.as_deref(), Some("/gw"));
        let e = parse_input(
            EventKind::PromptSubmit,
            r#"{"hook_event_name":"pre_llm_call","extra":{"is_first_turn":false}}"#,
        )
        .unwrap();
        assert_eq!(e.kind, EventKind::PromptSubmit);
        assert!(parse_input(EventKind::PromptSubmit, "{").is_err());
        assert!(parse_input(EventKind::PromptSubmit, "[]").is_err());
        assert!(parse_input(EventKind::PromptSubmit, "").is_ok());
    }

    #[test]
    fn terminal_write_file_and_patch_become_core_tools() {
        let e = parse_input(
            EventKind::ToolBefore,
            r#"{"hook_event_name":"pre_tool_call","tool_name":"terminal","tool_input":{"command":"git status","workdir":"sub"},"cwd":"/w"}"#,
        )
        .unwrap();
        assert_eq!(e.cwd.as_deref(), Some("/w/sub"));
        assert_eq!(
            e.tool,
            Some(Tool::Shell {
                command: "git status".into()
            })
        );
        let e = parse_input(
            EventKind::ToolBefore,
            r#"{"tool_name":"write_file","tool_input":{"path":"/w/a.txt","content":"x"}}"#,
        )
        .unwrap();
        assert!(matches!(e.tool, Some(Tool::Write { ref path, .. }) if path == "/w/a.txt"));
        let e = parse_input(
            EventKind::ToolBefore,
            r#"{"tool_name":"patch","tool_input":{"mode":"replace","path":"b.rs","old_string":"a","new_string":"b"}}"#,
        )
        .unwrap();
        assert!(matches!(e.tool, Some(Tool::Write { ref path, .. }) if path == "b.rs"));
        let envelope = "*** Begin Patch\n*** Update File: c.rs\n@@\n-a\n+b\n*** Add File: d.rs\n+x\n*** End Patch\n";
        let e = parse_input(
            EventKind::ToolBefore,
            &json!({"tool_name": "patch", "tool_input": {"mode": "patch", "patch": envelope}})
                .to_string(),
        )
        .unwrap();
        assert_eq!(
            e.tool,
            Some(Tool::Writes {
                tool: "patch".into(),
                paths: vec!["c.rs".into(), "d.rs".into()]
            })
        );
        let e = parse_input(
            EventKind::ToolBefore,
            r#"{"tool_name":"web_search","tool_input":{"query":"x"}}"#,
        )
        .unwrap();
        assert!(matches!(e.tool, Some(Tool::Other { .. })));
    }

    #[test]
    fn render_block_context_and_silence() {
        let o = Outcome {
            refusal: Some(Refusal {
                guard: GuardId::DestructiveGit,
                what: "x".into(),
                text: "Refused: x".into(),
            }),
            ..Outcome::default()
        };
        let r = render(EventKind::ToolBefore, &o);
        assert_eq!(r.exit, 2);
        assert_eq!(r.stderr, "Refused: x\n");
        let v: Value = serde_json::from_str(&r.stdout).unwrap();
        assert_eq!(v, json!({"action": "block", "message": "Refused: x"}));
        let o = Outcome {
            context: vec!["a".into()],
            notices: vec!["n".into()],
            ..Outcome::default()
        };
        let v: Value = serde_json::from_str(&render(EventKind::SessionStart, &o).stdout).unwrap();
        assert_eq!(
            v,
            json!({"context": "a\n\nforemAIn notice for the person:\nn"})
        );
        assert_eq!(render(EventKind::SessionEnd, &o), Rendered::default());
        assert_eq!(
            render(EventKind::PromptSubmit, &Outcome::default()),
            Rendered::default()
        );
    }

    #[test]
    fn profile_ids_are_stable_readable_and_valid() {
        let a = profile_session_id("/h/.hermes");
        assert_eq!(a, profile_session_id("/h/.hermes/"));
        assert!(a.starts_with("profile-hermes-"), "{a}");
        assert_ne!(a, profile_session_id("/other/.hermes"));
        assert!(profile_session_id("/p/work one").starts_with("profile-work-one-"));
        assert!(foremain_core::session::file_name(HARNESS, &a).is_some());
    }

    fn yaml(text: &str) -> Value {
        serde_norway::from_str(text).unwrap_or_else(|e| panic!("{e}\n{text}"))
    }

    #[test]
    fn merge_into_an_empty_file_and_strip_back() {
        let p = params(Some("team"));
        let m = merge_ours("", &p).unwrap();
        let v = yaml(&m);
        assert_eq!(
            v["hooks"]["pre_llm_call"][0]["command"],
            "foremain hook --harness hermes --session profile-a-01234567 --repo '/w/repo dir' --bus team prompt.submit"
        );
        assert_eq!(v["hooks"]["pre_tool_call"][0]["matcher"], TOOL_MATCHER);
        assert_eq!(v["hooks"]["on_session_end"][0]["timeout"], 10);
        assert_eq!(
            v["mcp_servers"]["foremain"]["args"],
            json!(["bus", "mcp", "--bus", "team"])
        );
        assert_eq!(
            v["mcp_servers"]["foremain"]["env"]["FOREMAIN_SESSION_ID"],
            "profile-a-01234567"
        );
        assert!(m.lines().all(|l| l.ends_with(TAG)));
        assert_eq!(strip_ours(&m), "");
        assert_eq!(state(&m, &p), Some(true));
        assert_eq!(state(&m, &params(None)), Some(false));
        assert_eq!(state("model:\n  default: x\n", &p), None);
        // Without a bus, no MCP server and no --bus.
        let m = merge_ours("", &params(None)).unwrap();
        assert!(!m.contains("mcp_servers") && !m.contains("--bus"));
    }

    #[test]
    fn merge_keeps_the_persons_entries_and_strip_restores_byte_for_byte() {
        // The last child of `hooks` is one foremAIn extends.
        let last = "hooks:\n  pre_llm_call:\n    - command: \"abus deliver\"\n";
        let m = merge_ours(last, &params(None)).unwrap();
        let v = yaml(&m);
        assert_eq!(v["hooks"]["pre_llm_call"][0]["command"], "abus deliver");
        assert!(v["hooks"]["pre_llm_call"][1]["command"].is_string(), "{m}");
        assert_eq!(strip_ours(&m), last);
        let mine = "_config_version: 51\nmodel:\n  default: \"m\"   # local\nhooks:\n  pre_llm_call:\n  - command: \"abus deliver --hook hermes --bus b\"\n    timeout: 30\n  post_tool_call:\n    - command: \"log-it\"\n\nmcp_servers:\n  other:\n    command: \"x\"\nterminal:\n  backend: local\n";
        let p = params(Some("b"));
        let m = merge_ours(mine, &p).unwrap();
        let v = yaml(&m);
        // The person's hook first, foremAIn's after it, in the same list.
        assert_eq!(
            v["hooks"]["pre_llm_call"][0]["command"],
            "abus deliver --hook hermes --bus b"
        );
        assert!(
            v["hooks"]["pre_llm_call"][1]["command"]
                .as_str()
                .unwrap()
                .ends_with("prompt.submit")
        );
        assert_eq!(v["hooks"]["post_tool_call"][0]["command"], "log-it");
        assert!(v["hooks"]["pre_tool_call"][0]["command"].is_string());
        assert_eq!(v["mcp_servers"]["other"]["command"], "x");
        assert_eq!(v["mcp_servers"]["foremain"]["command"], "foremain");
        assert_eq!(v["terminal"]["backend"], "local");
        assert_eq!(v["model"]["default"], "m");
        assert_eq!(strip_ours(&m), mine);
        assert_eq!(merge_ours(&m, &p).unwrap(), m, "merge is idempotent");
        assert!(has_legacy_bus_hook(&m));
        assert!(!has_legacy_bus_hook(&merge_ours("", &p).unwrap()));
    }

    #[test]
    fn inline_empty_values_are_opened_and_restored() {
        let mine = "hooks: {}\nmcp_servers: null\n";
        let p = params(Some("b"));
        let m = merge_ours(mine, &p).unwrap();
        let v = yaml(&m);
        assert!(v["hooks"]["pre_llm_call"][0]["command"].is_string());
        assert!(v["mcp_servers"]["foremain"].is_object());
        assert_eq!(strip_ours(&m), mine);
        assert!(merge_ours("hooks: {pre_llm_call: []}\n", &p).is_err());
        assert!(merge_ours("hooks:\n  pre_llm_call: []\n", &p).is_err());
        assert!(merge_ours("mcp_servers:\n  foremain:\n    command: y\n", &p).is_err());
    }

    #[test]
    fn a_key_foremain_created_stays_when_the_person_added_under_it() {
        let p = params(None);
        let m = merge_ours("model: {}\n", &p).unwrap();
        // The person adds their own hook under foremAIn's on_session_end key.
        let m = m.replacen(
            "  on_session_end:  # foremain:managed\n",
            "  on_session_end:  # foremain:managed\n    - command: \"mine\"\n",
            1,
        );
        let s = strip_ours(&m);
        let v = yaml(&s);
        assert_eq!(v["hooks"]["on_session_end"][0]["command"], "mine");
        assert!(v["hooks"].get("pre_llm_call").is_none());
        assert!(!s.contains(TAG));
    }

    #[test]
    fn shipped_example_matches_the_render() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../adapters/hermes/config.example.yaml"
        );
        let shipped = std::fs::read_to_string(path).unwrap();
        let p = Params {
            repo: "/path/to/repo".into(),
            session: "profile-hermes-0123abcd".into(),
            bus: Some("my-bus".into()),
        };
        assert_eq!(shipped, merge_ours(EXAMPLE_HEAD, &p).unwrap());
    }

    /// The person's part of the shipped example.
    const EXAMPLE_HEAD: &str = "# Example: what `foremain adapter install hermes --bus my-bus --repo /path/to/repo`\n# adds to a profile's config.yaml. Lines ending in the foremain comment are\n# foremAIn's; `foremain adapter uninstall hermes --apply` removes exactly those.\nmodel:\n  default: \"your-model\"\n";

    /// A small deterministic generator (no extra dependency): configs built
    /// from the shapes a person's `config.yaml` really has: comments, blank
    /// lines, scalars, an existing `hooks:` block with foreign entries at
    /// either list indent, inline empty values, `mcp_servers` with a foreign
    /// server, CRLF-free text with or without a final newline.
    struct Gen(u64);

    impl Gen {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            self.0 >> 33
        }
        fn pick<'a>(&mut self, xs: &[&'a str]) -> &'a str {
            xs[usize::try_from(self.next()).unwrap() % xs.len()]
        }
        fn chance(&mut self, n: u64) -> bool {
            self.next().is_multiple_of(n)
        }
    }

    fn config(g: &mut Gen) -> String {
        let mut out: Vec<String> = Vec::new();
        let tops = [
            "model:\n  default: \"m\"",
            "# a comment of the person's",
            "",
            "display:\n  theme: dark  # trailing comment",
            "toolsets: [terminal, file]",
            "memory:\n  enabled: true\n  limit: 10",
        ];
        for _ in 0..(g.next() % 4) {
            out.push(g.pick(&tops).to_owned());
        }
        match g.next() % 5 {
            0 => {}
            1 => out.push("hooks: {}".into()),
            2 => out.push("hooks:".into()),
            3 => {
                let pad = g.pick(&["  ", "    "]);
                let item = g.pick(&["", "  "]);
                out.push(format!(
                    "hooks:\n{pad}pre_llm_call:\n{pad}{item}- command: \"my-tool\"\n{pad}{item}  timeout: 5"
                ));
            }
            _ => {
                let pad = g.pick(&["  ", "    "]);
                out.push(format!(
                    "hooks:\n{pad}# my hooks\n{pad}on_session_end:\n{pad}  - command: \"bye\""
                ));
            }
        }
        if g.chance(2) {
            out.push(g.pick(&tops).to_owned());
        }
        match g.next() % 4 {
            0 => out.push("mcp_servers:\n  other:\n    command: \"other\"".into()),
            1 => out.push("mcp_servers: {}".into()),
            _ => {}
        }
        let mut s = out.join("\n");
        if g.chance(3) || s.is_empty() {
            s.push('\n');
        }
        s
    }

    /// The config-writing properties, over generated configs: merge never
    /// panics; when it succeeds it is idempotent, reports current, keeps
    /// every line of the person's, and uninstall gives back the original
    /// (up to a final newline).
    #[test]
    fn merge_and_strip_properties_over_generated_configs() {
        let mut g = Gen(0x5eed);
        let mut merged_ok = 0;
        for _ in 0..2_000 {
            let text = config(&mut g);
            let p = params(if g.chance(2) { Some("b") } else { None });
            let Ok(m) = merge_ours(&text, &p) else {
                continue;
            };
            merged_ok += 1;
            assert_eq!(merge_ours(&m, &p).as_ref(), Ok(&m), "idempotent:\n{text}");
            assert_eq!(state(&m, &p), Some(true), "current after merge:\n{text}");
            for l in text.lines().filter(|l| !l.trim().is_empty()) {
                let kept = m.lines().any(|n| {
                    n == l || n.starts_with(l.trim_end()) || (n.contains(WAS) && l.ends_with("{}"))
                });
                assert!(kept, "person's line {l:?} lost:\n{text}\n---\n{m}");
            }
            let back = strip_ours(&m);
            assert_eq!(
                back.trim_end_matches('\n'),
                text.trim_end_matches('\n'),
                "strip(merge(x)) != x:\n{text}\n---\n{m}"
            );
            assert_eq!(state(&back, &p), None, "{back}");
        }
        assert!(merged_ok > 500, "only {merged_ok} configs merged");
    }

    #[test]
    fn a_persons_own_foremain_comment_survives_uninstall() {
        let text = "model:\n  default: \"m\"  # foremain\n";
        let p = params(None);
        let m = merge_ours(text, &p).unwrap();
        assert_eq!(strip_ours(&m), text);
    }

    fn config_file(text: Option<&str>) -> FileState {
        FileState {
            path: "/p/config.yaml".into(),
            text: text.map(str::to_owned),
        }
    }

    #[test]
    fn install_writes_an_absent_empty_or_foreign_config() {
        let p = params(Some("team"));
        let ours = merge_ours("", &p).unwrap();
        let c = config_change(&config_file(None), true, &p).unwrap();
        assert_eq!(c.path, Path::new("/p/config.yaml"));
        assert_eq!((c.before, c.after.as_deref()), (None, Some(ours.as_str())));
        let c = config_change(&config_file(Some("")), true, &p).unwrap();
        assert_eq!(c.after.as_deref(), Some(ours.as_str()));
        let mine = "model:\n  default: \"m\"\n";
        let c = config_change(&config_file(Some(mine)), true, &p).unwrap();
        let after = c.after.unwrap();
        assert!(after.starts_with(mine), "{after}");
        assert_eq!(state(&after, &p), Some(true));
    }

    #[test]
    fn reinstall_keeps_the_bytes_and_uninstall_restores_or_removes() {
        let p = params(Some("team"));
        let mine = "model:\n  default: \"m\"\n";
        let installed = merge_ours(mine, &p).unwrap();
        assert!(
            !config_change(&config_file(Some(&installed)), true, &p)
                .unwrap()
                .changed()
        );
        let c = config_change(&config_file(Some(&installed)), false, &p).unwrap();
        assert_eq!(c.after.as_deref(), Some(mine));
        let only_ours = merge_ours("", &p).unwrap();
        let c = config_change(&config_file(Some(&only_ours)), false, &p).unwrap();
        assert_eq!(c.after, None);
        assert!(c.changed());
        let c = config_change(&config_file(None), false, &p).unwrap();
        assert_eq!((c.before, c.after), (None, None));
        let c = config_change(&config_file(Some("")), false, &p).unwrap();
        assert_eq!((c.before.as_deref(), c.after), (Some(""), None));
    }

    #[test]
    fn install_refuses_a_config_it_cannot_extend_naming_the_file() {
        let bad = config_file(Some("hooks:\n  pre_llm_call: [{command: x}]\n"));
        let e = config_change(&bad, true, &params(None)).unwrap_err();
        assert!(e.starts_with("/p/config.yaml: "), "{e}");
    }

    #[test]
    fn status_lines_for_current_stale_none_and_absent() {
        let p = params(Some("team"));
        let installed = merge_ours("", &p).unwrap();
        let cases = [
            (
                Some(installed.as_str()),
                &p,
                "/p/config.yaml: foremAIn's entries current",
                true,
            ),
            (
                Some(installed.as_str()),
                &params(Some("other")),
                "/p/config.yaml: foremAIn's entries out of date or for another repo, bus or session (re-run: foremain adapter install hermes --apply)",
                false,
            ),
            (
                Some("model:\n  default: x\n"),
                &p,
                "/p/config.yaml: no foremAIn entries",
                false,
            ),
            (None, &p, "/p/config.yaml: absent", false),
        ];
        for (text, p, line, ok) in cases {
            assert_eq!(
                config_status(&config_file(text), p),
                Status {
                    lines: vec![line.to_owned()],
                    ok
                }
            );
        }
    }

    #[test]
    fn notes_for_no_bus_and_the_agent_bus_hook() {
        let legacy = "hooks:\n  pre_llm_call:\n    - command: \"abus deliver --hook hermes\"\n";
        assert_eq!(config_notes(&config_file(None), &params(Some("b"))), "");
        assert_eq!(
            config_notes(&config_file(Some(legacy)), &params(None)),
            "\nnote: no bus is named (--bus) or declared by the repository, so the hooks deliver no bus events and no MCP server is written. Re-run with --bus <name> to add them.\nnote: /p/config.yaml also runs today's bus hook (abus deliver); with both, each bus event shows twice. Remove that hook entry once foremAIn's is in place."
        );
    }

    /// A place in the repository `/w/r` with home `/h`, `args` on the
    /// command line, bus `team` declared, and `/real/` in front of every
    /// path that exists (`/h/.hermes` and `/p`).
    fn at<'a>(
        env: &'a dyn Fn(&str) -> Option<String>,
        args: &'a dyn Fn(&str) -> Option<String>,
    ) -> Place<'a> {
        #[allow(clippy::unnecessary_wraps)]
        fn declared() -> Option<String> {
            Some("team".into())
        }
        fn canonical(p: &Path) -> Option<PathBuf> {
            let p = p.to_str()?;
            ["/h/.hermes", "/p"]
                .contains(&p)
                .then(|| PathBuf::from(format!("/real{p}")))
        }
        Place {
            arg: args,
            declared_bus: &declared,
            canonical: &canonical,
            ..Place::bare(
                Scope::Project,
                Some(Path::new("/w/r")),
                Some(Path::new("/h")),
                env,
            )
        }
    }

    #[test]
    fn the_plan_takes_the_profile_from_the_flag_then_hermes_home_then_home() {
        let unset = |_: &str| None;
        let hermes_home = |k: &str| (k == "HERMES_HOME").then(|| "/p".to_owned());
        let flags = |k: &str| match k {
            "hermes-home" => Some("/q/work".to_owned()),
            "bus" => Some("mine".to_owned()),
            _ => None,
        };
        let p = plan(&at(&unset, &unset)).unwrap();
        assert_eq!(
            p,
            Plan {
                profile: "/real/h/.hermes".into(),
                config: PathBuf::from("/real/h/.hermes/config.yaml"),
                params: Params {
                    repo: "/w/r".into(),
                    session: profile_session_id("/real/h/.hermes"),
                    bus: Some("team".into()),
                },
            }
        );
        assert_eq!(plan(&at(&hermes_home, &unset)).unwrap().profile, "/real/p");
        let p = plan(&at(&hermes_home, &flags)).unwrap();
        assert_eq!(
            (p.profile.as_str(), p.params.bus.as_deref()),
            ("/q/work", Some("mine"))
        );
        assert_eq!(
            (WIRING.files[0].path)(&at(&hermes_home, &flags)),
            Ok(p.config)
        );
        let homeless = Place {
            home: None,
            ..at(&unset, &unset)
        };
        assert_eq!(
            plan(&homeless),
            Err("no Hermes profile directory".to_owned())
        );
        let rootless = Place {
            root: None,
            ..at(&unset, &unset)
        };
        assert!(plan(&rootless).is_err());
    }

    #[test]
    fn wiring_is_the_profile_config_then_agents_md_in_a_repository() {
        assert_eq!(WIRING.files.len(), 1);
        assert_eq!(WIRING.files[0].scopes, [Scope::Project]);
        assert!(!WIRING.files[0].unreadable_is_absent);
        assert_eq!(WIRING.instructions, Some("AGENTS.md"));
        assert_eq!(
            (WIRING.needs_repository, WIRING.needs_repository_fix),
            (
                "Hermes hooks run outside the project, so each names the repository its sessions work in",
                "run inside the repository, or pass --repo <dir>"
            )
        );
        assert_eq!(WIRING.without_repository, None);
        assert_eq!(
            WIRING.unplaced,
            Some(Refused {
                why: "neither --hermes-home, HERMES_HOME nor HOME is set",
                fix: "pass --hermes-home <dir>",
            })
        );
        assert_eq!(
            WIRING.refused,
            Refused {
                why: "foremAIn changes only files it can extend line by line, and never replaces one",
                fix: "fix or move the file, then re-run",
            }
        );
    }

    #[test]
    fn the_wired_file_changes_and_checks_the_config_for_the_plan() {
        let unset = |_: &str| None;
        let place = at(&unset, &unset);
        let plan = plan(&place).unwrap();
        let f = &WIRING.files[0];
        let config = FileState {
            path: plan.config.clone(),
            text: None,
        };
        let step = files::Step {
            install: true,
            force_enable: false,
            scope: Scope::Project,
        };
        let (c, note) = (f.change)(&config, step, &place).unwrap();
        assert_eq!(note, "");
        assert_eq!(c, config_change(&config, true, &plan.params).unwrap());
        let installed = FileState {
            path: plan.config.clone(),
            text: c.after,
        };
        assert_eq!(
            (f.status)(&installed, &place),
            Status {
                lines: vec!["/real/h/.hermes/config.yaml: foremAIn's entries current".into()],
                ok: true,
            }
        );
    }

    #[test]
    fn the_notes_name_the_profile_its_session_and_bus() {
        let unset = |_: &str| None;
        let place = at(&unset, &unset);
        let sid = profile_session_id("/real/h/.hermes");
        let status = (WIRING.status_note.unwrap())(&[], &place);
        assert_eq!(
            status,
            format!(
                "hermes: profile /real/h/.hermes is session {sid}; bus: team\n\nhermes: hook format targeted: Hermes Agent 0.22.5; a version without pre_tool_call skips it, and the git shim and git hooks guard instead (foremain adapter install git)"
            )
        );
        let legacy = FileState {
            path: "/real/h/.hermes/config.yaml".into(),
            text: Some(
                "hooks:\n  pre_llm_call:\n    - command: \"abus deliver --hook hermes\"\n".into(),
            ),
        };
        let status = (WIRING.status_note.unwrap())(std::slice::from_ref(&legacy), &place);
        assert!(
            status.contains(
                "bus: team\nnote: /real/h/.hermes/config.yaml also runs today's bus hook"
            ),
            "{status}"
        );
        let installed = (WIRING.installed_note.unwrap())(&[legacy], &place);
        assert!(
            installed.starts_with("\nnote: /real/h/.hermes/config.yaml also runs"),
            "{installed}"
        );
        assert!(
            installed.contains(&format!(
                "HERMES_HOME=/real/h/.hermes hermes gateway stop\nStart this profile's sessions with: HERMES_HOME=/real/h/.hermes foremain run hermes -- chat (so foremain commands from the terminal tool run as session {sid})"
            )),
            "{installed}"
        );
    }
}
