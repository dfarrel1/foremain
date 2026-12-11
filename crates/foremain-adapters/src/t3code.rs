//! T3 Code as a harness host (design 5.3): T3 Code starts Claude Code
//! through the Claude Agent SDK and Codex CLI through its app-server, so
//! foremAIn's hooks run inside its threads once each harness loads them.
//!
//! Measured with T3 Code 0.1.14, Claude Code 2.1.337 and codex-cli 0.172.0
//! (docs/harnesses.md):
//!
//! | Harness in a T3 Code thread | How foremAIn's hooks load |
//! |---|---|
//! | Claude Code | Plugins enabled in the instance's Claude config directory, and plugins named by `--plugin-dir` in the instance's launch arguments. A plugin loaded from a clone (`claude --plugin-dir <clone>`) has only the second way in T3 Code |
//! | Codex CLI | `$CODEX_HOME/hooks.json` of the instance's Codex home, once trusted with Codex's `/hooks` (`foremain adapter install codex --user`) |
//!
//! `foremain adapter install t3code` writes a plugin directory holding the
//! Claude Code plugin's hooks file, the bus MCP server and the skills, and adds
//! `--plugin-dir <that directory>` to every Claude instance in T3 Code's
//! `userdata/settings.json`. This module holds the file contents, the
//! changes install and uninstall make to them, and the status lines; the
//! command finds the files, reads them and does the writing.

use std::path::Path;

use serde_json::{Map, Value, json};

use crate::files::{self, FileChange, FileState, Status};

/// The harness name `foremain adapter` takes.
pub const HARNESS: &str = "t3code";

/// T3 Code's driver kind for Claude instances (`providerInstances.<id>.driver`).
pub const CLAUDE_DRIVER: &str = "claudeAgent";

/// The plugin's hooks, as shipped for Claude Code.
pub const HOOKS_JSON: &str = include_str!("../../../adapters/claude-code/plugin/hooks/hooks.json");

/// Text in the manifest's description that marks the directory as written
/// by `foremain adapter install t3code`.
pub const MANIFEST_MARKER: &str = "written by foremain adapter install t3code";

/// Where the plugin's manifest sits inside the plugin directory.
pub const MANIFEST_FILE: &str = ".claude-plugin/plugin.json";
/// Where the plugin's hooks sit inside the plugin directory.
pub const HOOKS_FILE: &str = "hooks/hooks.json";
/// The plugin's MCP servers file, which Claude Code reads at a plugin's root.
pub const MCP_FILE: &str = ".mcp.json";
/// Where T3 Code's settings sit inside its home, `$T3CODE_HOME` or `~/.t3`.
pub const SETTINGS_FILE: &str = "userdata/settings.json";

/// The plugin's MCP servers: the bus (`foremain bus mcp`), run from `PATH`
/// like the hooks.
pub const MCP_JSON: &str = "{\n  \"mcpServers\": {\n    \"foremain-bus\": {\n      \"command\": \"foremain\",\n      \"args\": [\"bus\", \"mcp\"]\n    }\n  }\n}\n";

/// The environment variable T3 Code sets in the Claude Code sessions it
/// starts: the T3 Code thread's id.
pub const THREAD_ENV: &str = "T3CODE_THREAD_ID";
/// The environment variable T3 Code sets for the Codex app-server it starts.
pub const CODEX_ORIGINATOR_ENV: &str = "CODEX_INTERNAL_ORIGINATOR_OVERRIDE";
/// The value T3 Code gives [`CODEX_ORIGINATOR_ENV`].
pub const CODEX_ORIGINATOR: &str = "T3 Code";

/// The host a hook runs under, from its environment: `t3code` when T3 Code
/// started the session, with the T3 Code thread id where the harness passes
/// it on (Claude Code does; Codex's app-server carries only the originator).
pub fn host_from_env(
    get: impl Fn(&str) -> Option<String>,
) -> Option<(&'static str, Option<String>)> {
    if let Some(t) = get(THREAD_ENV).filter(|t| !t.is_empty()) {
        return Some((HARNESS, Some(t)));
    }
    if get(CODEX_ORIGINATOR_ENV).as_deref() == Some(CODEX_ORIGINATOR) {
        return Some((HARNESS, None));
    }
    None
}

/// The plugin manifest for this build.
pub fn manifest(version: &str) -> String {
    let v = json!({
        "name": "foremain",
        "version": version,
        "description": format!("foremAIn hooks and skills for Claude Code sessions that T3 Code starts with --plugin-dir; {MANIFEST_MARKER}."),
        "license": "MIT OR Apache-2.0",
        "hooks": format!("./{HOOKS_FILE}"),
    });
    let mut s = serde_json::to_string_pretty(&v).unwrap_or_default();
    s.push('\n');
    s
}

/// Whether a manifest is one this adapter wrote.
pub fn is_ours(manifest_text: &str) -> bool {
    serde_json::from_str::<Value>(manifest_text)
        .ok()
        .and_then(|v| {
            v["description"]
                .as_str()
                .map(|d| d.contains(MANIFEST_MARKER))
        })
        .unwrap_or(false)
}

/// The launch arguments foremAIn adds to a Claude instance.
pub fn launch_arg(plugin_dir: &str) -> String {
    format!("--plugin-dir {plugin_dir}")
}

/// T3 Code splits launch arguments on whitespace, so a plugin directory
/// whose path holds whitespace cannot be named there.
pub fn check_dir(plugin_dir: &str) -> Result<(), String> {
    if plugin_dir.is_empty() || plugin_dir.chars().any(char::is_whitespace) {
        return Err(format!(
            "the plugin directory `{plugin_dir}` is empty or holds whitespace, which T3 Code's launch arguments cannot carry"
        ));
    }
    Ok(())
}

/// The byte span of `--plugin-dir <dir>` in `args`, by whitespace tokens.
fn span(args: &str, dir: &str) -> Option<(usize, usize)> {
    let mut toks: Vec<(usize, &str)> = Vec::new();
    let mut start = None;
    for (i, c) in args.char_indices() {
        match (c.is_whitespace(), start) {
            (true, Some(s)) => {
                toks.push((s, &args[s..i]));
                start = None;
            }
            (false, None) => start = Some(i),
            _ => {}
        }
    }
    if let Some(s) = start {
        toks.push((s, &args[s..]));
    }
    toks.windows(2)
        .find(|w| w[0].1 == "--plugin-dir" && w[1].1 == dir)
        .map(|w| (w[0].0, w[1].0 + w[1].1.len()))
}

/// Whether `args` carries `--plugin-dir <dir>`.
pub fn carries(args: &str, dir: &str) -> bool {
    span(args, dir).is_some()
}

/// `args` with `--plugin-dir <dir>` added at the end, unless present.
pub fn add_arg(args: &str, dir: &str) -> String {
    if carries(args, dir) {
        return args.to_owned();
    }
    let t = args.trim_end();
    if t.is_empty() {
        launch_arg(dir)
    } else {
        format!("{t} {}", launch_arg(dir))
    }
}

/// `args` with every `--plugin-dir <dir>` removed, and the whitespace that
/// joined it; the rest of the string is kept as written.
pub fn remove_arg(args: &str, dir: &str) -> String {
    let mut s = args.to_owned();
    while let Some((a, b)) = span(&s, dir) {
        let before = s[..a].trim_end_matches(char::is_whitespace).len();
        let (a, b) = if before < a {
            (before, b)
        } else {
            let tail = &s[b..];
            (
                a,
                b + tail.len() - tail.trim_start_matches(char::is_whitespace).len(),
            )
        };
        s.replace_range(a..b, "");
    }
    s
}

fn claude_ids(instances: &Map<String, Value>) -> Vec<String> {
    instances
        .iter()
        .filter(|(_, v)| v["driver"].as_str() == Some(CLAUDE_DRIVER))
        .map(|(k, _)| k.clone())
        .collect()
}

/// The settings with `--plugin-dir <dir>` in every Claude instance's launch
/// arguments. With no Claude instance, the default one (id `claudeAgent`)
/// is added with only that setting, which T3 Code merges over its defaults.
pub fn install(settings: &Value, dir: &str) -> Result<Value, String> {
    check_dir(dir)?;
    let mut doc = if settings.is_null() {
        json!({})
    } else {
        settings.clone()
    };
    let obj = doc
        .as_object_mut()
        .ok_or("T3 Code's settings are not a JSON object")?;
    let inst = obj
        .entry("providerInstances")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("providerInstances is not a JSON object")?;
    let mut ids = claude_ids(inst);
    if ids.is_empty() {
        inst.insert(CLAUDE_DRIVER.to_owned(), json!({ "driver": CLAUDE_DRIVER }));
        ids.push(CLAUDE_DRIVER.to_owned());
    }
    for id in ids {
        let entry = inst
            .get_mut(&id)
            .and_then(Value::as_object_mut)
            .ok_or_else(|| format!("providerInstances.{id} is not a JSON object"))?;
        let config = entry
            .entry("config")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .ok_or_else(|| format!("providerInstances.{id}.config is not a JSON object"))?;
        let args = match config.get("launchArgs") {
            None => String::new(),
            Some(Value::String(s)) => s.clone(),
            Some(_) => {
                return Err(format!(
                    "providerInstances.{id}.config.launchArgs is not a string"
                ));
            }
        };
        config.insert("launchArgs".to_owned(), Value::String(add_arg(&args, dir)));
    }
    Ok(doc)
}

/// The settings with exactly what [`install`] added taken out: the
/// argument, then a `launchArgs`, `config`, default instance or
/// `providerInstances` left empty by that.
pub fn uninstall(settings: &Value, dir: &str) -> Value {
    let mut doc = settings.clone();
    let Some(obj) = doc.as_object_mut() else {
        return doc;
    };
    let Some(inst) = obj
        .get_mut("providerInstances")
        .and_then(Value::as_object_mut)
    else {
        return doc;
    };
    for id in claude_ids(inst) {
        let Some(entry) = inst.get_mut(&id).and_then(Value::as_object_mut) else {
            continue;
        };
        let mut touched = false;
        if let Some(config) = entry.get_mut("config").and_then(Value::as_object_mut)
            && let Some(Value::String(args)) = config.get("launchArgs")
            && carries(args, dir)
        {
            touched = true;
            let rest = remove_arg(args, dir);
            if rest.trim().is_empty() {
                config.remove("launchArgs");
            } else {
                config.insert("launchArgs".to_owned(), Value::String(rest));
            }
            if config.is_empty() {
                entry.remove("config");
            }
        }
        if touched && id == CLAUDE_DRIVER && entry.len() == 1 && entry.contains_key("driver") {
            inst.remove(&id);
        }
    }
    if inst.is_empty() {
        obj.remove("providerInstances");
    }
    doc
}

/// Each Claude instance and whether its launch arguments carry the plugin
/// directory.
pub fn status(settings: &Value, dir: &str) -> Vec<(String, bool)> {
    let Some(inst) = settings["providerInstances"].as_object() else {
        return Vec::new();
    };
    claude_ids(inst)
        .into_iter()
        .map(|id| {
            let on = inst[&id]["config"]["launchArgs"]
                .as_str()
                .is_some_and(|a| carries(a, dir));
            (id, on)
        })
        .collect()
}

/// The changes `install` (or `uninstall`) makes to the plugin directory
/// `dir`: the manifest for `version`, [`HOOKS_JSON`] and [`MCP_JSON`]
/// written (or removed). Refuses a directory holding any of the three when
/// its manifest is not foremAIn's ([`is_ours`]).
pub fn plugin_changes(
    dir: &Path,
    manifest: &FileState,
    hooks: &FileState,
    mcp: &FileState,
    install: bool,
    version: &str,
) -> Result<Vec<FileChange>, String> {
    let ours = manifest.text.as_deref().is_some_and(is_ours);
    if [manifest, hooks, mcp].iter().any(|f| f.text.is_some()) && !ours {
        return Err(format!(
            "{} holds files foremAIn did not write (no `{MANIFEST_MARKER}` in {MANIFEST_FILE})",
            dir.display()
        ));
    }
    let change = |f: &FileState, after: String| FileChange {
        path: f.path.clone(),
        before: f.text.clone(),
        after: install.then_some(after),
    };
    Ok(vec![
        change(manifest, self::manifest(version)),
        change(hooks, HOOKS_JSON.to_owned()),
        change(mcp, MCP_JSON.to_owned()),
    ])
}

/// The change `install` (or `uninstall`) makes to T3 Code's
/// `userdata/settings.json`: `--plugin-dir <dir>` added to (or removed from)
/// every Claude instance ([`install`], [`uninstall`]), the file's own bytes
/// kept when nothing changes, and the file removed when uninstall leaves it
/// empty. Blank text is an empty object.
pub fn settings_change(
    settings: &FileState,
    dir: &str,
    install: bool,
) -> Result<FileChange, String> {
    files::json_change(
        settings,
        install,
        |d| {
            *d = self::install(d, dir)?;
            Ok(())
        },
        |d| *d = uninstall(d, dir),
    )
    .map(|(c, _)| c)
}

/// What `status` says about the plugin directory `dir`: its files current
/// for `version`, out of date, or not written.
pub fn plugin_status(
    dir: &Path,
    manifest: &FileState,
    hooks: &FileState,
    mcp: &FileState,
    version: &str,
) -> Status {
    let current = manifest.text.as_deref() == Some(self::manifest(version).as_str())
        && hooks.text.as_deref() == Some(HOOKS_JSON)
        && mcp.text.as_deref() == Some(MCP_JSON);
    let state = match (&manifest.text, current) {
        (_, true) => "current",
        (Some(_), false) => "out of date (re-run install)",
        (None, _) => "not written",
    };
    Status {
        lines: vec![format!("{}: plugin {state}", dir.display())],
        ok: current,
    }
}

/// What `status` says about T3 Code's `userdata/settings.json`: whether
/// each Claude instance loads the plugin directory `dir`, or that none
/// names it. Text that is not JSON reads as no instance.
pub fn settings_status(settings: &FileState, dir: &str) -> Status {
    let doc = settings
        .text
        .as_deref()
        .and_then(|t| serde_json::from_str::<Value>(t).ok())
        .unwrap_or(Value::Null);
    let path = settings.path.display();
    let rows = status(&doc, dir);
    if rows.is_empty() {
        return Status {
            lines: vec![format!("{path}: no Claude instance names the plugin")],
            ok: false,
        };
    }
    let lines = rows
        .iter()
        .map(|(id, on)| {
            let state = if *on {
                "loads the plugin"
            } else {
                "does not load the plugin"
            };
            format!("{path}: Claude instance {id}: {state}")
        })
        .collect();
    Status {
        lines,
        ok: rows.iter().all(|(_, on)| *on),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const D: &str = "/srv/state/agent/.local/share/foremain/t3code-plugin";

    #[test]
    fn args_add_once_and_remove_exactly() {
        assert_eq!(add_arg("", D), format!("--plugin-dir {D}"));
        let a = add_arg("--chrome  --verbose", D);
        assert_eq!(a, format!("--chrome  --verbose --plugin-dir {D}"));
        assert_eq!(add_arg(&a, D), a);
        assert_eq!(remove_arg(&a, D), "--chrome  --verbose");
        let lead = format!("--plugin-dir {D} --chrome");
        assert_eq!(remove_arg(&lead, D), "--chrome");
        // Another plugin directory is the person's and stays.
        let other = format!("--plugin-dir /opt/other --plugin-dir {D}");
        assert_eq!(remove_arg(&other, D), "--plugin-dir /opt/other");
        assert!(!carries("--plugin-dir /opt/other", D));
        // A longer path that starts with ours is not ours.
        assert!(!carries(&format!("--plugin-dir {D}-x"), D));
    }

    #[test]
    fn install_adds_the_default_instance_and_uninstall_restores_the_file() {
        for before in [json!(null), json!({}), json!({"theme": "dark"})] {
            let after = install(&before, D).unwrap();
            assert_eq!(
                after["providerInstances"]["claudeAgent"]["config"]["launchArgs"],
                format!("--plugin-dir {D}")
            );
            let back = uninstall(&after, D);
            let want = if before.is_null() {
                json!({})
            } else {
                before.clone()
            };
            assert_eq!(back, want);
        }
    }

    #[test]
    fn install_reaches_every_claude_instance_and_leaves_others() {
        let before = json!({"providerInstances": {
            "claudeAgent": {"driver": "claudeAgent", "config": {"homePath": "~/.claude-b", "launchArgs": "--chrome"}},
            "claude_work": {"driver": "claudeAgent", "enabled": false},
            "codex": {"driver": "codex", "config": {"launchArgs": "-c x=1"}}
        }});
        let after = install(&before, D).unwrap();
        assert_eq!(
            after["providerInstances"]["claudeAgent"]["config"]["launchArgs"],
            format!("--chrome --plugin-dir {D}")
        );
        assert_eq!(
            after["providerInstances"]["claude_work"]["config"]["launchArgs"],
            format!("--plugin-dir {D}")
        );
        assert_eq!(
            after["providerInstances"]["codex"],
            before["providerInstances"]["codex"]
        );
        assert_eq!(
            status(&after, D),
            vec![
                ("claudeAgent".to_owned(), true),
                ("claude_work".to_owned(), true)
            ]
        );
        assert_eq!(uninstall(&after, D), before);
        assert_eq!(install(&after, D).unwrap(), after);
    }

    #[test]
    fn uninstall_keeps_a_default_instance_the_person_wrote() {
        let before = json!({"providerInstances": {"claudeAgent": {"driver": "claudeAgent"}}});
        assert_eq!(uninstall(&before, D), before);
    }

    #[test]
    fn refuses_what_it_cannot_write() {
        assert!(install(&json!({}), "/a b").is_err());
        assert!(install(&json!([]), D).is_err());
        let bad = json!({"providerInstances": {"c": {"driver": "claudeAgent", "config": {"launchArgs": 3}}}});
        assert!(install(&bad, D).is_err());
    }

    #[test]
    fn host_from_env_reads_what_t3_code_sets() {
        fn env(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| (*v).to_owned())
            }
        }
        assert_eq!(
            host_from_env(env(&[("T3CODE_THREAD_ID", "mcp:ab12")])),
            Some(("t3code", Some("mcp:ab12".to_owned())))
        );
        assert_eq!(
            host_from_env(env(&[("CODEX_INTERNAL_ORIGINATOR_OVERRIDE", "T3 Code")])),
            Some(("t3code", None))
        );
        assert_eq!(
            host_from_env(env(&[("CODEX_INTERNAL_ORIGINATOR_OVERRIDE", "other")])),
            None
        );
        // T3CODE_HOME is the person's own setting, not a sign of a T3 Code session.
        assert_eq!(host_from_env(env(&[("T3CODE_HOME", "/x")])), None);
    }

    #[test]
    fn manifest_is_marked_and_names_the_shipped_hooks() {
        let m = manifest("1.2.3");
        assert!(is_ours(&m));
        assert!(!is_ours(
            r#"{"name":"foremain","description":"the repo plugin"}"#
        ));
        let v: Value = serde_json::from_str(&m).unwrap();
        assert_eq!(v["hooks"], "./hooks/hooks.json");
        let hooks: Value = serde_json::from_str(HOOKS_JSON).unwrap();
        assert!(hooks["hooks"]["PreToolUse"].is_array());
        let mcp: Value = serde_json::from_str(MCP_JSON).unwrap();
        assert_eq!(
            mcp["mcpServers"]["foremain-bus"]["args"],
            json!(["bus", "mcp"])
        );
    }

    const SETTINGS: &str = "/h/.t3/userdata/settings.json";

    fn file(path: &str, text: Option<&str>) -> FileState {
        FileState {
            path: path.into(),
            text: text.map(str::to_owned),
        }
    }

    fn plugin(manifest: Option<&str>, hooks: Option<&str>, mcp: Option<&str>) -> [FileState; 3] {
        [
            file(&format!("{D}/{MANIFEST_FILE}"), manifest),
            file(&format!("{D}/{HOOKS_FILE}"), hooks),
            file(&format!("{D}/{MCP_FILE}"), mcp),
        ]
    }

    fn changes(files: &[FileState; 3], install: bool) -> Result<Vec<FileChange>, String> {
        let [m, h, c] = files;
        plugin_changes(Path::new(D), m, h, c, install, "1.2.3")
    }

    fn afters(ch: &[FileChange]) -> Vec<Option<&str>> {
        ch.iter().map(|c| c.after.as_deref()).collect()
    }

    #[test]
    fn plugin_install_writes_three_files_into_an_absent_directory() {
        let ch = changes(&plugin(None, None, None), true).unwrap();
        let paths: Vec<String> = ch.iter().map(|c| c.path.display().to_string()).collect();
        assert_eq!(
            paths,
            vec![
                format!("{D}/.claude-plugin/plugin.json"),
                format!("{D}/hooks/hooks.json"),
                format!("{D}/.mcp.json"),
            ]
        );
        let m = manifest("1.2.3");
        assert_eq!(
            afters(&ch),
            vec![Some(m.as_str()), Some(HOOKS_JSON), Some(MCP_JSON)]
        );
        assert!(ch.iter().all(|c| c.before.is_none() && c.changed()));
    }

    #[test]
    fn plugin_reinstall_changes_nothing_and_an_older_build_changes_only_the_manifest() {
        let m = manifest("1.2.3");
        let current = plugin(Some(&m), Some(HOOKS_JSON), Some(MCP_JSON));
        let ch = changes(&current, true).unwrap();
        assert!(ch.iter().all(|c| !c.changed()));
        let old = manifest("1.0.0");
        let older = plugin(Some(&old), Some(HOOKS_JSON), Some(MCP_JSON));
        let changed: Vec<bool> = changes(&older, true)
            .unwrap()
            .iter()
            .map(FileChange::changed)
            .collect();
        assert_eq!(changed, vec![true, false, false]);
    }

    #[test]
    fn plugin_uninstall_removes_the_files_and_leaves_an_absent_directory_alone() {
        let m = manifest("1.0.0");
        let ch = changes(&plugin(Some(&m), Some(HOOKS_JSON), None), false).unwrap();
        assert_eq!(afters(&ch), vec![None, None, None]);
        let changed: Vec<bool> = ch.iter().map(FileChange::changed).collect();
        assert_eq!(changed, vec![true, true, false]);
        let ch = changes(&plugin(None, None, None), false).unwrap();
        assert!(ch.iter().all(|c| !c.changed()));
    }

    #[test]
    fn plugin_refuses_a_directory_foremain_did_not_write() {
        let want = format!(
            "{D} holds files foremAIn did not write (no `written by foremain adapter install t3code` in .claude-plugin/plugin.json)"
        );
        let foreign = r#"{"name":"foremain","description":"the repo plugin"}"#;
        for files in [
            plugin(Some(foreign), None, None),
            plugin(Some(""), None, None),
            plugin(None, Some(HOOKS_JSON), None),
            plugin(None, None, Some(MCP_JSON)),
        ] {
            for install in [true, false] {
                assert_eq!(changes(&files, install).unwrap_err(), want);
            }
        }
    }

    fn settings(text: Option<&str>) -> FileState {
        file(SETTINGS, text)
    }

    fn installed_default() -> String {
        files::pretty_json(&json!({"providerInstances": {"claudeAgent": {
            "driver": "claudeAgent",
            "config": {"launchArgs": format!("--plugin-dir {D}")}
        }}}))
    }

    #[test]
    fn settings_install_into_absent_blank_or_empty_adds_the_default_instance() {
        let want = installed_default();
        for before in [None, Some(""), Some("{}")] {
            let c = settings_change(&settings(before), D, true).unwrap();
            assert_eq!(c.path, Path::new(SETTINGS));
            assert_eq!(c.before.as_deref(), before);
            assert_eq!(c.after.as_deref(), Some(want.as_str()));
        }
    }

    #[test]
    fn settings_install_keeps_foreign_entries_and_uninstall_restores_them() {
        let before = r#"{"theme":"dark","providerInstances":{"codex":{"driver":"codex"}}}"#;
        let c = settings_change(&settings(Some(before)), D, true).unwrap();
        let after = c.after.unwrap();
        let doc: Value = serde_json::from_str(&after).unwrap();
        assert_eq!(doc["theme"], "dark");
        assert_eq!(
            doc["providerInstances"]["codex"],
            json!({"driver": "codex"})
        );
        let back = settings_change(&settings(Some(&after)), D, false).unwrap();
        let want: Value = serde_json::from_str(before).unwrap();
        assert_eq!(back.after, Some(files::pretty_json(&want)));
    }

    #[test]
    fn settings_uninstall_removes_the_file_install_made_and_leaves_an_absent_one() {
        let c = settings_change(&settings(Some(&installed_default())), D, false).unwrap();
        assert_eq!(c.after, None);
        assert!(c.changed());
        let c = settings_change(&settings(None), D, false).unwrap();
        assert_eq!((c.before, c.after), (None, None));
        let c = settings_change(&settings(Some("{}")), D, false).unwrap();
        assert_eq!(c.after.as_deref(), Some("{}"));
    }

    #[test]
    fn settings_reinstall_keeps_the_persons_formatting() {
        let compact = serde_json::from_str::<Value>(&installed_default())
            .unwrap()
            .to_string();
        let c = settings_change(&settings(Some(&compact)), D, true).unwrap();
        assert_eq!(c.after.as_deref(), Some(compact.as_str()));
        assert!(!c.changed());
    }

    #[test]
    fn settings_change_refuses_what_it_cannot_parse_or_write() {
        for install in [true, false] {
            let e = settings_change(&settings(Some("{ not json")), D, install).unwrap_err();
            assert!(
                e.starts_with(&format!("{SETTINGS} is not valid JSON: ")),
                "{e}"
            );
        }
        let e = settings_change(&settings(Some("[]")), D, true).unwrap_err();
        assert_eq!(
            e,
            format!("{SETTINGS}: T3 Code's settings are not a JSON object")
        );
        let bad =
            r#"{"providerInstances":{"c":{"driver":"claudeAgent","config":{"launchArgs":3}}}}"#;
        let e = settings_change(&settings(Some(bad)), D, true).unwrap_err();
        assert_eq!(
            e,
            format!("{SETTINGS}: providerInstances.c.config.launchArgs is not a string")
        );
    }

    #[test]
    fn plugin_status_lines_for_current_out_of_date_and_not_written() {
        let m = manifest("1.2.3");
        let old = manifest("1.0.0");
        let cases = [
            (
                plugin(Some(&m), Some(HOOKS_JSON), Some(MCP_JSON)),
                "current",
                true,
            ),
            (
                plugin(Some(&old), Some(HOOKS_JSON), Some(MCP_JSON)),
                "out of date (re-run install)",
                false,
            ),
            (
                plugin(Some(&m), None, Some(MCP_JSON)),
                "out of date (re-run install)",
                false,
            ),
            (
                plugin(None, Some(HOOKS_JSON), Some(MCP_JSON)),
                "not written",
                false,
            ),
        ];
        for (files, state, ok) in cases {
            let [mf, hf, cf] = &files;
            assert_eq!(
                plugin_status(Path::new(D), mf, hf, cf, "1.2.3"),
                Status {
                    lines: vec![format!("{D}: plugin {state}")],
                    ok
                }
            );
        }
    }

    #[test]
    fn settings_status_lines_for_each_claude_instance_or_none() {
        let none = Status {
            lines: vec![format!("{SETTINGS}: no Claude instance names the plugin")],
            ok: false,
        };
        let codex_only = r#"{"providerInstances":{"codex":{"driver":"codex"}}}"#;
        for text in [None, Some(""), Some("{"), Some("{}"), Some(codex_only)] {
            assert_eq!(settings_status(&settings(text), D), none);
        }
        let s = settings_status(&settings(Some(&installed_default())), D);
        assert_eq!(
            s,
            Status {
                lines: vec![format!(
                    "{SETTINGS}: Claude instance claudeAgent: loads the plugin"
                )],
                ok: true
            }
        );
        let mut mixed = install(
            &json!({"providerInstances": {"claudeAgent": {"driver": "claudeAgent"}}}),
            D,
        )
        .unwrap();
        mixed["providerInstances"]["claude_work"] = json!({"driver": "claudeAgent"});
        let s = settings_status(&settings(Some(&mixed.to_string())), D);
        assert_eq!(
            s,
            Status {
                lines: vec![
                    format!("{SETTINGS}: Claude instance claudeAgent: loads the plugin"),
                    format!("{SETTINGS}: Claude instance claude_work: does not load the plugin"),
                ],
                ok: false
            }
        );
    }
}
