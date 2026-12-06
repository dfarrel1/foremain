//! T3 Code as a harness host (design 5.3): the payloads T3 Code's Claude
//! and Codex threads sent foremAIn's hooks, recorded with T3 Code 0.1.14
//! (`crates/foremain-adapters/tests/fixtures/*/*-t3code-0.1.14/`), are
//! refused by the guard; and `foremain adapter install|status|uninstall
//! t3code` writes, reports and removes exactly its plugin directory and
//! launch argument.

mod hook_fixture;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use hook_fixture::{BIN, Env, Fixture};
use serde_json::{Value, json};

fn recorded(harness: &str, version: &str, file: &str) -> Value {
    let p = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../foremain-adapters/tests/fixtures")
        .join(harness)
        .join(version)
        .join(file);
    serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap()
}

#[test]
fn recorded_t3_code_payloads_are_refused_in_any_permission_mode() {
    for (harness, version, from_plugin) in [
        ("claude-code", "2.1.337-t3code-0.1.14", true),
        ("codex", "0.172.0-t3code-0.1.14", false),
    ] {
        let f = Fixture::for_harness(harness);
        let mut input = recorded(harness, version, "pre_tool_use_bash.json");
        input["cwd"] = json!(f.plain);
        let env = Env {
            from_plugin,
            ..Env::default()
        };
        let o = f.hook("tool.before", &f.plain, &input, &env);
        let err = String::from_utf8_lossy(&o.stderr);
        assert_eq!(o.status.code(), Some(2), "{harness}: {err}");
        assert!(
            err.contains("Refused: git reset --hard"),
            "{harness}: {err}"
        );
        hook_fixture::assert_fix_instructions(&err);
    }
    // T3 Code's Full access maps to Claude Code's bypassPermissions; the
    // recorded payload carries it and the guard still refused above.
    let v = recorded(
        "claude-code",
        "2.1.337-t3code-0.1.14",
        "pre_tool_use_bash.json",
    );
    assert_eq!(v["permission_mode"], "bypassPermissions");
}

struct Homes {
    _tmp: tempfile::TempDir,
    home: PathBuf,
    data: PathBuf,
    state: PathBuf,
    t3: PathBuf,
}

impl Homes {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let h = Homes {
            home: root.join("home"),
            data: root.join("data"),
            state: root.join("state"),
            t3: root.join("t3"),
            _tmp: tmp,
        };
        std::fs::create_dir_all(&h.home).unwrap();
        h
    }

    fn plugin(&self) -> PathBuf {
        self.data.join("foremain/t3code-plugin")
    }

    fn settings(&self) -> PathBuf {
        self.t3.join("userdata/settings.json")
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(BIN)
            .arg("adapter")
            .args(args)
            .current_dir(&self.home)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", &self.home)
            .env("XDG_DATA_HOME", &self.data)
            .env("XDG_STATE_HOME", &self.state)
            .env("XDG_CONFIG_HOME", self.home.join(".config"))
            .env("T3CODE_HOME", &self.t3)
            .output()
            .unwrap()
    }

    fn settings_json(&self) -> Value {
        serde_json::from_str(&std::fs::read_to_string(self.settings()).unwrap()).unwrap()
    }
}

fn ok(o: &Output) -> String {
    let out = format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    assert_eq!(o.status.code(), Some(0), "{out}");
    out
}

#[test]
fn install_status_uninstall_round_trip() {
    let h = Homes::new();
    let before = json!({
        "theme": "dark",
        "providerInstances": {
            "claude_b": {"driver": "claudeAgent", "config": {"homePath": "/x/.claude-b", "launchArgs": "--chrome"}},
            "codex": {"driver": "codex"}
        }
    });
    std::fs::create_dir_all(h.settings().parent().unwrap()).unwrap();
    std::fs::write(h.settings(), before.to_string()).unwrap();

    // A dry run writes nothing.
    let out = ok(&h.run(&["install", "t3code"]));
    assert!(out.contains("dry run"), "{out}");
    assert!(!h.plugin().exists());
    assert_eq!(h.settings_json(), before);
    assert_eq!(h.run(&["status", "t3code"]).status.code(), Some(1));

    ok(&h.run(&["install", "t3code", "--apply"]));
    let dir = h.plugin().display().to_string();
    let shipped = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../adapters/claude-code/plugin/hooks/hooks.json"),
    )
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(h.plugin().join("hooks/hooks.json")).unwrap(),
        shipped
    );
    let manifest: Value = serde_json::from_str(
        &std::fs::read_to_string(h.plugin().join(".claude-plugin/plugin.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(manifest["hooks"], "./hooks/hooks.json");
    let mcp: Value =
        serde_json::from_str(&std::fs::read_to_string(h.plugin().join(".mcp.json")).unwrap())
            .unwrap();
    assert_eq!(mcp["mcpServers"]["foremain-bus"]["command"], "foremain");
    assert!(h.plugin().join("skills/track/SKILL.md").is_file());
    let s = h.settings_json();
    assert_eq!(
        s["providerInstances"]["claude_b"]["config"]["launchArgs"],
        format!("--chrome --plugin-dir {dir}")
    );
    assert_eq!(
        s["providerInstances"]["codex"],
        before["providerInstances"]["codex"]
    );
    assert_eq!(s["theme"], "dark");
    let out = ok(&h.run(&["status", "t3code"]));
    assert!(
        out.contains("Claude instance claude_b: loads the plugin"),
        "{out}"
    );

    // A second install changes nothing.
    let out = ok(&h.run(&["install", "t3code", "--apply"]));
    assert!(out.contains("nothing to change"), "{out}");

    ok(&h.run(&["uninstall", "t3code", "--apply"]));
    assert_eq!(h.settings_json(), before);
    assert!(!h.plugin().exists(), "plugin directory left behind");
    assert_eq!(h.run(&["status", "t3code"]).status.code(), Some(1));
}

#[test]
fn install_adds_the_default_claude_instance_and_uninstall_removes_the_file_it_made() {
    let h = Homes::new();
    ok(&h.run(&["install", "t3code", "--apply"]));
    assert_eq!(
        h.settings_json()["providerInstances"]["claudeAgent"]["config"]["launchArgs"],
        format!("--plugin-dir {}", h.plugin().display())
    );
    ok(&h.run(&["uninstall", "t3code", "--apply"]));
    assert!(!h.settings().exists());
}

#[test]
fn a_plugin_directory_foremain_did_not_write_is_refused() {
    let h = Homes::new();
    std::fs::create_dir_all(h.plugin().join(".claude-plugin")).unwrap();
    std::fs::write(
        h.plugin().join(".claude-plugin/plugin.json"),
        r#"{"name":"someone-else"}"#,
    )
    .unwrap();
    let o = h.run(&["install", "t3code", "--apply"]);
    assert_eq!(o.status.code(), Some(1));
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("did not write"), "{err}");
    assert!(err.contains("why:") && err.contains("fix:"), "{err}");
    assert!(!h.settings().exists());
}
