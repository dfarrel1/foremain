//! `foremain adapter`: Which harnesses are wired here, for `foremain doctor`.

use foremain_adapters::files::parse_json_or_empty;

use super::*;

/// Whether a hooks document at `path` has at least one of foremAIn's events
/// wired, read with the same parser and event list `adapter status` uses.
pub(super) fn hooks_wired(
    path: &Path,
    wired: fn(&Value) -> (Vec<&'static str>, Vec<&'static str>),
) -> bool {
    read_opt(path)
        .ok()
        .flatten()
        .and_then(|t| parse_json_or_empty(path, &t).ok())
        .is_some_and(|d| !wired(&d).0.is_empty())
}

/// Whether a Claude Code `settings.json` enables the foremain plugin.
pub(super) fn claude_plugin_enabled(path: &Path) -> bool {
    read_opt(path)
        .ok()
        .flatten()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|d| d.get("enabledPlugins").cloned())
        .and_then(|p| p.as_object().cloned())
        .is_some_and(|m| {
            m.iter()
                .any(|(k, v)| k.split('@').next() == Some("foremain") && v == &Value::Bool(true))
        })
}

/// The harnesses wired to foremAIn at user level, or in the repository at
/// `root`: any of foremAIn's hooks present in the files `adapter status`
/// reads, the pi extension, the Hermes profile's managed entries, or the
/// Claude Code plugin enabled. For `foremain doctor`.
pub(crate) fn wired_harnesses(root: Option<&Path>) -> Vec<&'static str> {
    use foremain_adapters::{antigravity, codex, gemini, hermes, pi};
    let var_os = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty());
    let var = |k: &str| var_os(k).and_then(|v| v.into_string().ok());
    let home = var_os("HOME").map(PathBuf::from);
    let mut out = Vec::new();
    let claude_dir = Harness::ClaudeCode
        .config_dir(&var)
        .or_else(|| home.as_ref().map(|h| h.join(".claude")));
    let mut claude = claude_dir
        .map(|d| d.join("settings.json"))
        .into_iter()
        .collect::<Vec<_>>();
    if let Some(r) = root {
        claude.push(r.join(".claude/settings.json"));
    }
    if claude.iter().any(|p| claude_plugin_enabled(p)) {
        out.push("claude-code");
    }
    let codex_home = var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| home.as_ref().map(|h| h.join(".codex")));
    let mut codex_files: Vec<PathBuf> = codex_home
        .map(|d| d.join(codex::USER_HOOKS_FILE))
        .into_iter()
        .collect();
    codex_files.extend(root.map(|r| r.join(codex::PROJECT_HOOKS_FILE)));
    if codex_files
        .iter()
        .any(|p| hooks_wired(p, codex::wired_events))
    {
        out.push("codex");
    }
    let mut gemini_files: Vec<PathBuf> =
        home.iter().map(|h| h.join(gemini::SETTINGS_FILE)).collect();
    gemini_files.extend(root.map(|r| r.join(gemini::SETTINGS_FILE)));
    if gemini_files
        .iter()
        .any(|p| hooks_wired(p, gemini::wired_events))
    {
        out.push("gemini");
    }
    let mut agy_files: Vec<PathBuf> = home
        .iter()
        .map(|h| h.join(antigravity::USER_HOOKS_FILE))
        .collect();
    agy_files.extend(root.map(|r| r.join(antigravity::PROJECT_HOOKS_FILE)));
    if agy_files
        .iter()
        .any(|p| hooks_wired(p, antigravity::wired_events))
    {
        out.push("antigravity");
    }
    let pi_dir = var(pi::AGENT_DIR.var)
        .map(PathBuf::from)
        .or_else(|| var("HOME").map(|h| Path::new(&h).join(pi::AGENT_DIR.under_home)));
    if pi_dir.is_some_and(|d| {
        read_opt(&d.join(pi::EXTENSIONS_DIR).join(pi::EXTENSION_FILE))
            .ok()
            .flatten()
            .is_some_and(|t| pi::is_ours(&t))
    }) {
        out.push("pi");
    }
    let profile = hermes::profile_dir(var("HERMES_HOME").as_deref(), var("HOME").as_deref());
    if profile.is_some_and(|p| {
        read_opt(&Path::new(&p).join("config.yaml"))
            .ok()
            .flatten()
            .is_some_and(|t| t.contains(hermes::TAG))
    }) {
        out.push("hermes");
    }
    out
}
