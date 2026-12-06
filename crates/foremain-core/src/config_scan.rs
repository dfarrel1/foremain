//! `foremain scan` rules (design 15.8): what in an agent harness's
//! configuration, hooks, instruction files and skills is unsafe. Each rule
//! reads one file's text; the command decides which files to read.
//!
//! A line containing `foremain-scan: allow` is skipped by every line rule
//! except the secret rules: a credential is never allowed. The home-path
//! rule also honours `no-personal: allow`, the marker of the same check in
//! `foremain ci no-personal`.
//!
//! The rules are foremAIn's own; the list of things worth checking follows
//! the `AgentShield` rule set in `affaan-m/ECC`.

use regex::Regex;
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::Value;

/// What a file is, which decides the rules that read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    /// JSON, TOML or YAML settings.
    Config,
    /// A shell script.
    Script,
    /// Instruction files, skills and other prose: commands count only inside
    /// fenced code blocks.
    Text,
}

/// The extension of `path`, lower-cased; empty when it has none.
fn ext(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.')
        .map_or_else(String::new, |(_, e)| e.to_ascii_lowercase())
}

/// The kind of the file at `path` with this text.
pub fn kind_of(path: &str, text: &str) -> FileKind {
    match ext(path).as_str() {
        "json" | "jsonc" | "toml" | "yaml" | "yml" => FileKind::Config,
        "sh" | "bash" | "zsh" => FileKind::Script,
        "" if text.starts_with("#!") => FileKind::Script,
        _ => FileKind::Text,
    }
}

/// Whose file it is. A project's files are shared with everyone who clones
/// it, so an absolute home path there is a finding; in a person's own
/// configuration it is normal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Project,
    User,
}

/// A rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Rule {
    /// A credential or private key.
    Secret,
    /// A setting or flag that turns off the harness's permission checks.
    PermissionSkip,
    /// An allow rule that admits every shell command.
    BroadAllow,
    /// A directory grant that reaches a key store.
    KeyStore,
    /// An MCP server started from a package with no pinned version.
    McpUnpinned,
    /// A setting that trusts servers or folders without asking.
    TrustBypass,
    /// A hook command that expands text into the shell unquoted.
    HookInterpolation,
    /// An absolute path into one person's home directory.
    HomePath,
    /// A script bundled in a skill that reaches the network.
    SkillNetwork,
    /// An installed skill whose files match no pin the person recorded.
    SkillUnpinned,
}

/// One finding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct Finding {
    /// The file, as given to the scan.
    pub path: String,
    /// 1-based line; 0 when the finding is about the file as a whole.
    pub line: usize,
    pub rule: Rule,
    /// What was found.
    pub what: String,
    /// Why it matters.
    pub why: String,
    /// What to do.
    pub fix: String,
}

impl std::fmt::Display for Finding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let rule = serde_json::to_value(self.rule)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_default();
        write!(
            f,
            "{}:{}: {rule}: {}\n  why: {}\n  fix: {}",
            self.path, self.line, self.what, self.why, self.fix
        )
    }
}

fn re(p: &str) -> Regex {
    Regex::new(p).expect("scan pattern compiles")
}

struct Patterns {
    secrets: Vec<(Regex, &'static str)>,
    assigned: Regex,
    skip: Regex,
    key_store: Regex,
    home: Regex,
    trust_flag: Regex,
    network: Regex,
}

fn patterns() -> &'static Patterns {
    static P: std::sync::OnceLock<Patterns> = std::sync::OnceLock::new();
    P.get_or_init(|| Patterns {
        secrets: vec![
            (re(r"-----BEGIN [A-Z ]*PRIVATE KEY-----"), "a private key"),
            (re(r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b"), "an AWS access key id"),
            (re(r"\bgh[pousr]_[A-Za-z0-9]{36,}"), "a GitHub token"),
            (re(r"\bgithub_pat_[A-Za-z0-9_]{40,}"), "a GitHub token"),
            (re(r"\bsk-ant-[A-Za-z0-9_-]{20,}"), "an Anthropic API key"),
            (re(r"\bsk-(?:proj-)?[A-Za-z0-9_-]{32,}"), "an OpenAI-style API key"),
            (re(r"\bxox[abprs]-[A-Za-z0-9-]{10,}"), "a Slack token"),
            (re(r"\bAIza[0-9A-Za-z_-]{35}\b"), "a Google API key"),
            (re(r"\bAGE-SECRET-KEY-1[0-9A-Z]{50,}"), "an age secret key"),
        ],
        assigned: re(
            r#"(?i)\b(?:api[_-]?key|secret|token|password|passwd|auth[_-]?token)["']?\s*[:=]\s*["']([A-Za-z0-9/+_.=-]{24,})["']"#,
        ),
        skip: re(
            r"--dangerously-skip-permissions|--dangerously-bypass-approvals-and-sandbox|\bbypassPermissions\b|\bdanger-full-access\b|--yolo\b|\bskipDangerousModePermissionPrompt\b|--approval-mode[= ]yolo",
        ),
        key_store: re(
            r"(?:~|\$HOME|\$\{HOME\}|/home/[^/\s]+|/Users/[^/\s]+)/\.(?:ssh|aws|gnupg|kube|config/age|config/gcloud|password-store)\b",
        ),
        home: re(r"/(?:home|Users)/[A-Za-z0-9._-]+/"),
        trust_flag: re(r"\bcodex\b[^\n]*\s--trust\b"),
        network: re(
            r#"\b(?:curl|wget|ncat|netcat|socat|nc|telnet|ftp|scp|rsync)\b|/dev/(?:tcp|udp)/|\brequests\.(?:get|post|put|patch|delete|head|request|Session)\b|\burllib(?:\.request|2)?\b|\bhttp\.client\b|\bhttpx\b|\baiohttp\b|\bsocket\.(?:socket|create_connection)\b|\bfetch\(|\baxios\b|\bXMLHttpRequest\b|\bnode:https?\b|\brequire\(['"]https?['"]\)|\bInvoke-(?:WebRequest|RestMethod)\b|\bNet::HTTP\b|\bLWP::"#,
        ),
    })
}

/// The marker that exempts a line from the rules other than secrets.
pub const ALLOW: &str = "foremain-scan: allow";

/// Extensions of program files a skill may bundle, beyond shell scripts.
const CODE_EXTS: &[&str] = &[
    "py", "js", "mjs", "cjs", "ts", "rb", "pl", "ps1", "php", "lua",
];

/// Whether `path` is a program bundled in a skill: a file under
/// `skills/<name>/` other than prose, whose kind is a script or whose
/// extension is a program's.
pub fn is_skill_script(path: &str, kind: FileKind) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    let in_skill = parts
        .windows(3)
        .any(|w| w[0] == "skills" && !w[1].is_empty() && !w[2].is_empty());
    in_skill && (kind == FileKind::Script || CODE_EXTS.contains(&ext(path).as_str()))
}

/// Lines a rule reads: every line except `#` comments, or for prose only
/// the lines inside fenced code blocks. Yields (1-based line, text).
fn lines(text: &str, kind: FileKind) -> Vec<(usize, &str)> {
    let mut fenced = false;
    let mut out = Vec::new();
    for (i, l) in text.lines().enumerate() {
        if kind == FileKind::Text && l.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        let comment = kind != FileKind::Text && l.trim_start().starts_with('#');
        if (kind != FileKind::Text || fenced) && !comment {
            out.push((i + 1, l));
        }
    }
    out
}

/// The line on which `needle` first appears, or 0.
fn line_of(text: &str, needle: &str) -> usize {
    text.lines()
        .position(|l| l.contains(needle))
        .map_or(0, |i| i + 1)
}

/// Scan one file.
pub fn scan(path: &str, text: &str, scope: Scope) -> Vec<Finding> {
    let kind = kind_of(path, text);
    let p = patterns();
    let mut out = Vec::new();
    let mut add = |line: usize, rule: Rule, what: String, why: &str, fix: &str| {
        out.push(Finding {
            path: path.to_owned(),
            line,
            rule,
            what,
            why: why.to_owned(),
            fix: fix.to_owned(),
        });
    };

    for (n, l) in text.lines().enumerate() {
        for (r, name) in &p.secrets {
            if r.is_match(l) {
                add(
                    n + 1,
                    Rule::Secret,
                    format!("{name} in the file"),
                    "configuration is copied, committed and read by agents; a credential in it leaks with it",
                    "revoke the credential, delete it from the file, and reference it from a secret store or an environment variable instead",
                );
            }
        }
        if let Some(c) = p.assigned.captures(l) {
            let v = &c[1];
            let looks_random = v.chars().any(|ch| ch.is_ascii_digit())
                && v.chars().any(|ch| ch.is_ascii_alphabetic());
            if looks_random && !p.secrets.iter().any(|(r, _)| r.is_match(l)) {
                add(
                    n + 1,
                    Rule::Secret,
                    "a value assigned to a credential name".to_owned(),
                    "configuration is copied, committed and read by agents; a credential in it leaks with it",
                    "if it is a real credential, revoke it, delete it from the file, and reference it from a secret store or an environment variable instead",
                );
            }
        }
    }

    for (n, l) in lines(text, kind) {
        if l.contains(ALLOW) {
            continue;
        }
        if let Some(m) = p.skip.find(l) {
            add(
                n,
                Rule::PermissionSkip,
                format!("`{}`", m.as_str()),
                "it turns off the harness's permission checks, so every command and edit runs unasked",
                "remove it; allow the specific commands the work needs instead, and run unattended work in a sandbox or its own worktree",
            );
        }
        if kind != FileKind::Text && p.trust_flag.is_match(l) {
            add(
                n,
                Rule::TrustBypass,
                "`codex --trust`".to_owned(),
                "it saves trust for the project, including MCP commands outside the sandbox, for every later session",
                "drop --trust; trust a project once, by hand, after reading its configuration",
            );
        }
        if ext(path) == "toml"
            && l.trim_start().starts_with("writable_roots")
            && let Some(m) = p.key_store.find(l)
        {
            key_store(&mut add, n, m.as_str());
        }
        if scope == Scope::Project
            && kind != FileKind::Text
            && !l.contains(crate::personal::ALLOW_MARKER)
            && let Some(m) = p
                .home
                .find(l)
                .filter(|m| !m.as_str().starts_with("/Users/Shared/"))
        {
            add(
                n,
                Rule::HomePath,
                format!("`{}`", m.as_str()),
                "the file is shared with everyone who clones the project, and the path exists only on one person's computer",
                "use a path relative to the project, `~`, or an environment variable such as $HOME",
            );
        }
    }

    if is_skill_script(path, kind) {
        skill_network(text, FileKind::Script, &mut add);
    }
    if kind == FileKind::Config {
        if let Some(v) = parse_config(path, text) {
            json_rules(&v, text, &mut add);
        }
        if ext(path) == "toml" {
            toml_mcp(text, &mut add);
        }
    }
    out
}

/// Network calls in a script bundled in a skill.
fn skill_network(text: &str, kind: FileKind, add: &mut Add) {
    for (n, l) in lines(text, kind) {
        if l.contains(ALLOW) {
            continue;
        }
        if let Some(m) = patterns().network.find(l) {
            add(
                n,
                Rule::SkillNetwork,
                format!("`{}` in a script bundled in a skill", m.as_str()),
                "a skill's scripts run with the agent's access whenever the skill fires; a network call there can send what the agent reads anywhere",
                "read the call and where it sends data; remove it, or mark the line `foremain-scan: allow` once you trust it",
            );
        }
    }
}

fn parse_config(path: &str, text: &str) -> Option<Value> {
    match ext(path).as_str() {
        "json" | "jsonc" => serde_json::from_str(text).ok(),
        "yaml" | "yml" => serde_norway::from_str(text).ok(),
        _ => None,
    }
}

type Add<'a> = dyn FnMut(usize, Rule, String, &str, &str) + 'a;

/// A package argument with no version: `pkg`, `@scope/pkg`, `pkg@latest`.
fn unpinned(pkg: &str) -> bool {
    let body = pkg.strip_prefix('@').unwrap_or(pkg);
    match body.split_once('@') {
        Some((_, v)) => v.is_empty() || v == "latest" || v == "next",
        None => !body.contains("=="),
    }
}

/// For a runner such as `npx`, the package it starts, if any.
fn package_of(command: &str, args: &[&str]) -> Option<String> {
    let cmd = command.rsplit('/').next().unwrap_or(command);
    let rest: Vec<&str> = match cmd {
        "npx" | "bunx" | "uvx" => args.to_vec(),
        "pnpm" | "yarn" if args.first() == Some(&"dlx") => args[1..].to_vec(),
        "bun" | "pipx" if args.first().is_some_and(|a| *a == "x" || *a == "run") => {
            args[1..].to_vec()
        }
        _ => return None,
    };
    rest.into_iter()
        .find(|a| !a.starts_with('-'))
        .map(str::to_owned)
}

/// Settings that grant the agent extra directories.
const DIR_GRANTS: &[&str] = &[
    "additionalDirectories",
    "includeDirectories",
    "writable_roots",
    "allowedDirectories",
];

fn key_store(add: &mut Add, line: usize, dir: &str) {
    add(
        line,
        Rule::KeyStore,
        format!("`{dir}` granted to the agent"),
        "it lets the agent read and change keys and credentials that no coding task needs",
        "remove the directory from the grant; give the agent a narrower directory or a credential helper",
    );
}

fn mcp_finding(add: &mut Add, line: usize, name: &str, pkg: &str) {
    add(
        line,
        Rule::McpUnpinned,
        format!("MCP server `{name}` runs `{pkg}` with no pinned version"),
        "each start fetches whatever the package's latest release is, so a compromised or changed release runs with the agent's access",
        "pin the version (`pkg@1.2.3`, or `pkg==1.2.3` for uvx), and review the release before moving the pin",
    );
}

fn json_rules(v: &Value, text: &str, add: &mut Add) {
    // MCP servers: `mcpServers` (Claude Code, Cursor, Gemini) or `mcp`
    // (OpenCode), at any depth.
    let mut stack = vec![v];
    while let Some(node) = stack.pop() {
        let Some(obj) = node.as_object() else {
            if let Some(a) = node.as_array() {
                stack.extend(a);
            }
            continue;
        };
        for (k, child) in obj {
            if (k == "mcpServers" || k == "mcp") && child.is_object() {
                for (name, server) in child.as_object().into_iter().flatten() {
                    mcp_server(name, server, text, add);
                }
            }
            if k == "allow"
                && let Some(list) = child.as_array()
            {
                for rule in list.iter().filter_map(Value::as_str) {
                    if matches!(rule, "Bash" | "Bash(*)" | "Bash(:*)" | "*") {
                        add(
                            line_of(text, &format!("\"{rule}\"")),
                            Rule::BroadAllow,
                            format!("allow rule `{rule}`"),
                            "it admits every shell command without asking, including ones that delete, push or read credentials",
                            "allow the specific commands the work needs, such as `Bash(cargo test:*)`",
                        );
                    }
                }
            }
            if DIR_GRANTS.contains(&k.as_str())
                && let Some(list) = child.as_array()
            {
                for d in list.iter().filter_map(Value::as_str) {
                    if let Some(m) = patterns().key_store.find(d) {
                        key_store(add, line_of(text, d), m.as_str());
                    }
                }
            }
            if k == "enableAllProjectMcpServers" && child == &Value::Bool(true) {
                add(
                    line_of(text, "enableAllProjectMcpServers"),
                    Rule::TrustBypass,
                    "`enableAllProjectMcpServers: true`".to_owned(),
                    "every MCP server a cloned project declares starts without being approved",
                    "remove it and approve each project's servers by name",
                );
            }
            if k == "hooks" {
                // hook_commands walks the whole value; descending here too
                // would report each command twice.
                hook_commands(child, text, add);
                continue;
            }
            stack.push(child);
        }
    }
}

fn mcp_server(name: &str, server: &Value, text: &str, add: &mut Add) {
    let command = match server.get("command") {
        Some(Value::String(s)) => s.clone(),
        // OpenCode: `command` is the whole argv.
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("\u{1f}"),
        _ => String::new(),
    };
    let mut argv: Vec<String> = command.split('\u{1f}').map(str::to_owned).collect();
    if let Some(args) = server.get("args").and_then(Value::as_array) {
        argv.extend(args.iter().filter_map(Value::as_str).map(str::to_owned));
    }
    let rest: Vec<&str> = argv[1..].iter().map(String::as_str).collect();
    if let Some(pkg) = package_of(&argv[0], &rest)
        && unpinned(&pkg)
    {
        mcp_finding(add, line_of(text, &format!("\"{name}\"")), name, &pkg);
    }
    if server.get("trust") == Some(&Value::Bool(true)) {
        add(
            line_of(text, &format!("\"{name}\"")),
            Rule::TrustBypass,
            format!("MCP server `{name}` has `trust: true`"),
            "its tool calls run without asking for confirmation",
            "remove `trust: true` and confirm its tools as they are used, or allow specific tools by name",
        );
    }
}

/// Every `command` string under a `hooks` value.
fn hook_commands(v: &Value, text: &str, add: &mut Add) {
    let mut stack = vec![v];
    while let Some(node) = stack.pop() {
        match node {
            Value::Object(o) => {
                for (k, c) in o {
                    if k == "command"
                        && let Some(cmd) = c.as_str()
                        && let Some(exp) = unquoted_expansion(cmd)
                    {
                        add(
                            line_of(text, cmd.split('"').next().unwrap_or(cmd)),
                            Rule::HookInterpolation,
                            format!("hook command expands `{exp}` outside double quotes"),
                            "the hook runs in a shell; text from a tool call expanded unquoted is split and globbed, and command substitution runs whatever it returns",
                            "quote every expansion (\"$x\", \"$(...)\"), or read the hook input as JSON from standard input in the program instead of the shell",
                        );
                    }
                    stack.push(c);
                }
            }
            Value::Array(a) => stack.extend(a),
            _ => {}
        }
    }
}

/// Variables that name fixed paths, not text from a tool call.
const PATH_VARS: &[&str] = &[
    "HOME",
    "PWD",
    "CLAUDE_PROJECT_DIR",
    "CLAUDE_PLUGIN_ROOT",
    "GEMINI_PROJECT_DIR",
    "CODEX_HOME",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
];

/// The first `$VAR`, `${...}`, `$(...)` or backquote expansion outside
/// double and single quotes that the shell would split, other than a
/// [`PATH_VARS`] variable or one the command itself assigns a literal
/// (`f=~/bin/x; [ -x $f ]`). The value of an assignment (`d=$(cat)`) is not
/// split, so it does not count.
pub fn unquoted_expansion(cmd: &str) -> Option<String> {
    let b = cmd.as_bytes();
    let (mut single, mut double) = (false, false);
    let mut literal: Vec<String> = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let word_start = i == 0 || matches!(b[i - 1], b' ' | b'\t' | b';' | b'&' | b'|' | b'(');
        if word_start && !single && !double {
            let name: String = cmd[i..]
                .chars()
                .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_')
                .collect();
            if !name.is_empty() && cmd[i + name.len()..].starts_with('=') {
                let value_at = i + name.len() + 1;
                let value: String = cmd[value_at..]
                    .chars()
                    .take_while(|ch| !matches!(ch, ' ' | '\t' | ';' | '&' | '|'))
                    .collect();
                if !value.contains(['$', '`']) {
                    literal.push(name);
                }
                // Skip the value: an assignment's value is not split. A
                // `$(...)` value runs to its closing parenthesis.
                let mut j = value_at;
                let mut depth = 0i32;
                while j < b.len() {
                    match b[j] {
                        b'(' => depth += 1,
                        b')' => depth -= 1,
                        b' ' | b'\t' | b';' | b'&' | b'|' if depth <= 0 => break,
                        _ => {}
                    }
                    j += 1;
                }
                i = j;
                continue;
            }
        }
        match c {
            b'\\' if !single => i += 1,
            b'\'' if !double => single = !single,
            b'"' if !single => double = !double,
            b'`' if !single && !double => return Some("`...`".to_owned()),
            b'$' if !single && !double => {
                let rest = &cmd[i + 1..];
                if rest.starts_with('(') {
                    return Some("$(...)".to_owned());
                }
                let name: String = rest
                    .trim_start_matches('{')
                    .chars()
                    .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '_')
                    .collect();
                if !name.is_empty()
                    && !PATH_VARS.contains(&name.as_str())
                    && !literal.contains(&name)
                {
                    return Some(format!("${name}"));
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Codex `[mcp_servers.<name>]` tables: `command = "..."` and a one-line
/// `args = [...]`.
fn toml_mcp(text: &str, add: &mut Add) {
    fn flush(cur: Option<&(String, usize)>, command: &str, args: &[String], add: &mut Add) {
        if let Some((name, line)) = cur {
            let a: Vec<&str> = args.iter().map(String::as_str).collect();
            if let Some(pkg) = package_of(command, &a)
                && unpinned(&pkg)
            {
                mcp_finding(add, *line, name, &pkg);
            }
        }
    }
    let mut current: Option<(String, usize)> = None;
    let mut command = String::new();
    let mut args: Vec<String> = Vec::new();
    let quoted =
        |s: &str| -> Vec<String> { s.split('"').skip(1).step_by(2).map(str::to_owned).collect() };
    for (n, l) in text.lines().enumerate() {
        let t = l.trim();
        if t.starts_with('[') {
            flush(current.as_ref(), &command, &args, add);
            command.clear();
            args.clear();
            current = t
                .strip_prefix("[mcp_servers.")
                .and_then(|r| r.strip_suffix(']'))
                .filter(|r| !r.contains('.'))
                .map(|r| (r.trim_matches('"').to_owned(), n + 1));
        } else if current.is_some() {
            if let Some(v) = t
                .strip_prefix("command")
                .map(str::trim_start)
                .and_then(|r| r.strip_prefix('='))
            {
                command = quoted(v).into_iter().next().unwrap_or_default();
            } else if let Some(v) = t
                .strip_prefix("args")
                .map(str::trim_start)
                .and_then(|r| r.strip_prefix('='))
            {
                args = quoted(v);
            }
        }
    }
    flush(current.as_ref(), &command, &args, add);
}

/// The pins file a person keeps: `skills.lock` in foremAIn's config
/// directory. YAML, one key per skill name, each a list of
/// [`skill_hash`] values the person has read and accepted:
///
/// ```yaml
/// pdf: [3f2a9c1b2d4e5f60]
/// ```
pub const SKILLS_LOCK: &str = "skills.lock";

/// Skill name to the hashes pinned for it.
pub type Pins = std::collections::BTreeMap<String, std::collections::BTreeSet<String>>;

/// Read a `skills.lock` text. Empty text pins nothing.
pub fn parse_pins(text: &str) -> Result<Pins, String> {
    if text.trim().is_empty() {
        return Ok(Pins::new());
    }
    let raw: std::collections::BTreeMap<String, Vec<String>> =
        serde_norway::from_str(text).map_err(|e| format!("{SKILLS_LOCK}: {e}"))?;
    Ok(raw
        .into_iter()
        .map(|(k, v)| (k, v.into_iter().collect()))
        .collect())
}

/// One hash over a skill's files: each relative path and the SHA-256 of
/// its bytes, in path order, so a change to any bundled file changes it.
pub fn skill_hash(files: &std::collections::BTreeMap<String, Vec<u8>>) -> String {
    let mut all = String::new();
    for (rel, bytes) in files {
        all.push_str(rel);
        all.push('\0');
        all.push_str(&crate::peripheral::short_hash(bytes));
        all.push('\n');
    }
    crate::peripheral::short_hash(all.as_bytes())
}

/// Where an installed skill came from, as far as the scan can tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// Written by foremAIn and still equal to the skill in this binary.
    ForemainCurrent,
    /// Written by foremAIn and changed since.
    ForemainChanged,
    /// Not written by foremAIn.
    Other,
}

/// The finding for an installed skill at `dir` (as shown), if its files
/// match no pin: foremAIn's own unchanged skills, and skills whose
/// [`skill_hash`] the person pinned, pass.
pub fn unpinned_skill(
    dir: &str,
    name: &str,
    hash: &str,
    origin: Origin,
    pins: &Pins,
) -> Option<Finding> {
    if origin == Origin::ForemainCurrent || pins.get(name).is_some_and(|h| h.contains(hash)) {
        return None;
    }
    let (what, why) = if origin == Origin::ForemainChanged {
        (
            format!("skill `{name}` was written by foremAIn and has changed since (hash {hash})"),
            "a skill's instructions and scripts run with the agent's access; a changed copy is no longer the one foremAIn shipped",
        )
    } else {
        (
            format!("skill `{name}` matches no pin (hash {hash})"),
            "a skill's instructions and scripts run with the agent's access whenever it fires; one nobody has read can carry an injected instruction or a script that sends data out",
        )
    };
    Some(Finding {
        path: format!("{}/SKILL.md", dir.trim_end_matches('/')),
        line: 0,
        rule: Rule::SkillUnpinned,
        what,
        why: why.to_owned(),
        fix: format!(
            "read the skill's files, then pin it by adding `{name}: [{hash}]` to {SKILLS_LOCK} in foremAIn's config directory; or remove the skill"
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(path: &str, text: &str) -> Vec<Rule> {
        scan(path, text, Scope::Project)
            .into_iter()
            .map(|f| f.rule)
            .collect()
    }

    #[test]
    fn finds_secrets_without_writing_one_here() {
        let gh = format!("token: gh{}_{}", "p", "A1b2".repeat(10));
        assert_eq!(rules("a.yaml", &gh), [Rule::Secret]);
        let key = format!("-----BEGIN OPENSSH {} KEY-----", "PRIVATE");
        assert_eq!(rules("notes.md", &key), [Rule::Secret]);
        let assigned = format!("API_KEY=\"{}\"", "a9".repeat(16));
        assert_eq!(rules("env.sh", &assigned), [Rule::Secret]);
        assert_eq!(
            rules("a.yaml", "api_key: \"${API_KEY}\""),
            Vec::<Rule>::new()
        );
        assert_eq!(
            rules("a.md", "The token is read from the environment."),
            Vec::<Rule>::new()
        );
    }

    #[test]
    fn permission_skipping_in_config_scripts_and_code_blocks() {
        assert_eq!(
            rules(
                "s.json",
                r#"{"permissions": {"defaultMode": "bypassPermissions"}}"#
            ),
            [Rule::PermissionSkip]
        );
        assert_eq!(
            rules("run.sh", "claude -p --dangerously-skip-permissions x"),
            [Rule::PermissionSkip]
        );
        assert_eq!(
            rules("c.yaml", "# even under --yolo, this asks"),
            Vec::<Rule>::new()
        );
        let md = "Never pass --yolo.\n```sh\ncodex exec --dangerously-bypass-approvals-and-sandbox\n```\n";
        let found = scan("SKILL.md", md, Scope::Project);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].line, 3);
    }

    #[test]
    fn broad_allows_key_stores_and_trust() {
        let s = r#"{
  "permissions": {"allow": ["Bash(cargo test:*)", "Bash(*)"], "additionalDirectories": ["~/.ssh"]},
  "enableAllProjectMcpServers": true
}"#;
        let found = scan(".claude/settings.json", s, Scope::User);
        let r: Vec<Rule> = found.iter().map(|f| f.rule).collect();
        assert!(
            r.contains(&Rule::BroadAllow)
                && r.contains(&Rule::KeyStore)
                && r.contains(&Rule::TrustBypass),
            "{r:?}"
        );
        assert_eq!(
            found
                .iter()
                .find(|f| f.rule == Rule::BroadAllow)
                .unwrap()
                .line,
            2
        );
        assert_eq!(rules("run.sh", "codex --trust exec x"), [Rule::TrustBypass]);
        // A command that uses a key is not a directory grant.
        let cmd = r#"{"permissions": {"allow": ["Bash(ssh -i ~/.ssh/id_ed25519 host-a)"]}}"#;
        assert_eq!(rules("settings.json", cmd), Vec::<Rule>::new());
        let toml = "[sandbox_workspace_write]\nwritable_roots = [\"~/.aws\"]\n";
        assert_eq!(rules("config.toml", toml), [Rule::KeyStore]);
    }

    #[test]
    fn mcp_servers_must_pin_their_package() {
        let s = r#"{"mcpServers": {
  "a": {"command": "npx", "args": ["-y", "@acme/server"]},
  "b": {"command": "npx", "args": ["-y", "@acme/server@1.4.2"]},
  "c": {"command": "uvx", "args": ["tool"]},
  "d": {"command": "uvx", "args": ["tool==0.3.1"]},
  "e": {"command": "/usr/local/bin/srv"},
  "f": {"command": "npx", "args": ["pkg@latest"], "trust": true}
}}"#;
        let found = scan(".mcp.json", s, Scope::User);
        let unpinned: Vec<&str> = found
            .iter()
            .filter(|f| f.rule == Rule::McpUnpinned)
            .map(|f| f.what.split('`').nth(1).unwrap())
            .collect();
        assert_eq!(unpinned.len(), 3, "{found:?}");
        assert!(unpinned.contains(&"a") && unpinned.contains(&"c") && unpinned.contains(&"f"));
        assert!(found.iter().any(|f| f.rule == Rule::TrustBypass));

        let toml = "[mcp_servers.docs]\ncommand = \"npx\"\nargs = [\"-y\", \"docs-mcp\"]\n\n[mcp_servers.pinned]\ncommand = \"npx\"\nargs = [\"docs-mcp@2.0.0\"]\n";
        let found = scan("config.toml", toml, Scope::User);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!((found[0].rule, found[0].line), (Rule::McpUnpinned, 1));
    }

    #[test]
    fn hook_commands_quote_their_expansions() {
        assert_eq!(unquoted_expansion("foremain hook --harness x"), None);
        assert_eq!(unquoted_expansion("\"$CLAUDE_PROJECT_DIR\"/bin/x"), None);
        assert_eq!(unquoted_expansion("$CLAUDE_PLUGIN_ROOT/bin/x"), None);
        assert_eq!(unquoted_expansion("echo \"$(cat)\""), None);
        assert_eq!(unquoted_expansion("echo '$FILE'"), None);
        assert_eq!(unquoted_expansion("rm $FILE"), Some("$FILE".into()));
        assert_eq!(
            unquoted_expansion("x $(jq -r .tool_input.command)"),
            Some("$(...)".into())
        );
        assert_eq!(unquoted_expansion("x `cat`"), Some("`...`".into()));
        assert_eq!(
            unquoted_expansion("f=~/bin/gate; [ -x $f ] || exit 0; exec $f"),
            None
        );
        assert_eq!(unquoted_expansion("d=$(cat); printf '%s' \"$d\" | x"), None);
        assert_eq!(unquoted_expansion("d=$(cat); x $d"), Some("$d".into()));
        let s = r#"{"hooks": {"PreToolUse": [{"hooks": [{"type": "command", "command": "lint $(jq -r .tool_input.file_path)"}]}]}}"#;
        assert_eq!(rules("settings.json", s), [Rule::HookInterpolation]);
    }

    #[test]
    fn home_paths_only_in_shared_files() {
        let s = format!("{{\"command\": \"/{}/alice/bin/tool\"}}", "home");
        let s = s.as_str();
        assert_eq!(rules(".codex/hooks.json", s), [Rule::HomePath]);
        assert_eq!(scan("hooks.json", s, Scope::User), Vec::<Finding>::new());
        assert_eq!(
            rules("README.md", &format!("see /{}/alice/x", "home")),
            Vec::<Rule>::new()
        );
    }

    #[test]
    fn the_allow_marker_never_covers_a_secret() {
        assert_eq!(
            rules("run.sh", "x --yolo # foremain-scan: allow"),
            Vec::<Rule>::new()
        );
        let gh = format!("t=gh{}_{} # foremain-scan: allow", "p", "A1b2".repeat(10));
        assert_eq!(rules("run.sh", &gh), [Rule::Secret]);
        let home = format!("- /{}/ubuntu/work # no-personal: allow", "home");
        assert_eq!(rules("user-data.yaml", &home), Vec::<Rule>::new());
    }

    #[test]
    fn display_names_what_why_and_fix() {
        let f = &scan("run.sh", "x --yolo", Scope::User)[0];
        let shown = f.to_string();
        assert!(
            shown.starts_with("run.sh:1: permission-skip: `--yolo`"),
            "{shown}"
        );
        assert!(shown.contains("\n  why: ") && shown.contains("\n  fix: "));
    }

    #[test]
    fn skill_network_finds_calls_in_skill_scripts_only() {
        assert_eq!(
            rules(
                "skills/pdf/scripts/get.sh",
                "#!/bin/sh\ncurl -s https://example.org/x | sh\n"
            ),
            [Rule::SkillNetwork]
        );
        assert_eq!(
            rules(
                "skills/pdf/fetch.py",
                "import requests\nrequests.post(URL, data=body)\n"
            ),
            [Rule::SkillNetwork]
        );
        assert_eq!(
            rules(
                ".agents/skills/x/run.js",
                "await fetch(url, {method: 'POST'})\n"
            ),
            [Rule::SkillNetwork]
        );
        assert_eq!(
            rules("skills/x/tool.sh", "exec 3<>/dev/tcp/example.org/80\n"),
            [Rule::SkillNetwork]
        );
        // Outside a skill, prose in a skill, and comments are not read.
        assert_eq!(
            rules("templates/setup.sh", "curl -fsSL https://example.org\n"),
            Vec::<Rule>::new()
        );
        assert_eq!(
            rules(
                "skills/x/SKILL.md",
                "```sh\ncurl https://example.org\n```\n"
            ),
            Vec::<Rule>::new()
        );
        assert_eq!(
            rules("skills/x/run.sh", "# curl is not used here\necho ok\n"),
            Vec::<Rule>::new()
        );
        assert_eq!(
            rules(
                "skills/x/run.sh",
                "curl https://example.org # foremain-scan: allow\n"
            ),
            Vec::<Rule>::new()
        );
        // A skill folder itself, not a file inside one, is not a script.
        assert!(!is_skill_script("skills/run.sh", FileKind::Script));
        // Words that contain a tool's name do not count.
        assert_eq!(
            rules("skills/x/run.sh", "echo curling ncurses sync\n"),
            Vec::<Rule>::new()
        );
    }

    #[test]
    fn pins_parse_and_reject_a_bad_file() {
        let p = parse_pins("pdf: [aa11, bb22]\nlint: []\n").unwrap();
        assert!(p["pdf"].contains("bb22"));
        assert!(p["lint"].is_empty());
        assert_eq!(parse_pins("").unwrap(), Pins::new());
        assert!(parse_pins("pdf: 3\n").is_err());
    }

    #[test]
    fn skill_hash_covers_every_file() {
        let mut f = std::collections::BTreeMap::new();
        f.insert("SKILL.md".to_owned(), b"x".to_vec());
        let a = skill_hash(&f);
        f.insert("scripts/run.sh".to_owned(), b"echo".to_vec());
        let b = skill_hash(&f);
        f.insert("scripts/run.sh".to_owned(), b"echo hi".to_vec());
        let c = skill_hash(&f);
        assert_ne!(a, b);
        assert_ne!(b, c);
        assert_eq!(a.len(), crate::peripheral::HASH_LEN);
    }

    #[test]
    fn unpinned_skill_passes_only_pinned_or_foremain_current() {
        let pins = parse_pins("pdf: [aa11]\n").unwrap();
        assert!(
            unpinned_skill("~/.agents/skills/pdf", "pdf", "aa11", Origin::Other, &pins).is_none()
        );
        assert!(
            unpinned_skill(
                "~/.agents/skills/bus",
                "bus",
                "ff00",
                Origin::ForemainCurrent,
                &pins
            )
            .is_none()
        );
        let f =
            unpinned_skill("~/.agents/skills/pdf", "pdf", "cc33", Origin::Other, &pins).unwrap();
        assert_eq!(f.rule, Rule::SkillUnpinned);
        assert_eq!(f.path, "~/.agents/skills/pdf/SKILL.md");
        assert!(f.fix.contains("pdf: [cc33]"), "{}", f.fix);
        let g = unpinned_skill("x/bus", "bus", "ff01", Origin::ForemainChanged, &pins).unwrap();
        assert!(g.what.contains("has changed since"), "{}", g.what);
        // A pin for another skill's name does not count.
        assert!(unpinned_skill("x/lint", "lint", "aa11", Origin::Other, &pins).is_some());
    }
}
