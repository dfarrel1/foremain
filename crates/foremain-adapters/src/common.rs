//! What the adapters share: reading hook JSON, joining a tool call's own
//! directory, the Claude Code style of output (used by Claude Code, Codex CLI
//! and Gemini CLI, each with its own rules about which event takes what),
//! and the Claude Code style of hooks file (Codex CLI, Gemini CLI).
//! Each adapter keeps only what is its harness's own: field names, event
//! names, tool names and those rules.

use foremain_core::event::{EventKind, Outcome};
use serde_json::{Map, Value, json};

use crate::Rendered;

/// A non-empty string field.
pub(crate) fn str_field(v: &Value, k: &str) -> Option<String> {
    v.get(k)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

/// The first non-empty string among `keys`.
pub(crate) fn first_str(v: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| str_field(v, k))
}

/// The first boolean among `keys`, else false.
pub(crate) fn first_bool(v: &Value, keys: &[&str]) -> bool {
    keys.iter()
        .find_map(|k| v.get(k).and_then(Value::as_bool))
        .unwrap_or(false)
}

/// Hook input as a JSON object: `None` for empty input (an event with
/// nothing known), an error for anything that is not a JSON object.
pub(crate) fn object(input: &str) -> Result<Option<Value>, String> {
    if input.trim().is_empty() {
        return Ok(None);
    }
    let v: Value =
        serde_json::from_str(input).map_err(|e| format!("hook input is not JSON: {e}"))?;
    if !v.is_object() {
        return Err("hook input is not a JSON object".into());
    }
    Ok(Some(v))
}

/// The directory a tool call runs in: its own `dir`, joined to `base` when
/// relative.
pub(crate) fn join_workdir(base: Option<&str>, dir: String) -> String {
    match base {
        Some(base) if !dir.starts_with('/') => format!("{}/{dir}", base.trim_end_matches('/')),
        _ => dir,
    }
}

/// Where an event's added context goes, in the Claude Code output style.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Context {
    /// `hookSpecificOutput.additionalContext`.
    Added,
    /// Shown to the person in `systemMessage`, since the event reads no
    /// added context.
    Shown,
    /// Dropped.
    Dropped,
}

/// One harness's rules for the Claude Code output style.
pub(crate) struct Style {
    /// The harness's hook name for a core event.
    pub hook_name: fn(EventKind) -> &'static str,
    /// Where each event's context goes.
    pub context: fn(EventKind) -> Context,
    /// Whether each event carries `systemMessage`.
    pub notices: fn(EventKind) -> bool,
    /// The `decision` that sends the agent back at the end of a turn.
    pub send_back: &'static str,
}

/// Render in the Claude Code style: a refusal exits 2 with its text on
/// standard error; otherwise one JSON object on standard output, or nothing.
pub(crate) fn render_claude_style(style: &Style, kind: EventKind, outcome: &Outcome) -> Rendered {
    if let Some(r) = &outcome.refusal {
        return Rendered {
            stdout: String::new(),
            stderr: format!("{}\n", r.text),
            exit: 2,
        };
    }
    let mut obj = Map::new();
    let mut shown: Vec<&str> = outcome.notices.iter().map(String::as_str).collect();
    if !outcome.context.is_empty() {
        match (style.context)(kind) {
            Context::Added => {
                obj.insert(
                    "hookSpecificOutput".into(),
                    json!({
                        "hookEventName": (style.hook_name)(kind),
                        "additionalContext": outcome.context.join("\n\n"),
                    }),
                );
            }
            Context::Shown => shown.extend(outcome.context.iter().map(String::as_str)),
            Context::Dropped => {}
        }
    }
    if let Some(reason) = &outcome.send_back
        && kind == EventKind::TurnEnd
    {
        obj.insert("decision".into(), json!(style.send_back));
        obj.insert("reason".into(), json!(reason));
    }
    if !shown.is_empty() && (style.notices)(kind) {
        obj.insert("systemMessage".into(), json!(shown.join("\n")));
    }
    if obj.is_empty() {
        return Rendered::default();
    }
    Rendered {
        stdout: format!("{}\n", Value::Object(obj)),
        stderr: String::new(),
        exit: 0,
    }
}

/// One wired event: hook name, matcher, core event and timeout.
pub(crate) type Wire = (&'static str, Option<&'static str>, EventKind, u32);

/// A Claude Code style hooks file (`{"hooks": {"<Event>": [group, ...]}}`)
/// and foremAIn's groups in it.
pub(crate) struct HooksFile {
    /// Every foremAIn command starts with this; it is how foremAIn finds
    /// exactly its own groups.
    pub prefix: &'static str,
    /// Hook name, matcher, core event and timeout, per wired event.
    pub wiring: fn() -> Vec<Wire>,
    /// Give each hook a `name` (`foremain-<event>`).
    pub named: bool,
    /// Remove the `hooks` key when foremAIn's groups were all it held.
    pub drop_empty: bool,
}

impl HooksFile {
    /// The command a wired event runs.
    pub fn command(&self, kind: EventKind) -> String {
        format!("{}{}", self.prefix, kind.name())
    }

    /// foremAIn's `hooks` object: one group per wired event.
    pub fn ours(&self) -> Value {
        let mut hooks = Map::new();
        for (hook, matcher, kind, timeout) in (self.wiring)() {
            let mut group = Map::new();
            if let Some(m) = matcher {
                group.insert("matcher".into(), json!(m));
            }
            let mut h = Map::new();
            if self.named {
                h.insert("name".into(), json!(format!("foremain-{}", kind.name())));
            }
            h.insert("type".into(), json!("command"));
            h.insert("command".into(), json!(self.command(kind)));
            h.insert("timeout".into(), json!(timeout));
            group.insert("hooks".into(), json!([Value::Object(h)]));
            hooks.insert(hook.into(), Value::Array(vec![Value::Object(group)]));
        }
        json!({ "hooks": hooks })
    }

    fn is_ours(&self, group: &Value) -> bool {
        group
            .get("hooks")
            .and_then(Value::as_array)
            .is_some_and(|hs| {
                hs.iter().any(|h| {
                    h.get("command")
                        .and_then(Value::as_str)
                        .is_some_and(|c| c.starts_with(self.prefix))
                })
            })
    }

    /// Remove every foremAIn group, dropping event arrays that become empty;
    /// every other entry is kept as it was.
    pub fn strip(&self, doc: &mut Value) {
        let Some(hooks) = doc.get_mut("hooks").and_then(Value::as_object_mut) else {
            return;
        };
        let mut emptied = Vec::new();
        for (event, groups) in hooks.iter_mut() {
            if let Some(arr) = groups.as_array_mut() {
                let before = arr.len();
                arr.retain(|g| !self.is_ours(g));
                if arr.is_empty() && before > 0 {
                    emptied.push(event.clone());
                }
            }
        }
        for e in emptied {
            hooks.remove(&e);
        }
        if self.drop_empty
            && hooks.is_empty()
            && let Some(obj) = doc.as_object_mut()
        {
            obj.remove("hooks");
        }
    }

    /// Add foremAIn's groups (after removing any earlier copy). Errors when
    /// the file is not shaped like a hooks file.
    pub fn merge(&self, doc: &mut Value) -> Result<(), String> {
        if !doc.is_object() {
            return Err("the file is not a JSON object".into());
        }
        self.strip(doc);
        let obj = doc.as_object_mut().expect("checked object");
        let hooks = obj
            .entry("hooks")
            .or_insert_with(|| Value::Object(Map::new()));
        let Some(hooks) = hooks.as_object_mut() else {
            return Err("its \"hooks\" key is not an object".into());
        };
        let ours = self.ours();
        for (event, groups) in ours["hooks"].as_object().expect("built object") {
            let slot = hooks
                .entry(event.clone())
                .or_insert_with(|| Value::Array(Vec::new()));
            let Some(arr) = slot.as_array_mut() else {
                return Err(format!("its \"hooks.{event}\" key is not an array"));
            };
            arr.extend(groups.as_array().expect("built array").iter().cloned());
        }
        Ok(())
    }

    /// Which wired events the file carries foremAIn's current group for, and
    /// which it lacks.
    pub fn wired(&self, doc: &Value) -> (Vec<&'static str>, Vec<&'static str>) {
        let (mut have, mut lack) = (Vec::new(), Vec::new());
        for (hook, matcher, kind, _) in (self.wiring)() {
            let want = self.command(kind);
            let ok = doc["hooks"][hook].as_array().is_some_and(|arr| {
                arr.iter().any(|g| {
                    g.get("matcher").and_then(Value::as_str) == matcher
                        && g["hooks"].as_array().is_some_and(|hs| {
                            hs.iter()
                                .any(|h| h["command"].as_str() == Some(want.as_str()))
                        })
                })
            });
            if ok { have.push(hook) } else { lack.push(hook) }
        }
        (have, lack)
    }
}
