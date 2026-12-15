//! Reading the user config file: `${XDG_CONFIG_HOME:-~/.config}/foremain/config.yaml`,
//! parsed by [`foremain_core::user_config`].

use std::path::{Path, PathBuf};

use foremain_core::refusal::{Code, Refusal};
use foremain_core::user_config::UserConfig;
use foremain_sys::ctx::Vars;
use foremain_sys::paths::Base;

/// The user config these variables name, read from disk.
#[derive(Debug, Clone)]
pub struct Loaded {
    /// The file, when the config directory is known.
    pub path: Option<PathBuf>,
    /// `None` when the file does not exist; `Err` when it cannot be read
    /// or does not parse, naming the file.
    pub config: Option<Result<UserConfig, String>>,
}

impl Loaded {
    /// The config, or the empty config when the file is missing or broken.
    /// Hooks and services use this, after logging [`Loaded::broken`];
    /// commands a person runs use [`Loaded::required`].
    pub fn or_default(&self) -> UserConfig {
        match &self.config {
            Some(Ok(c)) => c.clone(),
            _ => UserConfig::default(),
        }
    }

    /// The config, the empty config when the file is missing, and the
    /// refusal a command prints (naming the file and the error) when it is
    /// broken.
    pub fn required(&self) -> Result<UserConfig, String> {
        match &self.config {
            None => Ok(UserConfig::default()),
            Some(Ok(c)) => Ok(c.clone()),
            Some(Err(e)) => Err(self.refusal(e).to_string()),
        }
    }

    /// Why the file is there and cannot be used, naming it; `None` when it
    /// is missing or parses.
    pub fn broken(&self) -> Option<&str> {
        match &self.config {
            Some(Err(e)) => Some(e.as_str()),
            _ => None,
        }
    }

    /// The same file as a hook or a service reads it: a broken file counts
    /// as missing, so every reader sees the defaults.
    #[must_use]
    pub fn defaulted(&self) -> Loaded {
        Loaded {
            path: self.path.clone(),
            config: self.config.clone().filter(Result::is_ok),
        }
    }

    fn refusal(&self, error: &str) -> Refusal {
        let file = self
            .path
            .as_deref()
            .map_or_else(|| "config.yaml".into(), Path::to_string_lossy);
        Refusal::new(
            Code::BadUserConfig,
            format!("the user config cannot be used: {error}"),
            "a command does not run on defaults in place of the settings the file holds; hooks and services log it and use the defaults",
            format!("fix {file}, or move it aside to run on the defaults"),
        )
    }
}

/// Read the user config these variables name.
pub fn load(vars: &Vars) -> Loaded {
    let path = vars
        .paths()
        .base(Base::Config)
        .ok()
        .map(|d| d.join("foremain/config.yaml"));
    let config = path
        .as_ref()
        .and_then(|p| match std::fs::read_to_string(p) {
            Ok(text) => Some(UserConfig::parse(&text).map_err(|e| format!("{}: {e}", p.display()))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => Some(Err(format!("{}: {e}", p.display()))),
        });
    Loaded { path, config }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_broken_and_good_files() {
        let d = tempfile::tempdir().unwrap();
        let vars = Vars::from_pairs([("HOME", d.path().to_str().unwrap())]);
        let l = load(&vars);
        assert!(l.config.is_none());
        assert_eq!(l.required().unwrap(), UserConfig::default());
        let dir = d.path().join(".config/foremain");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.yaml"), "serve: [unclosed").unwrap();
        let l = load(&vars);
        let file = dir.join("config.yaml");
        let refusal = l.required().unwrap_err();
        assert!(
            refusal.starts_with(&format!(
                "the user config cannot be used: {}: ",
                file.display()
            )) && refusal.contains(&format!(
                "\n  fix: fix {}, or move it aside to run on the defaults",
                file.display()
            )),
            "{refusal}"
        );
        assert!(l.broken().unwrap().starts_with(&file.display().to_string()));
        assert_eq!(l.or_default(), UserConfig::default());
        assert!(l.defaulted().broken().is_none());
        assert_eq!(l.defaulted().required().unwrap(), UserConfig::default());
        std::fs::write(dir.join("config.yaml"), "fun:\n  max_tier: mild\n").unwrap();
        assert!(load(&vars).required().unwrap().section("fun").is_some());
    }
}
