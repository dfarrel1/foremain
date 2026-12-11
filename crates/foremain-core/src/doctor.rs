//! `foremain doctor` decisions.
//!
//! The CLI gathers facts (runs `git --version`, lists `PATH`, reads the
//! environment) and hands them to these functions, which decide what is wrong
//! and say what, why and how to fix it.

use schemars::JsonSchema;
use serde::Serialize;

/// The oldest git foremAIn supports. `git worktree` and `git restore` behave
/// as foremAIn expects from this release on.
pub const MIN_GIT: GitVersion = GitVersion {
    major: 2,
    minor: 25,
    patch: 0,
};

/// Schema version of [`DoctorReport`].
pub const REPORT_SCHEMA_VERSION: u32 = 1;

/// Outcome of one check.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// Nothing to do.
    Ok,
    /// Works, but something deserves attention.
    Warn,
    /// foremAIn will not work correctly until this is fixed.
    Fail,
}

/// One doctor check: what was found, and for a problem, why it matters and
/// the fix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct Check {
    /// Stable identifier, for example `git` or `path.shadow`.
    pub id: String,
    /// Result.
    pub status: Status,
    /// What was found.
    pub what: String,
    /// Why it matters (problems only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// The fix (problems only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
}

impl Check {
    fn ok(id: &str, what: impl Into<String>) -> Self {
        Self {
            id: id.to_owned(),
            status: Status::Ok,
            what: what.into(),
            why: None,
            fix: None,
        }
    }

    fn problem(
        id: &str,
        status: Status,
        what: impl Into<String>,
        why: impl Into<String>,
        fix: impl Into<String>,
    ) -> Self {
        Self {
            id: id.to_owned(),
            status,
            what: what.into(),
            why: Some(why.into()),
            fix: Some(fix.into()),
        }
    }
}

/// The `foremain doctor --json` document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct DoctorReport {
    /// Always [`REPORT_SCHEMA_VERSION`].
    pub schema_version: u32,
    /// foremAIn version that produced the report.
    pub version: String,
    /// True when no check failed.
    pub ok: bool,
    /// Every check, in the order run.
    pub checks: Vec<Check>,
}

impl DoctorReport {
    /// Build a report from checks.
    pub fn new(checks: Vec<Check>) -> Self {
        Self {
            schema_version: REPORT_SCHEMA_VERSION,
            version: crate::VERSION.to_owned(),
            ok: checks.iter().all(|c| c.status != Status::Fail),
            checks,
        }
    }
}

/// A git release number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct GitVersion {
    /// Major.
    pub major: u32,
    /// Minor.
    pub minor: u32,
    /// Patch.
    pub patch: u32,
}

impl std::fmt::Display for GitVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// Parse the first line of `git --version`, for example
/// `git version 2.39.3 (Apple Git-146)` or `git version 2.45.1.windows.1`.
pub fn parse_git_version(output: &str) -> Option<GitVersion> {
    let rest = output.lines().next()?.trim().strip_prefix("git version ")?;
    let number = rest.split_whitespace().next()?;
    let mut parts = number.split('.').map(|p| {
        let digits: String = p.chars().take_while(char::is_ascii_digit).collect();
        digits.parse::<u32>().ok()
    });
    let major = parts.next()??;
    let minor = parts.next()??;
    let patch = parts.next().flatten().unwrap_or(0);
    Some(GitVersion {
        major,
        minor,
        patch,
    })
}

/// What the CLI learned from running `git --version`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitProbe {
    /// No `git` on `PATH`.
    NotFound,
    /// `git` ran but failed or timed out; the text says how.
    Failed(String),
    /// `git --version` printed this.
    Output(String),
}

/// Decide the `git` check.
pub fn check_git(probe: &GitProbe) -> Check {
    const ID: &str = "git";
    match probe {
        GitProbe::NotFound => Check::problem(
            ID,
            Status::Fail,
            "git is not on PATH",
            "foremAIn runs your own git for every track, guard and worktree operation",
            format!("install git {MIN_GIT} or newer and make sure it is on PATH"),
        ),
        GitProbe::Failed(how) => Check::problem(
            ID,
            Status::Fail,
            format!("git --version failed: {how}"),
            "foremAIn cannot use a git that does not answer --version",
            "run `git --version` in a terminal and repair the git installation it reports",
        ),
        GitProbe::Output(out) => match parse_git_version(out) {
            None => Check::problem(
                ID,
                Status::Warn,
                format!("could not read a version from `{}`", out.trim()),
                "foremAIn checks the git version against its minimum",
                "make sure `git` on PATH is git itself, not a wrapper that changes its output",
            ),
            Some(v) if v < MIN_GIT => Check::problem(
                ID,
                Status::Fail,
                format!("git {v} is older than {MIN_GIT}"),
                "older git lacks worktree and restore behavior foremAIn relies on",
                format!("upgrade git to {MIN_GIT} or newer"),
            ),
            Some(v) => Check::ok(ID, format!("git {v}")),
        },
    }
}

/// One executable the CLI found on `PATH`, in `PATH` order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// The file name looked for (`foremain` or `foreman`).
    pub name: String,
    /// The path as found on `PATH`.
    pub path: String,
    /// The path with symlinks resolved, used for comparison.
    pub resolved: String,
}

/// Decide the `PATH` checks: is the running `foremain` the one on `PATH`,
/// does another copy shadow it, and is an unrelated `foreman` present.
///
/// `found` lists every `foremain` and `foreman` executable on `PATH`, in
/// `PATH` order. `current` is the resolved path of the running binary.
pub fn check_path(found: &[Found], current: &str, current_dir: &str) -> Vec<Check> {
    let mut checks = Vec::new();
    let copies: Vec<&Found> = found.iter().filter(|f| f.name == "foremain").collect();
    match copies.first() {
        None => checks.push(Check::problem(
            "path.foremain",
            Status::Warn,
            format!("foremain is not on PATH (running {current})"),
            "harness hooks and the git shim call `foremain` by name, so they will not find it",
            format!("add its directory to PATH: export PATH=\"{current_dir}:$PATH\""),
        )),
        Some(first) if first.resolved == current => {
            let later: Vec<&str> = copies[1..]
                .iter()
                .filter(|f| f.resolved != current)
                .map(|f| f.path.as_str())
                .collect();
            if later.is_empty() {
                checks.push(Check::ok(
                    "path.foremain",
                    format!("foremain on PATH is {}", first.path),
                ));
            } else {
                checks.push(Check::problem(
                    "path.foremain",
                    Status::Warn,
                    format!(
                        "foremain on PATH is {}; other copies later on PATH are unused: {}",
                        first.path,
                        later.join(", ")
                    ),
                    "an unused copy goes stale and runs whenever PATH order changes",
                    format!("remove the other copies: {}", later.join(", ")),
                ));
            }
        }
        Some(first) => {
            let current_on_path = copies.iter().any(|f| f.resolved == current);
            let (status, what) = if current_on_path {
                (
                    Status::Fail,
                    format!("{} shadows this foremain ({current}) on PATH", first.path),
                )
            } else {
                (
                    Status::Warn,
                    format!(
                        "foremain on PATH is {}, not this binary ({current})",
                        first.path
                    ),
                )
            };
            checks.push(Check::problem(
                "path.foremain",
                status,
                what,
                "hooks and the git shim run the first foremain on PATH, which is a different binary",
                format!(
                    "remove {} or put {current_dir} earlier on PATH",
                    first.path
                ),
            ));
        }
    }
    for other in found.iter().filter(|f| f.name == "foreman") {
        checks.push(Check::ok(
            "path.foreman",
            format!(
                "{} is a different program named foreman; foremAIn's command is foremain",
                other.path
            ),
        ));
    }
    checks
}

/// Where a base directory came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirSource {
    /// The `XDG_*` variable.
    Env,
    /// The default under `HOME`.
    Default,
}

/// A resolved XDG base directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseDir {
    /// The variable, for example `XDG_CONFIG_HOME`.
    pub var: &'static str,
    /// The base directory, or `None` when neither the variable nor `HOME` gives one.
    pub path: Option<String>,
    /// Where it came from.
    pub source: DirSource,
    /// The variable was set to a relative path, which the XDG specification says to ignore.
    pub ignored_relative: Option<String>,
}

/// Decide the check for one XDG base directory and foremAIn's directory in it.
pub fn check_base_dir(id: &str, dir: &BaseDir) -> Check {
    let Some(base) = &dir.path else {
        return Check::problem(
            id,
            Status::Fail,
            format!("{} is unset and HOME is unset or relative", dir.var),
            "foremAIn keeps its config and state under these directories",
            format!("set HOME, or set {} to an absolute path", dir.var),
        );
    };
    let own = format!("{base}/foremain");
    let from = match dir.source {
        DirSource::Env => format!("from {}", dir.var),
        DirSource::Default => "default".to_owned(),
    };
    match &dir.ignored_relative {
        Some(rel) => Check::problem(
            id,
            Status::Warn,
            format!(
                "{} is the relative path `{rel}`, ignored; using {own}",
                dir.var
            ),
            "the XDG base directory specification ignores relative paths, so other tools may disagree about where files live",
            format!("set {} to an absolute path, or unset it", dir.var),
        ),
        None => Check::ok(id, format!("{own} ({from})")),
    }
}

/// A class of personal material a home can hold outside foremAIn's scope,
/// and the paths under the home that show it (design 39.8).
pub const HOME_CLASSES: &[(&str, &[&str])] = &[
    (
        "shell history",
        &[
            ".bash_history",
            ".zsh_history",
            ".local/share/fish/fish_history",
            ".python_history",
            ".node_repl_history",
            ".psql_history",
            ".mysql_history",
        ],
    ),
    (
        "cloud credentials",
        &[
            ".aws/credentials",
            ".config/gcloud/application_default_credentials.json",
            ".config/gcloud/credentials.db",
            ".azure/msal_token_cache.json",
            ".azure/accessTokens.json",
        ],
    ),
    ("kubeconfig", &[".kube/config"]),
    ("container registry login", &[".docker/config.json"]),
    ("netrc", &[".netrc"]),
    ("package registry tokens", &[".npmrc", ".pypirc"]),
    ("ssh private key", &[".ssh/id_*"]),
];

/// `config.user`: whether the user config at `path` parses, and which of its
/// top-level keys no area reads. `parsed` is `None` when there is no file.
pub fn check_user_config(
    path: &str,
    parsed: Option<&Result<crate::user_config::UserConfig, String>>,
) -> Check {
    const ID: &str = "config.user";
    match parsed {
        None => Check::ok(ID, format!("no {path}; every setting has its default")),
        Some(Err(e)) => Check::problem(
            ID,
            Status::Fail,
            format!("{path} does not parse: {e}"),
            "commands that read it refuse and exit 1, and hooks and services log it and run with every default, so what you set there is not in force",
            format!(
                "fix the YAML in {path}; each top-level key is a section such as serve:, sessions: or fun:"
            ),
        ),
        Some(Ok(c)) => {
            let unknown = c.unknown();
            if unknown.is_empty() {
                Check::ok(
                    ID,
                    format!("{path} parses; every section is one foremAIn reads"),
                )
            } else {
                Check::problem(
                    ID,
                    Status::Warn,
                    format!(
                        "{path} has keys no part of foremAIn reads: {}",
                        unknown.join(", ")
                    ),
                    "a misspelt section is ignored, so its settings have no effect",
                    format!(
                        "rename or remove them; the sections are {}",
                        crate::user_config::SECTIONS
                            .iter()
                            .map(|(n, _)| *n)
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                )
            }
        }
    }
}
/// The `home.isolation` check: `found` is each class with the paths found
/// for it (relative to the home). A warning by default; a failure when the
/// person or team set `security.isolation: required`.
pub fn check_home_isolation(found: &[(&str, Vec<String>)], required: bool) -> Check {
    const ID: &str = "home.isolation";
    let present: Vec<String> = found
        .iter()
        .filter(|(_, paths)| !paths.is_empty())
        .map(|(class, paths)| format!("{class} ({})", paths.join(", ")))
        .collect();
    if present.is_empty() {
        return Check::ok(
            ID,
            "no shell history, cloud, registry or ssh credentials in this home",
        );
    }
    Check::problem(
        ID,
        if required { Status::Fail } else { Status::Warn },
        format!("this home holds {}", present.join("; ")),
        "agents and foremAIn's readers run as this user and can reach these; team work belongs under an OS user or VM that holds only work credentials (design 39.8)",
        if required {
            "run foremAIn and the agents under a dedicated OS user or VM (docs/setup/machines.md), or remove these files from this user; security.isolation: required is set"
        } else {
            "run foremAIn and the agents under a dedicated OS user or VM (docs/setup/machines.md), or remove these files from this user; set security.isolation: required to make this a failure"
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(major: u32, minor: u32, patch: u32) -> GitVersion {
        GitVersion {
            major,
            minor,
            patch,
        }
    }

    #[test]
    fn parses_git_versions_from_every_vendor() {
        assert_eq!(parse_git_version("git version 2.52.0\n"), Some(v(2, 52, 0)));
        assert_eq!(
            parse_git_version("git version 2.39.3 (Apple Git-146)"),
            Some(v(2, 39, 3))
        );
        assert_eq!(
            parse_git_version("git version 2.45.1.windows.1"),
            Some(v(2, 45, 1))
        );
        assert_eq!(parse_git_version("git version 2.40"), Some(v(2, 40, 0)));
        assert_eq!(parse_git_version("hub version 2.14"), None);
        assert_eq!(parse_git_version(""), None);
    }

    #[test]
    fn git_check_fails_when_missing_old_or_broken() {
        assert_eq!(check_git(&GitProbe::NotFound).status, Status::Fail);
        assert_eq!(
            check_git(&GitProbe::Failed("timed out after 5s".into())).status,
            Status::Fail
        );
        let old = check_git(&GitProbe::Output("git version 2.17.1".into()));
        assert_eq!(old.status, Status::Fail);
        assert!(old.fix.unwrap().contains("2.25.0"));
        assert_eq!(
            check_git(&GitProbe::Output("weird".into())).status,
            Status::Warn
        );
        let good = check_git(&GitProbe::Output("git version 2.52.0".into()));
        assert_eq!(good.status, Status::Ok);
        assert!(good.why.is_none() && good.fix.is_none());
    }

    fn found(name: &str, path: &str) -> Found {
        Found {
            name: name.into(),
            path: path.into(),
            resolved: path.into(),
        }
    }

    #[test]
    fn path_not_on_path_warns_with_export_line() {
        let c = check_path(&[], "/opt/x/foremain", "/opt/x");
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].status, Status::Warn);
        assert!(c[0].fix.as_ref().unwrap().contains("/opt/x:$PATH"));
    }

    #[test]
    fn path_first_is_current_is_ok() {
        let c = check_path(&[found("foremain", "/a/foremain")], "/a/foremain", "/a");
        assert_eq!(c[0].status, Status::Ok);
    }

    #[test]
    fn path_later_copies_warn() {
        let c = check_path(
            &[
                found("foremain", "/a/foremain"),
                found("foremain", "/b/foremain"),
            ],
            "/a/foremain",
            "/a",
        );
        assert_eq!(c[0].status, Status::Warn);
        assert!(c[0].what.contains("/b/foremain"));
    }

    #[test]
    fn path_shadowed_current_fails() {
        let c = check_path(
            &[
                found("foremain", "/a/foremain"),
                found("foremain", "/b/foremain"),
            ],
            "/b/foremain",
            "/b",
        );
        assert_eq!(c[0].status, Status::Fail);
        assert!(c[0].what.contains("/a/foremain shadows"));
    }

    #[test]
    fn path_other_binary_while_running_elsewhere_warns() {
        let c = check_path(
            &[found("foremain", "/a/foremain")],
            "/work/target/debug/foremain",
            "/work/target/debug",
        );
        assert_eq!(c[0].status, Status::Warn);
    }

    #[test]
    fn path_symlink_to_current_counts_as_current() {
        let link = Found {
            name: "foremain".into(),
            path: "/bin/foremain".into(),
            resolved: "/opt/foremain".into(),
        };
        let c = check_path(&[link], "/opt/foremain", "/opt");
        assert_eq!(c[0].status, Status::Ok);
    }

    #[test]
    fn path_foreman_is_reported_not_failed() {
        let c = check_path(
            &[
                found("foreman", "/usr/bin/foreman"),
                found("foremain", "/a/foremain"),
            ],
            "/a/foremain",
            "/a",
        );
        assert_eq!(c.len(), 2);
        assert_eq!(c[1].id, "path.foreman");
        assert_eq!(c[1].status, Status::Ok);
    }

    fn base(path: Option<&str>, source: DirSource, ignored: Option<&str>) -> BaseDir {
        BaseDir {
            var: "XDG_CONFIG_HOME",
            path: path.map(str::to_owned),
            source,
            ignored_relative: ignored.map(str::to_owned),
        }
    }

    #[test]
    fn base_dir_checks() {
        // How a base directory is resolved is foremain_sys::paths::resolve;
        // this decides what doctor says about the result.
        let c = check_base_dir("dirs.config", &base(Some("/x/cfg"), DirSource::Env, None));
        assert_eq!(c.status, Status::Ok);
        assert!(c.what.starts_with("/x/cfg/foremain"));
        let ignored = base(Some("/h/.config"), DirSource::Default, Some("cfg"));
        assert_eq!(check_base_dir("dirs.config", &ignored).status, Status::Warn);
        let none = base(None, DirSource::Default, None);
        assert_eq!(check_base_dir("dirs.config", &none).status, Status::Fail);
    }

    #[test]
    fn report_ok_reflects_failures() {
        let r = DoctorReport::new(vec![check_git(&GitProbe::NotFound)]);
        assert!(!r.ok);
        let json = serde_json::to_value(&r).unwrap();
        assert_eq!(json["schema_version"], 1);
        assert_eq!(json["checks"][0]["status"], "fail");
        let r = DoctorReport::new(vec![check_path(&[], "/a/f", "/a").remove(0)]);
        assert!(r.ok, "a warning is not a failure");
    }

    #[test]
    fn home_isolation_warns_by_class_and_fails_when_required() {
        let none: Vec<(&str, Vec<String>)> = vec![("shell history", vec![])];
        assert_eq!(check_home_isolation(&none, true).status, Status::Ok);
        let some = vec![
            ("shell history", vec![".zsh_history".to_owned()]),
            ("netrc", vec![]),
        ];
        let w = check_home_isolation(&some, false);
        assert_eq!(w.status, Status::Warn);
        assert_eq!(w.what, "this home holds shell history (.zsh_history)");
        assert_eq!(check_home_isolation(&some, true).status, Status::Fail);
    }
}
