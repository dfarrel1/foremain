//! The user units foremAIn runs: abusd, the session keeper, the phone page
//! (`serve`) and the resource watch. Each is a launchd agent on macOS and a
//! systemd user unit on Linux, runs as the person and never as root, and is
//! restarted when it fails. This is the one generator of their unit files;
//! the commands that install them gather the facts (home, config directory,
//! user id, environment) and call [`unit`].

use std::path::{Path, PathBuf};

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

/// One service and what its unit says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Service {
    /// The short name, which every unit file name of this service contains,
    /// including ones written by hand.
    pub name: &'static str,
    /// The launchd label; the agent file is `<label>.plist`.
    pub label: &'static str,
    /// The systemd user unit's file name.
    pub systemd: &'static str,
    /// Arguments after the program.
    pub args: &'static [&'static str],
    /// The systemd description.
    pub description: &'static str,
    /// The systemd unit waits for the network.
    pub after_network: bool,
    /// Seconds between restarts (systemd `RestartSec`, launchd
    /// `ThrottleInterval`).
    pub restart_secs: u32,
    /// Environment variables passed through when set, so the service uses
    /// the same directories as the person's shell.
    pub env: &'static [&'static str],
}

/// The agent bus daemon, `abusd run`.
pub const ABUSD: Service = Service {
    name: "abusd",
    label: "foremain.abusd",
    systemd: "foremain-abusd.service",
    args: &["run"],
    description: "foremAIn agent bus daemon (abusd)",
    after_network: true,
    restart_secs: 10,
    env: &["XDG_CONFIG_HOME", "XDG_STATE_HOME"],
};

/// The session keeper, `foremain sessions keeper run`.
pub const KEEPER: Service = Service {
    name: "sessions-keeper",
    label: "foremain.sessions-keeper",
    systemd: "foremain-sessions-keeper.service",
    args: &["sessions", "keeper", "run"],
    description: "foremAIn session keeper (tab names, opt-in Overwatch, session summaries)",
    after_network: false,
    restart_secs: 30,
    env: &["XDG_CONFIG_HOME", "XDG_STATE_HOME", "PATH"],
};

/// The phone page, `foremain serve`.
pub const SERVE: Service = Service {
    name: "serve",
    label: "foremain.serve",
    systemd: "foremain-serve.service",
    args: &["serve"],
    description: "foremAIn phone page (foremain serve)",
    after_network: false,
    restart_secs: 30,
    env: &["XDG_CONFIG_HOME", "XDG_STATE_HOME", "PATH"],
};

/// The resource watch, `foremain peripheral resources watch`.
pub const RESOURCES_WATCH: Service = Service {
    name: "resources-watch",
    label: "foremain.resources-watch",
    systemd: "foremain-resources-watch.service",
    args: &["peripheral", "resources", "watch"],
    description: "foremAIn resource watch (headroom warnings, build machine readings)",
    after_network: false,
    restart_secs: 30,
    env: &["XDG_CONFIG_HOME", "XDG_STATE_HOME", "PATH"],
};

/// Every service foremAIn installs.
pub const ALL: [Service; 4] = [ABUSD, KEEPER, SERVE, RESOURCES_WATCH];

/// A unit file to write, and the commands that start, stop and inspect it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unit {
    /// The manager.
    pub manager: Manager,
    /// Where the unit file goes.
    pub path: PathBuf,
    /// Its text.
    pub text: String,
    /// Where the service writes its standard error.
    pub log: PathBuf,
    /// Commands that load and start it, as argv lists.
    pub start: Vec<Vec<String>>,
    /// Commands that stop and unload it.
    pub stop: Vec<Vec<String>>,
    /// A command whose success means the unit is running.
    pub status: Vec<String>,
}

/// The facts a unit depends on, gathered by the caller.
#[derive(Debug, Clone)]
pub struct Place<'a> {
    /// The person's home directory (launchd agents live under it).
    pub home: &'a Path,
    /// The config directory systemd user units live under.
    pub config: &'a Path,
    /// The person's numeric user id (the launchd domain).
    pub uid: &'a str,
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// A systemd argument: bare when it needs no quoting.
fn sd_arg(s: &str) -> String {
    if !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./:=".contains(c))
    {
        s.to_owned()
    } else {
        sd_quote(s)
    }
}

/// Quote one systemd `ExecStart` or `Environment` word.
fn sd_quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The unit that runs `program` as `svc` under `manager`, writing standard
/// error to `log`. `env` answers the variables in `svc.env`.
#[allow(clippy::format_collect)]
pub fn unit(
    svc: &Service,
    manager: Manager,
    program: &Path,
    log: PathBuf,
    place: &Place<'_>,
    env: impl Fn(&str) -> Option<String>,
) -> Unit {
    let passed: Vec<(&str, String)> = svc
        .env
        .iter()
        .filter_map(|k| env(k).map(|v| (*k, v)))
        .collect();
    let bin = program.display().to_string();
    let label = svc.label;
    match manager {
        Manager::Launchd => {
            let envs: String = passed
                .iter()
                .map(|(k, v)| format!("\t\t<key>{k}</key>\n\t\t<string>{}</string>\n", xml(v)))
                .collect();
            let env_block = if envs.is_empty() {
                String::new()
            } else {
                format!("\t<key>EnvironmentVariables</key>\n\t<dict>\n{envs}\t</dict>\n")
            };
            let text = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\">\n<dict>\n\t<key>Label</key>\n\t<string>{}</string>\n\t<key>ProgramArguments</key>\n\t<array>\n\t\t<string>{}</string>\n{}\t</array>\n{env_block}\t<key>RunAtLoad</key>\n\t<true/>\n\t<key>KeepAlive</key>\n\t<dict>\n\t\t<key>SuccessfulExit</key>\n\t\t<false/>\n\t</dict>\n\t<key>ThrottleInterval</key>\n\t<integer>{}</integer>\n\t<key>StandardErrorPath</key>\n\t<string>{}</string>\n</dict>\n</plist>\n", // no-personal: allow (the plist DTD URL)
                xml(label),
                xml(&bin),
                svc.args
                    .iter()
                    .map(|a| format!("\t\t<string>{}</string>\n", xml(a)))
                    .collect::<String>(),
                svc.restart_secs,
                xml(&log.display().to_string())
            );
            let domain = format!("gui/{}", place.uid);
            let path = place
                .home
                .join("Library/LaunchAgents")
                .join(format!("{label}.plist"));
            Unit {
                manager,
                start: vec![vec![
                    "launchctl".into(),
                    "bootstrap".into(),
                    domain.clone(),
                    path.display().to_string(),
                ]],
                stop: vec![vec![
                    "launchctl".into(),
                    "bootout".into(),
                    format!("{domain}/{label}"),
                ]],
                status: vec![
                    "launchctl".into(),
                    "print".into(),
                    format!("{domain}/{label}"),
                ],
                path,
                text,
                log,
            }
        }
        Manager::Systemd => {
            let envs: String = passed
                .iter()
                .map(|(k, v)| format!("Environment={}\n", sd_quote(&format!("{k}={v}"))))
                .collect();
            let network = if svc.after_network {
                "After=network-online.target\nWants=network-online.target\n"
            } else {
                ""
            };
            let text = format!(
                "[Unit]\nDescription={}\n{network}\n[Service]\nExecStart={} {}\n{envs}Restart=on-failure\nRestartSec={}\nStandardError=append:{}\n\n[Install]\nWantedBy=default.target\n",
                svc.description,
                sd_quote(&bin),
                svc.args
                    .iter()
                    .map(|a| sd_arg(a))
                    .collect::<Vec<_>>()
                    .join(" "),
                svc.restart_secs,
                log.display()
            );
            let systemd = svc.systemd;
            let sc = |a: &[&str]| -> Vec<String> {
                ["systemctl", "--user"]
                    .iter()
                    .chain(a.iter())
                    .map(|s| (*s).to_owned())
                    .collect()
            };
            Unit {
                manager,
                path: place.config.join("systemd/user").join(systemd),
                text,
                log,
                start: vec![sc(&["daemon-reload"]), sc(&["enable", "--now", systemd])],
                stop: vec![sc(&["disable", "--now", systemd])],
                status: sc(&["is-active", "--quiet", systemd]),
            }
        }
    }
}

/// Other unit files in `place` whose names contain `svc.name`: a
/// hand-written unit that would fight foremAIn's own for the same resource.
pub fn other_units(svc: &Service, manager: Manager, place: &Place<'_>) -> Vec<PathBuf> {
    let (dir, ours) = match manager {
        Manager::Launchd => (
            place.home.join("Library/LaunchAgents"),
            format!("{}.plist", svc.label),
        ),
        Manager::Systemd => (place.config.join("systemd/user"), svc.systemd.to_owned()),
    };
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return vec![];
    };
    let mut v: Vec<PathBuf> = rd
        .flatten()
        .filter(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n != ours && n.contains(svc.name)
        })
        .map(|e| e.path())
        .collect();
    v.sort();
    v
}

/// A shell script that restarts whichever unit of `svc` is installed, the
/// foremAIn one or a hand-written one: the first systemd user unit, then the
/// first launchd agent, whose name contains `svc.name`. It runs here or over
/// ssh on another computer, so it reads the directories from the shell.
pub fn restart_script(svc: &Service) -> String {
    let n = svc.name;
    format!(
        r#"for f in "${{XDG_CONFIG_HOME:-$HOME/.config}}"/systemd/user/*{n}*.service; do [ -e "$f" ] || continue; u=$(basename "$f"); systemctl --user restart "$u" && echo "restarted $u (systemd)" && exit 0; done; for f in "$HOME"/Library/LaunchAgents/*{n}*.plist; do [ -e "$f" ] || continue; l=$(basename "$f" .plist); launchctl kickstart -k "gui/$(id -u)/$l" && echo "restarted $l (launchd)" && exit 0; done; echo "no {n} unit installed" >&2; exit 1"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place<'a>(home: &'a Path, config: &'a Path) -> Place<'a> {
        Place {
            home,
            config,
            uid: "501",
        }
    }

    #[test]
    fn launchd_unit_is_neutral_and_escaped() {
        let (h, c) = (Path::new("/h"), Path::new("/h/.config"));
        let u = unit(
            &ABUSD,
            Manager::Launchd,
            Path::new("/opt/a&b/abusd"),
            PathBuf::from("/h/.local/state/foremain/abusd.log"),
            &place(h, c),
            |_| None,
        );
        assert_eq!(
            u.path,
            Path::new("/h/Library/LaunchAgents/foremain.abusd.plist")
        );
        assert!(u.text.contains("<string>foremain.abusd</string>"));
        assert!(
            u.text
                .contains("<string>/opt/a&amp;b/abusd</string>\n\t\t<string>run</string>")
        );
        assert!(!u.text.contains("EnvironmentVariables"));
        assert_eq!(u.start[0][..3], ["launchctl", "bootstrap", "gui/501"]);
        assert_eq!(u.stop[0][2], "gui/501/foremain.abusd");
    }

    #[test]
    fn systemd_unit_passes_only_its_variables() {
        let (h, c) = (Path::new("/h"), Path::new("/c"));
        let get = |k: &str| Some(format!("/{}", k.to_lowercase()));
        let a = unit(
            &ABUSD,
            Manager::Systemd,
            Path::new("/bin/abusd"),
            PathBuf::from("/s/foremain/abusd.log"),
            &place(h, c),
            get,
        );
        assert_eq!(a.path, Path::new("/c/systemd/user/foremain-abusd.service"));
        assert!(a.text.contains("ExecStart=\"/bin/abusd\" run\n"));
        assert!(a.text.contains("After=network-online.target\n"));
        assert!(!a.text.contains("Environment=\"PATH="));
        let k = unit(
            &KEEPER,
            Manager::Systemd,
            Path::new("/bin/f m"),
            PathBuf::from("/s/k.log"),
            &place(h, c),
            get,
        );
        assert!(
            k.text
                .contains("ExecStart=\"/bin/f m\" sessions keeper run\n")
        );
        assert!(k.text.contains("Environment=\"PATH=/path\"\n"));
        assert!(!k.text.contains("network-online"));
        assert_eq!(
            k.start[1],
            ["systemctl", "--user", "enable", "--now", KEEPER.systemd]
        );
    }

    #[test]
    fn names_are_distinct_and_neutral() {
        for (i, a) in ALL.iter().enumerate() {
            assert!(a.label.starts_with("foremain."));
            assert!(a.systemd.starts_with("foremain-") && a.systemd.ends_with(".service"));
            assert!(a.label.contains(a.name) && a.systemd.contains(a.name));
            for b in &ALL[i + 1..] {
                assert!(!a.label.contains(b.name) && !b.label.contains(a.name));
            }
        }
    }

    #[test]
    fn other_units_are_found() {
        let d = tempfile::tempdir().unwrap();
        let la = d.path().join("Library/LaunchAgents");
        std::fs::create_dir_all(&la).unwrap();
        std::fs::write(la.join("example.abusd.plist"), "x").unwrap();
        std::fs::write(la.join("foremain.abusd.plist"), "x").unwrap();
        std::fs::write(la.join("other.plist"), "x").unwrap();
        let found = other_units(&ABUSD, Manager::Launchd, &place(d.path(), d.path()));
        assert_eq!(found, vec![la.join("example.abusd.plist")]);
    }

    #[test]
    fn restart_script_is_unchanged() {
        assert_eq!(
            restart_script(&ABUSD),
            r#"for f in "${XDG_CONFIG_HOME:-$HOME/.config}"/systemd/user/*abusd*.service; do [ -e "$f" ] || continue; u=$(basename "$f"); systemctl --user restart "$u" && echo "restarted $u (systemd)" && exit 0; done; for f in "$HOME"/Library/LaunchAgents/*abusd*.plist; do [ -e "$f" ] || continue; l=$(basename "$f" .plist); launchctl kickstart -k "gui/$(id -u)/$l" && echo "restarted $l (launchd)" && exit 0; done; echo "no abusd unit installed" >&2; exit 1"#
        );
    }
}
