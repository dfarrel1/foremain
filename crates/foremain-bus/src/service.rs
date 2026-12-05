//! `foremain bus service`: the user unit that runs `abusd`, a launchd agent
//! on macOS and a systemd user unit on Linux. The names are neutral
//! (`foremain.abusd`, `foremain-abusd.service`) and the unit runs as the
//! person, never as root.

use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::env::Env;

/// The launchd label.
pub const LAUNCHD_LABEL: &str = "foremain.abusd";
/// The systemd user unit name.
pub const SYSTEMD_UNIT: &str = "foremain-abusd.service";

/// Which service manager a unit is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Manager {
    /// macOS launchd, a per-user agent.
    Launchd,
    /// Linux systemd, a user unit.
    Systemd,
}

impl Manager {
    /// The manager of the computer this runs on, `None` where neither exists.
    pub fn current() -> Option<Manager> {
        if cfg!(target_os = "macos") {
            Some(Manager::Launchd)
        } else if cfg!(target_os = "linux") {
            Some(Manager::Systemd)
        } else {
            None
        }
    }
}

/// A unit file to write, and the commands that start, stop and inspect it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unit {
    /// The manager.
    pub manager: Manager,
    /// Where the unit file goes.
    pub path: PathBuf,
    /// Its text.
    pub text: String,
    /// Where `abusd` writes its log.
    pub log: PathBuf,
    /// Commands that load and start it, as argv lists.
    pub start: Vec<Vec<String>>,
    /// Commands that stop and unload it.
    pub stop: Vec<Vec<String>>,
    /// A command whose success means the unit is running.
    pub status: Vec<String>,
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Quote one systemd `ExecStart` or `Environment` word.
fn sd_quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The variables passed through to the daemon, so it uses the same bus
/// directories as the person's shell.
fn passed_env(env: &Env) -> Vec<(&'static str, String)> {
    ["XDG_CONFIG_HOME", "XDG_STATE_HOME"]
        .into_iter()
        .filter_map(|k| env.get(k).map(|v| (k, v.to_string())))
        .collect()
}

/// The unit for `abusd` at `abusd`, for user `uid`.
pub fn unit(env: &Env, manager: Manager, abusd: &Path, uid: &str) -> Result<Unit> {
    let home = env.home()?;
    let state = match env.get("XDG_STATE_HOME") {
        Some(s) => PathBuf::from(s),
        None => home.join(".local").join("state"),
    };
    let log = state.join("foremain").join("abusd.log");
    let bin = abusd.to_string_lossy();
    Ok(match manager {
        Manager::Launchd => {
            let mut envs = String::new();
            for (k, v) in passed_env(env) {
                envs.push_str(&format!(
                    "\t\t<key>{k}</key>\n\t\t<string>{}</string>\n",
                    xml(&v)
                ));
            }
            let env_block = if envs.is_empty() {
                String::new()
            } else {
                format!("\t<key>EnvironmentVariables</key>\n\t<dict>\n{envs}\t</dict>\n")
            };
            let text = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n\t<key>Label</key>\n\t<string>{LAUNCHD_LABEL}</string>\n\t<key>ProgramArguments</key>\n\t<array>\n\t\t<string>{}</string>\n\t\t<string>run</string>\n\t</array>\n{env_block}\t<key>RunAtLoad</key>\n\t<true/>\n\t<key>KeepAlive</key>\n\t<dict>\n\t\t<key>SuccessfulExit</key>\n\t\t<false/>\n\t</dict>\n\t<key>ThrottleInterval</key>\n\t<integer>10</integer>\n\t<key>StandardErrorPath</key>\n\t<string>{}</string>\n</dict>\n</plist>\n", // no-personal: allow (the plist DTD URL)
                xml(&bin),
                xml(&log.to_string_lossy())
            );
            let path = home
                .join("Library")
                .join("LaunchAgents")
                .join(format!("{LAUNCHD_LABEL}.plist"));
            let domain = format!("gui/{uid}");
            Unit {
                manager,
                start: vec![vec![
                    "launchctl".into(),
                    "bootstrap".into(),
                    domain.clone(),
                    path.to_string_lossy().into_owned(),
                ]],
                stop: vec![vec![
                    "launchctl".into(),
                    "bootout".into(),
                    format!("{domain}/{LAUNCHD_LABEL}"),
                ]],
                status: vec![
                    "launchctl".into(),
                    "print".into(),
                    format!("{domain}/{LAUNCHD_LABEL}"),
                ],
                path,
                text,
                log,
            }
        }
        Manager::Systemd => {
            let mut envs = String::new();
            for (k, v) in passed_env(env) {
                envs.push_str(&format!("Environment={}\n", sd_quote(&format!("{k}={v}"))));
            }
            let text = format!(
                "[Unit]\nDescription=foremAIn agent bus daemon (abusd)\nAfter=network-online.target\nWants=network-online.target\n\n[Service]\nExecStart={} run\n{envs}Restart=on-failure\nRestartSec=10\nStandardError=append:{}\n\n[Install]\nWantedBy=default.target\n",
                sd_quote(&bin),
                log.to_string_lossy()
            );
            let config = match env.get("XDG_CONFIG_HOME") {
                Some(c) => PathBuf::from(c),
                None => home.join(".config"),
            };
            let sc = |args: &[&str]| -> Vec<String> {
                std::iter::once("systemctl")
                    .chain(std::iter::once("--user"))
                    .chain(args.iter().copied())
                    .map(String::from)
                    .collect()
            };
            Unit {
                manager,
                path: config.join("systemd").join("user").join(SYSTEMD_UNIT),
                text,
                log,
                start: vec![
                    sc(&["daemon-reload"]),
                    sc(&["enable", "--now", SYSTEMD_UNIT]),
                ],
                stop: vec![sc(&["disable", "--now", SYSTEMD_UNIT])],
                status: sc(&["is-active", "--quiet", SYSTEMD_UNIT]),
            }
        }
    })
}

/// Other unit files on this computer that look like they run `abusd`: a
/// hand-written unit that would fight the new one for the same port.
pub fn other_units(env: &Env, manager: Manager) -> Vec<PathBuf> {
    let Ok(home) = env.home() else { return vec![] };
    let (dir, ours) = match manager {
        Manager::Launchd => (
            home.join("Library").join("LaunchAgents"),
            format!("{LAUNCHD_LABEL}.plist"),
        ),
        Manager::Systemd => (
            env.get("XDG_CONFIG_HOME")
                .map_or_else(|| home.join(".config"), PathBuf::from)
                .join("systemd")
                .join("user"),
            SYSTEMD_UNIT.to_string(),
        ),
    };
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return vec![];
    };
    let mut v: Vec<PathBuf> = rd
        .flatten()
        .filter(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n != ours && n.contains("abusd")
        })
        .map(|e| e.path())
        .collect();
    v.sort();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(home: &str) -> Env {
        Env::from_pairs([("HOME", home)])
    }

    #[test]
    fn launchd_unit_is_neutral_and_escaped() {
        let u = unit(
            &env("/h"),
            Manager::Launchd,
            Path::new("/opt/a&b/abusd"),
            "501",
        )
        .unwrap();
        assert_eq!(
            u.path,
            Path::new("/h/Library/LaunchAgents/foremain.abusd.plist")
        );
        assert!(u.text.contains("<string>foremain.abusd</string>"));
        assert!(
            u.text
                .contains("<string>/opt/a&amp;b/abusd</string>\n\t\t<string>run</string>")
        );
        assert!(u.text.contains("/h/.local/state/foremain/abusd.log"));
        assert!(!u.text.contains("EnvironmentVariables"));
        assert_eq!(u.start[0][..3], ["launchctl", "bootstrap", "gui/501"]);
        assert_eq!(u.stop[0][2], "gui/501/foremain.abusd");
    }

    #[test]
    fn systemd_unit_passes_xdg_dirs() {
        let mut e = env("/h");
        e.set("XDG_CONFIG_HOME", "/c");
        e.set("XDG_STATE_HOME", "/s");
        let u = unit(&e, Manager::Systemd, Path::new("/bin/abusd"), "1000").unwrap();
        assert_eq!(u.path, Path::new("/c/systemd/user/foremain-abusd.service"));
        assert!(u.text.contains("ExecStart=\"/bin/abusd\" run\n"));
        assert!(u.text.contains("Environment=\"XDG_CONFIG_HOME=/c\"\n"));
        assert!(
            u.text
                .contains("StandardError=append:/s/foremain/abusd.log")
        );
        assert_eq!(
            u.start[1],
            ["systemctl", "--user", "enable", "--now", SYSTEMD_UNIT]
        );
    }

    #[test]
    fn other_units_are_found() {
        let d = tempfile::tempdir().unwrap();
        let la = d.path().join("Library/LaunchAgents");
        std::fs::create_dir_all(&la).unwrap();
        std::fs::write(la.join("example.abusd.plist"), "x").unwrap();
        std::fs::write(la.join("foremain.abusd.plist"), "x").unwrap();
        std::fs::write(la.join("other.plist"), "x").unwrap();
        let found = other_units(&env(&d.path().to_string_lossy()), Manager::Launchd);
        assert_eq!(found, vec![la.join("example.abusd.plist")]);
    }
}
