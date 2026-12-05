//! `foremain doctor`'s Codex rows, shown only when `codex` is on PATH:
//! its version against the adapter's target, where foremAIn's hooks are
//! wired (user `$CODEX_HOME/hooks.json`, the repo's `.codex/hooks.json`),
//! whether `config.toml` turns hooks off, and one fixed line about trust.
//! Account login is not foremAIn's question and is not checked.

use std::path::{Path, PathBuf};
use std::time::Duration;

use foremain_adapters::codex;
use foremain_core::doctor::{Check, Status};
use serde_json::Value;

/// What doctor found about Codex.
#[derive(Debug, Clone, Default)]
pub struct Facts {
    /// `codex --version` output; `None` when codex is not on PATH.
    pub version: Option<String>,
    /// `$CODEX_HOME/hooks.json`: its path and parsed text, when present.
    pub user_hooks: (PathBuf, Option<Result<Value, String>>),
    /// The current repo's `.codex/hooks.json`, when inside a repo.
    pub repo_hooks: Option<(PathBuf, Option<Result<Value, String>>)>,
    /// `$CODEX_HOME/config.toml` text, when present.
    pub config_toml: Option<String>,
}

fn check(id: &str, status: Status, what: String, why: Option<&str>, fix: Option<&str>) -> Check {
    Check {
        id: id.to_owned(),
        status,
        what,
        why: why.map(str::to_owned),
        fix: fix.map(str::to_owned),
    }
}

/// The numeric parts of the first version-like word: `codex-cli 0.172.1` to
/// `[0, 172, 1]`.
pub fn version_parts(s: &str) -> Option<Vec<u64>> {
    s.split_whitespace().find_map(|w| {
        let w = w.trim_start_matches('v');
        let parts: Vec<u64> = w.split('.').map_while(|p| p.parse().ok()).collect();
        (parts.len() >= 2).then_some(parts)
    })
}

/// True when `config.toml` turns hooks off: `hooks = false` (or the
/// deprecated `codex_hooks = false`) in its `[features]` table.
pub fn hooks_disabled(toml: &str) -> bool {
    let mut in_features = false;
    for line in toml.lines() {
        let l = line.split('#').next().unwrap_or("").trim();
        if l.starts_with('[') {
            in_features = l == "[features]";
            continue;
        }
        let dotted = l.strip_prefix("features.");
        let (scope_ok, l) = match dotted {
            Some(rest) => (true, rest),
            None => (in_features, l),
        };
        if !scope_ok {
            continue;
        }
        if let Some((k, v)) = l.split_once('=')
            && matches!(k.trim(), "hooks" | "codex_hooks")
            && v.trim() == "false"
        {
            return true;
        }
    }
    false
}

/// The version row: older than the adapter's target warns.
fn version_row(version: &str) -> Check {
    let target = version_parts(codex::TARGET_VERSION).unwrap_or_default();
    match version_parts(version) {
        Some(v) if v < target => check(
            "codex.version",
            Status::Warn,
            format!(
                "{} is older than {} that foremAIn's Codex adapter targets",
                version.trim(),
                codex::TARGET_VERSION
            ),
            Some("older versions may not send the hook events or fields the adapter reads"),
            Some("update Codex"),
        ),
        Some(_) => check(
            "codex.version",
            Status::Ok,
            version.trim().to_owned(),
            None,
            None,
        ),
        None => check(
            "codex.version",
            Status::Warn,
            format!("could not read a version from {:?}", version.trim()),
            Some("the adapter targets a known Codex version"),
            Some("run codex --version"),
        ),
    }
}

/// The Codex rows for these facts; empty when codex is not on PATH.
pub fn checks(f: &Facts) -> Vec<Check> {
    let Some(version) = &f.version else {
        return Vec::new();
    };
    let mut out = vec![version_row(version)];
    let mut wired = Vec::new();
    let mut files = vec![("user", &f.user_hooks)];
    if let Some(r) = &f.repo_hooks {
        files.push(("repo", r));
    }
    for (scope, (path, doc)) in files {
        match doc {
            Some(Ok(v)) => {
                let (have, lack) = codex::wired_events(v);
                if !have.is_empty() {
                    wired.push((scope, path, have, lack));
                }
            }
            Some(Err(e)) => out.push(check(
                "codex.hooks",
                Status::Fail,
                format!("{} does not parse: {e}", path.display()),
                Some("Codex ignores a hooks file it cannot read, so no guard runs"),
                Some("fix the file, then foremain adapter install codex --user --apply"),
            )),
            None => {}
        }
    }
    if wired.is_empty() {
        out.push(check(
            "codex.hooks",
            Status::Fail,
            "foremAIn's hooks are not wired for Codex".into(),
            Some("without them Codex runs with no foremAIn guard or bus delivery"),
            Some("foremain adapter install codex --user --apply"),
        ));
    }
    for (scope, path, have, lack) in &wired {
        if lack.is_empty() {
            out.push(check(
                "codex.hooks",
                Status::Ok,
                format!("wired in {} ({scope}): {}", path.display(), have.join(", ")),
                None,
                None,
            ));
        } else {
            out.push(check(
                "codex.hooks",
                Status::Warn,
                format!("{} ({scope}) lacks {}", path.display(), lack.join(", ")),
                Some("an event that is not wired gets no foremAIn handler"),
                Some(if *scope == "user" {
                    "foremain adapter install codex --user --apply"
                } else {
                    "foremain adapter install codex --apply"
                }),
            ));
        }
    }
    if f.config_toml.as_deref().is_some_and(hooks_disabled) {
        out.push(check(
            "codex.features",
            Status::Fail,
            "config.toml turns Codex hooks off ([features] hooks = false)".into(),
            Some("with hooks off Codex runs none of foremAIn's hooks"),
            Some(
                "remove `hooks = false` (or `codex_hooks = false`) from [features] in config.toml",
            ),
        ));
    }
    out.push(check(
        "codex.trust",
        Status::Ok,
        "Codex runs these hooks only after you trust them with /hooks".into(),
        None,
        None,
    ));
    out
}

fn read_json(p: &Path) -> Option<Result<Value, String>> {
    let text = std::fs::read_to_string(p).ok()?;
    Some(serde_json::from_str(&text).map_err(|e| e.to_string()))
}

/// Gather the facts from this process's surroundings.
pub fn facts(env: &dyn Fn(&str) -> Option<String>, cwd: &Path) -> Facts {
    let version = match foremain_git::run("codex", ["--version"], None, Duration::from_secs(10)) {
        foremain_git::Outcome::Success(o) => Some(o.stdout),
        foremain_git::Outcome::NotFound => None,
        other => Some(format!("{other:?}")),
    };
    if version.is_none() {
        return Facts::default();
    }
    let home = env("CODEX_HOME")
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .or_else(|| env("HOME").map(|h| PathBuf::from(h).join(".codex")))
        .unwrap_or_else(|| PathBuf::from(".codex"));
    let user = home.join("hooks.json");
    let repo_hooks = crate::hook::facts::tree_of(cwd).map(|t| {
        let p = t.toplevel.join(".codex/hooks.json");
        let doc = read_json(&p);
        (p, doc)
    });
    Facts {
        version,
        user_hooks: (user.clone(), read_json(&user)),
        repo_hooks,
        config_toml: std::fs::read_to_string(home.join("config.toml")).ok(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts_with(version: &str, user: Option<Value>, toml: Option<&str>) -> Facts {
        Facts {
            version: Some(version.into()),
            user_hooks: (PathBuf::from("/h/.codex/hooks.json"), user.map(Ok)),
            repo_hooks: None,
            config_toml: toml.map(str::to_owned),
        }
    }

    fn ids(c: &[Check]) -> Vec<(String, Status)> {
        c.iter().map(|c| (c.id.clone(), c.status)).collect()
    }

    #[test]
    fn versions_and_toml_parse() {
        assert_eq!(version_parts("codex-cli 0.172.1"), Some(vec![0, 172, 1]));
        assert_eq!(version_parts("0.171"), Some(vec![0, 171]));
        assert_eq!(version_parts("nonsense"), None);
        assert!(hooks_disabled("[features]\nhooks = false\n"));
        assert!(hooks_disabled("[features]\ncodex_hooks = false # old\n"));
        assert!(hooks_disabled("features.hooks = false\n"));
        assert!(!hooks_disabled("[features]\nhooks = true\n"));
        assert!(!hooks_disabled("[other]\nhooks = false\n"));
    }

    #[test]
    fn rows_for_each_state() {
        assert!(checks(&Facts::default()).is_empty(), "no codex, no rows");
        let wired = codex::hooks_json();
        let c = checks(&facts_with("codex-cli 0.172.0", Some(wired.clone()), None));
        assert_eq!(
            ids(&c),
            [
                ("codex.version".into(), Status::Ok),
                ("codex.hooks".into(), Status::Ok),
                ("codex.trust".into(), Status::Ok)
            ]
        );
        assert!(c[2].what.contains("only after you trust them with /hooks"));

        let c = checks(&facts_with(
            "codex-cli 0.150.0",
            None,
            Some("[features]\nhooks = false\n"),
        ));
        assert_eq!(c[0].status, Status::Warn);
        assert!(c.iter().any(|x| x.id == "codex.hooks"
            && x.status == Status::Fail
            && x.fix.as_deref() == Some("foremain adapter install codex --user --apply")));
        assert!(
            c.iter()
                .any(|x| x.id == "codex.features" && x.status == Status::Fail)
        );
    }
}
