//! Reading one machine's context from its files (design 30.2).
//!
//! Everything comes in through [`Inputs`], so a test points it at a
//! temporary home. Values are read for their names and hashes only: a hook
//! command, an MCP server's settings or an environment value never leaves
//! this module except as part of a hash.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use foremain_core::memory::claude_project_slug;
use foremain_core::peripheral::{
    FileSig, Fingerprint, HarnessContext, HookEvent, MemorySig, Plugin, ProjectContext,
    SCHEMA_VERSION, SessionCwd, Skill, short_hash,
};
use foremain_sys::fsx::mtime;
use serde_json::Value;

/// `<program> --version`, first line.
pub type VersionFn = Box<dyn Fn(&str) -> Option<String>>;
/// The process exists.
pub type AliveFn = Box<dyn Fn(i64) -> bool>;

/// What a fingerprint is read from.
pub struct Inputs {
    /// Home directory.
    pub home: PathBuf,
    /// This machine's name.
    pub machine: String,
    /// When, RFC 3339 UTC.
    pub taken_at: String,
    /// Claude Code config directories and their account names.
    pub claude_dirs: Vec<(String, PathBuf)>,
    /// Codex's home.
    pub codex_dir: PathBuf,
    /// Gemini CLI's user directory.
    pub gemini_dir: PathBuf,
    /// pi's agent directory.
    pub pi_dir: PathBuf,
    /// Hermes's profile directory.
    pub hermes_dir: PathBuf,
    /// foremAIn's session registry.
    pub registry: PathBuf,
    /// Folders to read besides the sessions' own.
    pub extra_cwds: Vec<PathBuf>,
    /// `<program> --version`, first line.
    pub version: VersionFn,
    /// The process exists.
    pub alive: AliveFn,
    /// CPU, memory and disk, read by the caller (30.8).
    pub resources: Option<foremain_core::peripheral_resources::Resources>,
}

impl std::fmt::Debug for Inputs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Inputs")
            .field("home", &self.home)
            .field("machine", &self.machine)
            .finish_non_exhaustive()
    }
}

/// Instruction file names each harness loads in a project folder, from its
/// adapter's spec; `AGENTS.md` for a harness with no adapter.
fn project_files(harness: &str) -> &'static [&'static str] {
    foremain_adapters::Harness::parse(harness).map_or(&["AGENTS.md"], |h| {
        foremain_adapters::spec(h).project_instructions
    })
}

/// Take the fingerprint.
pub fn fingerprint(i: &Inputs) -> Fingerprint {
    let mut harnesses = Vec::new();
    let claude_version = (i.version)("claude");
    for (account, dir) in &i.claude_dirs {
        let mut h = claude(i, account, dir);
        h.version.clone_from(&claude_version);
        harnesses.push(h);
    }
    harnesses.push(codex(i));
    harnesses.push(gemini(i));
    harnesses.push(pi(i));
    harnesses.push(hermes(i));

    let sessions = sessions(i);
    let mut wanted: BTreeSet<(String, Option<String>, PathBuf)> = BTreeSet::new();
    for s in &sessions {
        wanted.insert((s.0.harness.clone(), s.0.account.clone(), s.1.clone()));
    }
    for c in &i.extra_cwds {
        for (account, _) in &i.claude_dirs {
            wanted.insert(("claude-code".into(), Some(account.clone()), c.clone()));
        }
    }
    let projects = wanted
        .into_iter()
        .map(|(harness, account, cwd)| project(i, &harness, account, &cwd))
        .collect();
    Fingerprint {
        schema: "peripheral-fingerprint".into(),
        schema_version: SCHEMA_VERSION,
        machine: i.machine.clone(),
        taken_at: i.taken_at.clone(),
        foremain_version: foremain_core::VERSION.into(),
        harnesses,
        projects,
        sessions: sessions.into_iter().map(|(s, _)| s).collect(),
        resources: i.resources.clone(),
    }
}

/// `path` with the home directory written `~`.
pub fn tilde(home: &Path, path: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

fn file_sig(home: &Path, p: &Path) -> Option<FileSig> {
    if !p.is_file() {
        return None;
    }
    let bytes = fs::read(p).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    Some(FileSig::of(&tilde(home, p), &text, mtime(p)))
}

fn read_json(p: &Path) -> Option<Value> {
    serde_json::from_str(&fs::read_to_string(p).ok()?).ok()
}

fn str_at<'a>(v: &'a Value, path: &[&str]) -> Option<&'a str> {
    let mut cur = v;
    for k in path {
        cur = cur.get(k)?;
    }
    cur.as_str()
}

fn keys(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_object)
        .map_or_default(|m| m.keys().cloned().collect())
}

/// A front-matter key of a Markdown file.
fn front_key(text: &str, key: &str) -> Option<String> {
    let body = text.strip_prefix("---\n")?;
    let fm = &body[..body.find("\n---")?];
    fm.lines().find_map(|l| {
        l.strip_prefix(key)?
            .strip_prefix(':')
            .map(|v| v.trim().trim_matches('"').trim_matches('\'').to_owned())
            .filter(|v| !v.is_empty())
    })
}

/// Skills under `dir`: each `<name>/SKILL.md`, and one level deeper for
/// harnesses that group skills in categories.
fn skills_in(dir: &Path, source: &str, default_version: Option<&str>, out: &mut Vec<Skill>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        if !p.is_dir() {
            continue;
        }
        let md = p.join("SKILL.md");
        if let Ok(text) = fs::read_to_string(&md) {
            out.push(Skill {
                name: p
                    .file_name()
                    .map_or_default(|n| n.to_string_lossy().into_owned()),
                source: source.into(),
                version: front_key(&text, "version").or_else(|| default_version.map(Into::into)),
                sha: short_hash(text.as_bytes()),
            });
        } else if source == "user" {
            skills_in(&p, "user", default_version, out);
        }
    }
}

/// Hook handlers from a `hooks` object in the Claude Code, Codex and
/// Gemini shape: `{event: [{matcher, hooks: [{type, command}]}]}`.
fn add_hooks(
    hooks: Option<&Value>,
    source: &str,
    acc: &mut BTreeMap<String, (u32, Vec<String>, String)>,
) {
    let Some(m) = hooks.and_then(Value::as_object) else {
        return;
    };
    for (event, groups) in m {
        let mut n = 0u32;
        let mut cmds = String::new();
        for g in groups.as_array().into_iter().flatten() {
            for h in g
                .get("hooks")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                n += 1;
                cmds.push_str(g.get("matcher").and_then(Value::as_str).unwrap_or(""));
                cmds.push('\t');
                cmds.push_str(h.get("command").and_then(Value::as_str).unwrap_or(""));
                cmds.push('\n');
            }
        }
        if n == 0 {
            continue;
        }
        let e = acc.entry(event.clone()).or_default();
        e.0 += n;
        e.1.push(source.into());
        e.2.push_str(&cmds);
    }
}

fn finish_hooks(acc: BTreeMap<String, (u32, Vec<String>, String)>) -> BTreeMap<String, HookEvent> {
    acc.into_iter()
        .map(|(k, (handlers, sources, cmds))| {
            (
                k,
                HookEvent {
                    handlers,
                    sources,
                    sha: short_hash(cmds.as_bytes()),
                },
            )
        })
        .collect()
}

fn claude(i: &Inputs, account: &str, dir: &Path) -> HarnessContext {
    let settings = read_json(&dir.join("settings.json")).unwrap_or(Value::Null);
    let installed = read_json(&dir.join("plugins/installed_plugins.json")).unwrap_or(Value::Null);
    let enabled: BTreeMap<String, bool> = settings
        .get("enabledPlugins")
        .and_then(Value::as_object)
        .map_or_default(|m| {
            m.iter()
                .map(|(k, v)| (k.clone(), v.as_bool().unwrap_or(false)))
                .collect()
        });
    let inst = installed.get("plugins").and_then(Value::as_object);
    let mut ids: BTreeSet<String> = enabled.keys().cloned().collect();
    if let Some(m) = inst {
        ids.extend(m.keys().cloned());
    }
    let mut plugins = Vec::new();
    let mut skills = Vec::new();
    let mut hooks = BTreeMap::new();
    add_hooks(settings.get("hooks"), "settings", &mut hooks);
    let mut mcp: BTreeSet<String> = BTreeSet::new();
    for id in ids {
        let rec = inst
            .and_then(|m| m.get(&id))
            .and_then(Value::as_array)
            .and_then(|a| a.first());
        let version = rec.and_then(|r| str_at(r, &["version"])).map(str::to_owned);
        let on = enabled.get(&id).copied().unwrap_or(false);
        if on && let Some(path) = rec.and_then(|r| str_at(r, &["installPath"])) {
            let root = Path::new(path);
            let source = format!("plugin:{id}");
            skills_in(
                &root.join("skills"),
                &source,
                version.as_deref(),
                &mut skills,
            );
            if let Some(h) = read_json(&root.join("hooks/hooks.json")) {
                add_hooks(h.get("hooks"), &source, &mut hooks);
            }
            if let Some(m) = read_json(&root.join(".mcp.json")) {
                let servers = m.get("mcpServers").unwrap_or(&m);
                for k in keys(Some(servers)) {
                    mcp.insert(format!("{id}/{k}"));
                }
            }
        }
        plugins.push(Plugin {
            id,
            enabled: on,
            version,
            commit: rec
                .and_then(|r| str_at(r, &["gitCommitSha"]))
                .map(|s| s.chars().take(12).collect()),
        });
    }
    skills_in(&dir.join("skills"), "user", None, &mut skills);
    let mut markets: BTreeSet<String> =
        keys(read_json(&dir.join("plugins/known_marketplaces.json")).as_ref())
            .into_iter()
            .collect();
    markets.extend(keys(settings.get("extraKnownMarketplaces")));
    // `~/.claude` keeps its account file beside it; any other config
    // directory keeps it inside.
    let account_file = if dir == i.home.join(".claude") {
        i.home.join(".claude.json")
    } else {
        dir.join(".claude.json")
    };
    mcp.extend(keys(
        read_json(&account_file)
            .as_ref()
            .and_then(|v| v.get("mcpServers")),
    ));
    HarnessContext {
        harness: "claude-code".into(),
        account: Some(account.into()),
        config_dir: tilde(&i.home, dir),
        present: dir.is_dir(),
        version: None,
        model: str_at(&settings, &["model"]).map(Into::into),
        effort: str_at(&settings, &["effortLevel"]).map(Into::into),
        instructions: file_sig(&i.home, &dir.join("CLAUDE.md"))
            .into_iter()
            .collect(),
        plugins,
        marketplaces: markets.into_iter().collect(),
        skills,
        hooks: finish_hooks(hooks),
        mcp_servers: mcp.into_iter().collect(),
    }
}

/// `key = "value"` at the top of a TOML file (before the first table).
fn toml_top(text: &str, key: &str) -> Option<String> {
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            return None;
        }
        if let Some(rest) = t.strip_prefix(key)
            && let Some(v) = rest.trim_start().strip_prefix('=')
        {
            return Some(v.trim().trim_matches('"').to_owned());
        }
    }
    None
}

/// `[<prefix>.<name>]` table names of a TOML file.
fn toml_tables(text: &str, prefix: &str) -> Vec<String> {
    let mut out = BTreeSet::new();
    for line in text.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix('[').and_then(|r| r.strip_suffix(']'))
            && let Some(name) = rest.strip_prefix(prefix).and_then(|r| r.strip_prefix('.'))
        {
            let name = name.split('.').next().unwrap_or(name).trim_matches('"');
            out.insert(name.to_owned());
        }
    }
    out.into_iter().collect()
}

fn agents_skills(i: &Inputs, out: &mut Vec<Skill>) {
    skills_in(&i.home.join(".agents/skills"), "user", None, out);
}

fn codex(i: &Inputs) -> HarnessContext {
    let dir = &i.codex_dir;
    let cfg = fs::read_to_string(dir.join("config.toml")).unwrap_or_default();
    let mut skills = Vec::new();
    skills_in(&dir.join("skills"), "user", None, &mut skills);
    agents_skills(i, &mut skills);
    let mut hooks = BTreeMap::new();
    if let Some(h) = read_json(&dir.join("hooks.json")) {
        add_hooks(h.get("hooks"), "settings", &mut hooks);
    }
    HarnessContext {
        harness: "codex".into(),
        config_dir: tilde(&i.home, dir),
        present: dir.is_dir(),
        version: (i.version)("codex"),
        model: toml_top(&cfg, "model"),
        effort: toml_top(&cfg, "model_reasoning_effort"),
        instructions: file_sig(&i.home, &dir.join("AGENTS.md"))
            .into_iter()
            .collect(),
        plugins: toml_tables(&cfg, "plugins")
            .into_iter()
            .map(|id| Plugin {
                id,
                enabled: true,
                version: None,
                commit: None,
            })
            .collect(),
        skills,
        hooks: finish_hooks(hooks),
        mcp_servers: toml_tables(&cfg, "mcp_servers"),
        ..HarnessContext::default()
    }
}

fn gemini(i: &Inputs) -> HarnessContext {
    let dir = &i.gemini_dir;
    let settings = read_json(&dir.join("settings.json")).unwrap_or(Value::Null);
    let mut plugins = Vec::new();
    if let Ok(rd) = fs::read_dir(dir.join("extensions")) {
        let mut v: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        v.sort();
        for p in v {
            if let Some(m) = read_json(&p.join("gemini-extension.json")) {
                plugins.push(Plugin {
                    id: str_at(&m, &["name"]).unwrap_or_default().to_owned(),
                    enabled: true,
                    version: str_at(&m, &["version"]).map(Into::into),
                    commit: None,
                });
            }
        }
    }
    let mut skills = Vec::new();
    agents_skills(i, &mut skills);
    let mut hooks = BTreeMap::new();
    add_hooks(settings.get("hooks"), "settings", &mut hooks);
    HarnessContext {
        harness: "gemini".into(),
        config_dir: tilde(&i.home, dir),
        present: dir.is_dir(),
        version: (i.version)("gemini"),
        model: str_at(&settings, &["model", "name"])
            .or_else(|| str_at(&settings, &["model"]))
            .map(Into::into),
        effort: str_at(&settings, &["model", "thinkingLevel"]).map(Into::into),
        instructions: file_sig(&i.home, &dir.join("GEMINI.md"))
            .into_iter()
            .collect(),
        plugins,
        skills,
        hooks: finish_hooks(hooks),
        mcp_servers: keys(settings.get("mcpServers")),
        ..HarnessContext::default()
    }
}

fn pi(i: &Inputs) -> HarnessContext {
    let dir = &i.pi_dir;
    let settings = read_json(&dir.join("settings.json")).unwrap_or(Value::Null);
    let mut skills = Vec::new();
    skills_in(&dir.join("skills"), "user", None, &mut skills);
    agents_skills(i, &mut skills);
    let plugins = settings
        .get("packages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|p| p.as_str().or_else(|| str_at(p, &["source"])))
        .map(|id| Plugin {
            id: id.to_owned(),
            enabled: true,
            version: None,
            commit: None,
        })
        .collect();
    HarnessContext {
        harness: "pi".into(),
        config_dir: tilde(&i.home, dir),
        present: dir.is_dir(),
        version: (i.version)("pi"),
        model: str_at(&settings, &["defaultModel"]).map(Into::into),
        effort: str_at(&settings, &["defaultThinkingLevel"]).map(Into::into),
        instructions: file_sig(&i.home, &dir.join("AGENTS.md"))
            .into_iter()
            .collect(),
        plugins,
        skills,
        ..HarnessContext::default()
    }
}

fn hermes(i: &Inputs) -> HarnessContext {
    let dir = &i.hermes_dir;
    let cfg: serde_norway::Value = fs::read_to_string(dir.join("config.yaml"))
        .ok()
        .and_then(|t| serde_norway::from_str(&t).ok())
        .unwrap_or(serde_norway::Value::Null);
    let model = cfg
        .get("model")
        .and_then(|m| m.get("default").or(Some(m)))
        .and_then(serde_norway::Value::as_str)
        .map(Into::into);
    let mcp = cfg
        .get("mcp_servers")
        .and_then(serde_norway::Value::as_mapping)
        .map_or_default(|m| {
            m.keys()
                .filter_map(|k| k.as_str().map(str::to_owned))
                .collect()
        });
    let mut skills = Vec::new();
    skills_in(&dir.join("skills"), "user", None, &mut skills);
    HarnessContext {
        harness: "hermes".into(),
        config_dir: tilde(&i.home, dir),
        present: dir.is_dir(),
        version: (i.version)("hermes"),
        model,
        instructions: file_sig(&i.home, &dir.join("SOUL.md"))
            .into_iter()
            .collect(),
        skills,
        mcp_servers: mcp,
        ..HarnessContext::default()
    }
}

/// Sessions from each Claude Code registry and foremAIn's own, with the
/// folder each runs in.
fn sessions(i: &Inputs) -> Vec<(SessionCwd, PathBuf)> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for (account, dir) in &i.claude_dirs {
        let Ok(rd) = fs::read_dir(dir.join("sessions")) else {
            continue;
        };
        let mut files: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .collect();
        files.sort();
        for p in files {
            let Some(v) = read_json(&p) else { continue };
            let (Some(sid), Some(cwd)) = (str_at(&v, &["sessionId"]), str_at(&v, &["cwd"])) else {
                continue;
            };
            if !seen.insert(sid.to_owned()) {
                continue;
            }
            let live = v
                .get("pid")
                .and_then(Value::as_i64)
                .is_some_and(|pid| (i.alive)(pid));
            out.push((
                SessionCwd {
                    harness: "claude-code".into(),
                    session_id: sid.into(),
                    cwd: tilde(&i.home, Path::new(cwd)),
                    account: Some(account.clone()),
                    live,
                },
                PathBuf::from(cwd),
            ));
        }
    }
    if let Ok(rd) = fs::read_dir(&i.registry) {
        let mut files: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .collect();
        files.sort();
        for p in files {
            let Some(v) = read_json(&p) else { continue };
            let (Some(h), Some(sid)) = (str_at(&v, &["harness"]), str_at(&v, &["session_id"]))
            else {
                continue;
            };
            if h == "claude-code" || str_at(&v, &["state"]) == Some("closed") {
                continue;
            }
            let Some(cwd) = str_at(&v, &["worktree"]).or_else(|| str_at(&v, &["repo"])) else {
                continue;
            };
            if !seen.insert(sid.to_owned()) {
                continue;
            }
            out.push((
                SessionCwd {
                    harness: h.into(),
                    session_id: sid.into(),
                    cwd: tilde(&i.home, Path::new(cwd)),
                    account: None,
                    live: true,
                },
                PathBuf::from(cwd),
            ));
        }
    }
    out
}

/// The repository root above `cwd`, and for a linked worktree the main
/// worktree too.
fn repo_roots(cwd: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for d in cwd.ancestors() {
        let git = d.join(".git");
        if git.is_dir() {
            out.push(d.to_path_buf());
            break;
        }
        if git.is_file() {
            out.push(d.to_path_buf());
            // `gitdir: <main>/.git/worktrees/<name>`
            if let Ok(t) = fs::read_to_string(&git)
                && let Some(g) = t.trim().strip_prefix("gitdir:")
                && let Some(main_git) = Path::new(g.trim()).ancestors().nth(2)
                && let Some(main) = main_git.parent()
            {
                out.push(main.to_path_buf());
            }
            break;
        }
    }
    out
}

fn project(i: &Inputs, harness: &str, account: Option<String>, cwd: &Path) -> ProjectContext {
    let mut instructions = Vec::new();
    let user_dir = account
        .as_ref()
        .and_then(|a| i.claude_dirs.iter().find(|(n, _)| n == a))
        .map(|(_, d)| d.clone());
    for d in cwd.ancestors() {
        for name in project_files(harness) {
            let p = d.join(name);
            // The user-level file is the harness's, not the project's.
            if user_dir.as_ref().is_some_and(|u| p == u.join("CLAUDE.md")) {
                continue;
            }
            if let Some(s) = file_sig(&i.home, &p) {
                instructions.push(s);
            }
        }
    }
    let memory = if harness == "claude-code" {
        user_dir.and_then(|u| {
            let mut cands = vec![cwd.to_path_buf()];
            cands.extend(repo_roots(cwd));
            cands.into_iter().find_map(|c| {
                let dir = u
                    .join("projects")
                    .join(claude_project_slug(&c.to_string_lossy()))
                    .join("memory");
                dir.is_dir().then(|| memory_sig(&i.home, &dir))
            })
        })
    } else {
        None
    };
    ProjectContext {
        cwd: tilde(&i.home, cwd),
        harness: harness.into(),
        account,
        instructions,
        memory,
    }
}

/// The signature of a memory directory.
pub fn memory_sig(home: &Path, dir: &Path) -> MemorySig {
    let index = fs::read_to_string(dir.join("MEMORY.md")).ok();
    let mut entries = BTreeMap::new();
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name == "MEMORY.md" || p.extension().is_none_or(|x| x != "md") || !p.is_file() {
                continue;
            }
            if let Ok(b) = fs::read(&p) {
                entries.insert(name.to_owned(), short_hash(&b));
            }
        }
    }
    MemorySig::of(&tilde(home, dir), index.as_deref(), entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(p: &Path, text: &str) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }

    fn inputs(home: &Path) -> Inputs {
        Inputs {
            home: home.to_path_buf(),
            machine: "host-a".into(),
            taken_at: "2026-12-04T00:00:00Z".into(),
            claude_dirs: vec![
                ("default".into(), home.join(".claude")),
                ("team".into(), home.join(".claude-acct-team")),
            ],
            codex_dir: home.join(".codex"),
            gemini_dir: home.join(".gemini"),
            pi_dir: home.join(".pi/agent"),
            hermes_dir: home.join(".hermes"),
            registry: home.join("state/foremain/sessions"),
            extra_cwds: vec![],
            version: Box::new(|p| (p == "claude").then(|| "2.1.336 (Claude Code)".to_owned())),
            alive: Box::new(|pid| pid == 42),
            resources: None,
        }
    }

    fn sample_home(h: &Path) {
        write(
            &h.join(".claude/CLAUDE.md"),
            "# User\n## Inchworm: answer or effect?\nbody SECRET-BODY\n",
        );
        write(
            &h.join(".claude/settings.json"),
            r#"{"model":"opus","effortLevel":"high",
               "enabledPlugins":{"wf@dots":true,"off@dots":false},
               "extraKnownMarketplaces":{"dots":{}},
               "hooks":{"Stop":[{"hooks":[{"type":"command","command":"tok=SECRET-CMD run"}]}],
                        "PreToolUse":[{"matcher":"Bash","hooks":[{"command":"a"},{"command":"b"}]}]}}"#,
        );
        let plug = h.join(".claude/plugins/cache/dots/wf/0.1.0");
        write(
            &h.join(".claude/plugins/installed_plugins.json"),
            &format!(
                r#"{{"version":2,"plugins":{{"wf@dots":[{{"installPath":"{}","version":"0.1.0","gitCommitSha":"aa9b810562b429838e500849227b723b4bae76f2"}}]}}}}"#,
                plug.display()
            ),
        );
        write(
            &plug.join("skills/bus/SKILL.md"),
            "---\nname: bus\n---\nx\n",
        );
        write(
            &plug.join("hooks/hooks.json"),
            r#"{"hooks":{"SessionEnd":[{"hooks":[{"command":"end"}]}]}}"#,
        );
        write(
            &h.join(".claude/skills/landing/SKILL.md"),
            "---\nname: landing\nversion: 3\n---\n",
        );
        write(
            &h.join(".claude.json"),
            r#"{"mcpServers":{"playwright":{"env":{"TOKEN":"SECRET-ENV"}}}}"#,
        );
        // A repo with a project file and memory; a session in it and one in home.
        write(&h.join("src/repo/.git/HEAD"), "ref: x\n");
        write(&h.join("src/repo/CLAUDE.md"), "# Repo\n");
        let mem = h
            .join(".claude/projects")
            .join(claude_project_slug(&h.join("src/repo").to_string_lossy()))
            .join("memory");
        write(&mem.join("MEMORY.md"), "- [a](a.md)\n");
        write(&mem.join("a.md"), "---\nname: a\n---\n");
        write(&mem.join("b.md"), "---\nname: b\n---\n");
        write(
            &h.join(".claude/sessions/1.json"),
            &format!(
                r#"{{"sessionId":"s-repo","pid":42,"cwd":"{}"}}"#,
                h.join("src/repo").display()
            ),
        );
        write(
            &h.join(".claude/sessions/2.json"),
            &format!(
                r#"{{"sessionId":"s-home","pid":7,"cwd":"{}"}}"#,
                h.display()
            ),
        );
        write(
            &h.join(".codex/config.toml"),
            "model = \"gpt-5\"\nmodel_reasoning_effort = \"high\"\n[mcp_servers.docs]\ncommand = \"x\"\n[mcp_servers.docs.env]\nK = \"SECRET-TOML\"\n",
        );
        write(&h.join(".codex/AGENTS.md"), "# Codex\n");
    }

    #[test]
    fn reads_claude_code_user_level() {
        let t = tempfile::tempdir().unwrap();
        sample_home(t.path());
        let fp = fingerprint(&inputs(t.path()));
        let c = &fp.harnesses[0];
        assert_eq!(c.harness, "claude-code");
        assert_eq!(c.account.as_deref(), Some("default"));
        assert_eq!(c.version.as_deref(), Some("2.1.336 (Claude Code)"));
        assert_eq!(
            (c.model.as_deref(), c.effort.as_deref()),
            (Some("opus"), Some("high"))
        );
        assert_eq!(c.instructions[0].path, "~/.claude/CLAUDE.md");
        assert_eq!(
            c.instructions[0].headings,
            vec!["# User", "## Inchworm: answer or effect?"]
        );
        let ids: Vec<(&str, bool, Option<&str>)> = c
            .plugins
            .iter()
            .map(|p| (p.id.as_str(), p.enabled, p.version.as_deref()))
            .collect();
        assert_eq!(
            ids,
            vec![("off@dots", false, None), ("wf@dots", true, Some("0.1.0"))]
        );
        assert_eq!(c.plugins[1].commit.as_deref(), Some("aa9b810562b4"));
        assert_eq!(c.marketplaces, vec!["dots"]);
        let skills: Vec<(&str, &str, Option<&str>)> = c
            .skills
            .iter()
            .map(|s| (s.name.as_str(), s.source.as_str(), s.version.as_deref()))
            .collect();
        assert_eq!(
            skills,
            vec![
                ("bus", "plugin:wf@dots", Some("0.1.0")),
                ("landing", "user", Some("3"))
            ]
        );
        assert_eq!(c.hooks["PreToolUse"].handlers, 2);
        assert_eq!(c.hooks["SessionEnd"].sources, vec!["plugin:wf@dots"]);
        assert_eq!(c.hooks["Stop"].sources, vec!["settings"]);
        assert_eq!(c.mcp_servers, vec!["playwright"]);
        // The second account directory does not exist.
        assert!(!fp.harnesses[1].present);
    }

    #[test]
    fn no_secret_value_or_body_reaches_the_output() {
        let t = tempfile::tempdir().unwrap();
        sample_home(t.path());
        let text = serde_json::to_string(&fingerprint(&inputs(t.path()))).unwrap();
        for s in ["SECRET-BODY", "SECRET-CMD", "SECRET-ENV", "SECRET-TOML"] {
            assert!(!text.contains(s), "{s} leaked");
        }
    }

    #[test]
    fn projects_follow_session_folders_and_flag_the_bare_one() {
        let t = tempfile::tempdir().unwrap();
        sample_home(t.path());
        let mut fp = fingerprint(&inputs(t.path()));
        // Instructions are read up to the filesystem root, so when the
        // temporary folder lies under a real home, that home's are read too.
        for p in &mut fp.projects {
            p.instructions.retain(|f| f.path.starts_with("~/"));
        }
        let repo = fp.projects.iter().find(|p| p.cwd == "~/src/repo").unwrap();
        assert_eq!(repo.instructions[0].path, "~/src/repo/CLAUDE.md");
        let m = repo.memory.as_ref().unwrap();
        assert_eq!((m.files, m.index_lines, m.truncated), (2, 1, false));
        let bare: Vec<&str> = fp.bare_sessions().iter().map(|s| s.cwd.as_str()).collect();
        assert_eq!(bare, vec!["~"]);
        let live: Vec<(&str, bool)> = fp
            .sessions
            .iter()
            .map(|s| (s.session_id.as_str(), s.live))
            .collect();
        assert_eq!(live, vec![("s-repo", true), ("s-home", false)]);
    }

    #[test]
    fn a_linked_worktree_finds_the_main_repository_memory() {
        let t = tempfile::tempdir().unwrap();
        let h = t.path();
        sample_home(h);
        write(
            &h.join("src/repo-wt/.git"),
            &format!(
                "gitdir: {}\n",
                h.join("src/repo/.git/worktrees/repo-wt").display()
            ),
        );
        let mut i = inputs(h);
        i.extra_cwds = vec![h.join("src/repo-wt")];
        let fp = fingerprint(&i);
        let wt = fp
            .projects
            .iter()
            .find(|p| p.cwd == "~/src/repo-wt" && p.account.as_deref() == Some("default"))
            .unwrap();
        assert_eq!(wt.memory.as_ref().unwrap().files, 2);
    }

    #[test]
    fn reads_codex_without_its_table_values() {
        let t = tempfile::tempdir().unwrap();
        sample_home(t.path());
        let fp = fingerprint(&inputs(t.path()));
        let c = fp.harnesses.iter().find(|h| h.harness == "codex").unwrap();
        assert_eq!(
            (c.model.as_deref(), c.effort.as_deref()),
            (Some("gpt-5"), Some("high"))
        );
        assert_eq!(c.mcp_servers, vec!["docs"]);
        assert_eq!(c.instructions[0].path, "~/.codex/AGENTS.md");
        let absent: Vec<&str> = fp
            .harnesses
            .iter()
            .filter(|h| !h.present)
            .map(|h| h.harness.as_str())
            .collect();
        assert_eq!(absent, vec!["claude-code", "gemini", "pi", "hermes"]);
    }

    #[test]
    fn a_memory_index_past_the_cap_is_truncated() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("m");
        write(&dir.join("MEMORY.md"), &"- x\n".repeat(201));
        let m = memory_sig(t.path(), &dir);
        assert!(m.truncated);
        assert_eq!(m.dir, "~/m");
    }
}
