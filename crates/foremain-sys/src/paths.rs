//! The XDG base directories (config, state, data, cache) and an
//! application's directory in each, resolved once from an environment
//! snapshot.
//!
//! One rule everywhere: a base variable counts when it is set to an
//! absolute path; otherwise `HOME`, when absolute, joined with the default
//! suffix. A relative value is ignored and reported, never used, so two
//! processes with the same environment always agree on where state lives.

use std::fmt;
use std::path::{Path, PathBuf};

/// foremAIn's directory name under each base directory.
pub const APP: &str = "foremain";

/// One XDG base directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Base {
    /// `XDG_CONFIG_HOME`, default `~/.config`.
    Config,
    /// `XDG_STATE_HOME`, default `~/.local/state`.
    State,
    /// `XDG_DATA_HOME`, default `~/.local/share`.
    Data,
    /// `XDG_CACHE_HOME`, default `~/.cache`.
    Cache,
}

impl Base {
    /// Every base directory.
    pub const ALL: [Base; 4] = [Base::Config, Base::State, Base::Data, Base::Cache];

    /// Its environment variable.
    pub fn var(self) -> &'static str {
        match self {
            Base::Config => "XDG_CONFIG_HOME",
            Base::State => "XDG_STATE_HOME",
            Base::Data => "XDG_DATA_HOME",
            Base::Cache => "XDG_CACHE_HOME",
        }
    }

    /// Its default under `HOME`.
    pub fn default_suffix(self) -> &'static str {
        match self {
            Base::Config => ".config",
            Base::State => ".local/state",
            Base::Data => ".local/share",
            Base::Cache => ".cache",
        }
    }

    fn index(self) -> usize {
        match self {
            Base::Config => 0,
            Base::State => 1,
            Base::Data => 2,
            Base::Cache => 3,
        }
    }
}

/// Where a base directory came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Its variable, set to an absolute path.
    Env,
    /// `HOME` and the default suffix.
    Default,
}

/// A resolved base directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    /// The directory; `None` when neither the variable nor `HOME` is an
    /// absolute path.
    pub path: Option<PathBuf>,
    /// Where it came from.
    pub source: Source,
    /// A relative value the variable held, ignored.
    pub ignored_relative: Option<String>,
}

/// No base directory: neither its variable nor `HOME` is absolute.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathError {
    /// The base directory's variable.
    pub var: &'static str,
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "neither {} nor HOME is an absolute path\nfix: set HOME, or set {} to an absolute path",
            self.var, self.var
        )
    }
}

impl std::error::Error for PathError {}

/// Resolve one base directory from its variable's value and `HOME`.
pub fn resolve(base: Base, value: Option<&str>, home: Option<&str>) -> Resolved {
    let mut ignored_relative = None;
    if let Some(v) = value.filter(|v| !v.is_empty()) {
        if v.starts_with('/') {
            return Resolved {
                path: Some(PathBuf::from(trim_slashes(v))),
                source: Source::Env,
                ignored_relative: None,
            };
        }
        ignored_relative = Some(v.to_owned());
    }
    Resolved {
        path: absolute_home(home).map(|h| h.join(base.default_suffix())),
        source: Source::Default,
        ignored_relative,
    }
}

fn trim_slashes(p: &str) -> &str {
    let t = p.trim_end_matches('/');
    if t.is_empty() { "/" } else { t }
}

fn absolute_home(home: Option<&str>) -> Option<PathBuf> {
    home.filter(|h| h.starts_with('/'))
        .map(|h| PathBuf::from(trim_slashes(h)))
}

/// The base directories of one environment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paths {
    home: Option<PathBuf>,
    bases: [Resolved; 4],
}

impl Paths {
    /// Resolve from a variable lookup (an environment snapshot or a test
    /// map). Empty values count as unset.
    pub fn from_lookup<F>(get: F) -> Self
    where
        F: Fn(&str) -> Option<String>,
    {
        let home = get("HOME").filter(|h| !h.is_empty());
        let bases = Base::ALL.map(|b| resolve(b, get(b.var()).as_deref(), home.as_deref()));
        Paths {
            home: absolute_home(home.as_deref()),
            bases,
        }
    }

    /// Resolve from this process's environment.
    pub fn from_process() -> Self {
        Self::from_lookup(|k| std::env::var(k).ok())
    }

    /// `HOME`, when it is an absolute path.
    pub fn home(&self) -> Option<&Path> {
        self.home.as_deref()
    }

    /// How a base directory resolved (for `foremain doctor`).
    pub fn resolved(&self, base: Base) -> &Resolved {
        &self.bases[base.index()]
    }

    /// A base directory.
    pub fn base(&self, base: Base) -> Result<&Path, PathError> {
        self.resolved(base)
            .path
            .as_deref()
            .ok_or(PathError { var: base.var() })
    }

    /// An application's directory under a base directory.
    pub fn app(&self, base: Base, app: &str) -> Result<PathBuf, PathError> {
        self.base(base).map(|b| b.join(app))
    }

    /// `${XDG_CONFIG_HOME:-~/.config}/foremain`.
    pub fn config(&self) -> Result<PathBuf, PathError> {
        self.app(Base::Config, APP)
    }

    /// `${XDG_STATE_HOME:-~/.local/state}/foremain`.
    pub fn state(&self) -> Result<PathBuf, PathError> {
        self.app(Base::State, APP)
    }

    /// `${XDG_DATA_HOME:-~/.local/share}/foremain`.
    pub fn data(&self) -> Result<PathBuf, PathError> {
        self.app(Base::Data, APP)
    }

    /// `${XDG_CACHE_HOME:-~/.cache}/foremain`.
    pub fn cache(&self) -> Result<PathBuf, PathError> {
        self.app(Base::Cache, APP)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn paths(pairs: &[(&str, &str)]) -> Paths {
        let m: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        Paths::from_lookup(|k| m.get(k).cloned())
    }

    #[test]
    fn absolute_variable_wins_then_home_default() {
        let p = paths(&[("HOME", "/h/"), ("XDG_STATE_HOME", "/s/")]);
        assert_eq!(p.state().unwrap(), PathBuf::from("/s/foremain"));
        assert_eq!(p.config().unwrap(), PathBuf::from("/h/.config/foremain"));
        assert_eq!(p.data().unwrap(), PathBuf::from("/h/.local/share/foremain"));
        assert_eq!(p.cache().unwrap(), PathBuf::from("/h/.cache/foremain"));
        assert_eq!(
            p.app(Base::State, "agent-bus").unwrap(),
            PathBuf::from("/s/agent-bus")
        );
        assert_eq!(p.home(), Some(Path::new("/h")));
        assert_eq!(p.resolved(Base::State).source, Source::Env);
        assert_eq!(p.resolved(Base::Config).source, Source::Default);
    }

    #[test]
    fn relative_values_are_ignored_and_reported() {
        let p = paths(&[("HOME", "/h"), ("XDG_CONFIG_HOME", "rel")]);
        assert_eq!(p.config().unwrap(), PathBuf::from("/h/.config/foremain"));
        assert_eq!(
            p.resolved(Base::Config).ignored_relative.as_deref(),
            Some("rel")
        );

        let p = paths(&[("HOME", "relative-home")]);
        assert_eq!(p.home(), None);
        let e = p.state().unwrap_err();
        assert_eq!(e.var, "XDG_STATE_HOME");
        assert!(e.to_string().contains("fix: set HOME"));

        let p = paths(&[("HOME", ""), ("XDG_STATE_HOME", "")]);
        assert!(p.state().is_err());
        assert_eq!(
            paths(&[("HOME", "/")]).config().unwrap(),
            PathBuf::from("/.config/foremain")
        );
    }
}
