//! Terminal openers behind one trait (design 8.1): iTerm2 and `WezTerm` on
//! macOS, tmux on Linux (and anywhere tmux runs). Each opens one named tab
//! per launcher script. None of them changes a terminal's global
//! preferences (design 13.1).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// One tab to open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tab {
    /// The launcher script it runs.
    pub script: PathBuf,
    /// Its name.
    pub name: String,
}

/// A terminal that can open named tabs.
pub trait Terminal {
    /// Its name (`iterm`, `wezterm`, `tmux`).
    fn name(&self) -> &'static str;
    /// Open each tab, staggered so each resume has time to read its
    /// transcript.
    fn open(&self, tabs: &[Tab]) -> Result<(), String>;
    /// Put recorded names back on tabs a harness renamed; how many changed.
    fn keep_names(&self, _names: &BTreeMap<String, String>) -> usize {
        0
    }
    /// Bring the tab named `name` to the front.
    fn focus(&self, _name: &str) -> Result<(), String> {
        Err(format!("{} cannot focus a tab by name", self.name()))
    }
    /// Bring the tab whose terminal device is `tty` (`/dev/ttys003`) to the
    /// front: for a session whose tab nobody named.
    fn focus_tty(&self, _tty: &str) -> Result<(), String> {
        Err(format!(
            "{} cannot focus a tab by its terminal",
            self.name()
        ))
    }
    /// Whether a tab with this name exists, when the terminal can tell.
    fn has_tab(&self, _name: &str) -> Option<bool> {
        None
    }
}

const STAGGER: Duration = Duration::from_secs(4);
const OSA_TIMEOUT: Duration = Duration::from_secs(60);

fn run(prog: &str, args: &[&str]) -> Result<String, String> {
    match foremain_git::run(prog, args.iter().copied(), None, OSA_TIMEOUT) {
        foremain_git::Outcome::Success(o) => Ok(o.stdout),
        other => Err(crate::tools::common::describe(prog, &other)),
    }
}

/// An `AppleScript` string literal.
pub fn osa_str(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// iTerm2, through `AppleScript`. Tabs use a dynamic profile foremAIn owns
/// (`foremain-session.json`), with title setting and triggers off so the tab
/// keeps its name; nothing in iTerm2's own preferences is changed.
#[derive(Debug)]
pub struct Iterm {
    /// `~/Library/Application Support/iTerm2/DynamicProfiles`.
    pub profiles_dir: PathBuf,
}

/// The profile name foremAIn's tabs use.
pub const ITERM_PROFILE: &str = "foremain-session";

const LIST_TABS: &str = "tell application \"iTerm2\"\nset out to \"\"\nrepeat with w in windows\nrepeat with t in tabs of w\nset s to current session of t\nset out to out & (id of s) & (ASCII character 9) & (tty of s) & (ASCII character 9) & (name of s) & (ASCII character 10)\nend repeat\nend repeat\nreturn out\nend tell";

impl Iterm {
    /// The real profile directory.
    pub fn new(home: &Path) -> Iterm {
        Iterm {
            profiles_dir: home.join("Library/Application Support/iTerm2/DynamicProfiles"),
        }
    }

    fn ensure(&self) -> Result<(), String> {
        if !Path::new("/Applications/iTerm.app").is_dir() {
            return Err("iTerm2 is not installed\nfix: install iTerm2, or pass --terminal wezterm or --terminal tmux".into());
        }
        let profile = serde_json::json!({"Profiles": [{
            "Name": ITERM_PROFILE, "Guid": ITERM_PROFILE,
            "Allow Title Setting": false, "Title Components": 1, "Triggers": []
        }]});
        crate::hook::state::write_private(
            &self.profiles_dir.join("foremain-session.json"),
            serde_json::to_string_pretty(&profile)
                .unwrap_or_default()
                .as_bytes(),
        )
        .map_err(|e| format!("write the iTerm2 profile: {e}"))?;
        // A never-launched iTerm2 has no AppleScript dictionary yet.
        run("open", &["-a", "iTerm"])?;
        std::thread::sleep(STAGGER);
        Ok(())
    }

    fn tabs() -> Vec<(String, String, String)> {
        run("osascript", &["-e", LIST_TABS])
            .unwrap_or_default()
            .lines()
            .filter_map(|l| {
                let p: Vec<&str> = l.split('\t').collect();
                (p.len() >= 3)
                    .then(|| (p[0].to_owned(), p[1].replace("/dev/", ""), p[2].to_owned()))
            })
            .collect()
    }
}

/// The `AppleScript` that opens `tabs` in iTerm2's front window (or a new one).
pub fn iterm_script(tabs: &[Tab]) -> String {
    let cmd = |t: &Tab| osa_str(&format!("/bin/bash -l {}", t.script.display()));
    let mut l = vec![
        "tell application \"iTerm2\"".to_owned(),
        "activate".into(),
        "if (count of windows) is 0 then".into(),
        format!(
            "set w to (create window with profile \"{ITERM_PROFILE}\" command {})",
            cmd(&tabs[0])
        ),
        format!(
            "tell current session of w to set name to {}",
            osa_str(&tabs[0].name)
        ),
        "set rest to 2".into(),
        "else".into(),
        "set w to current window".into(),
        "set rest to 1".into(),
        "end if".into(),
        "delay 4".into(),
    ];
    for (i, t) in tabs.iter().enumerate() {
        l.push(format!("if {} >= rest then", i + 1));
        l.push(format!(
            "tell w to set t to (create tab with profile \"{ITERM_PROFILE}\" command {})",
            cmd(t)
        ));
        l.push(format!(
            "tell current session of t to set name to {}",
            osa_str(&t.name)
        ));
        l.push("delay 4".into());
        l.push("end if".into());
    }
    l.push("end tell".into());
    l.join("\n")
}

impl Terminal for Iterm {
    fn name(&self) -> &'static str {
        "iterm"
    }

    fn open(&self, tabs: &[Tab]) -> Result<(), String> {
        if tabs.is_empty() {
            return Ok(());
        }
        self.ensure()?;
        run("osascript", &["-e", &iterm_script(tabs)]).map(|_| ())
    }

    fn keep_names(&self, names: &BTreeMap<String, String>) -> usize {
        if names.is_empty() {
            return 0;
        }
        let mut fixed = 0;
        for (id, tty, current) in Self::tabs() {
            let ps = run("ps", &["-t", &tty, "-o", "command="]).unwrap_or_default();
            let want = ps.lines().find_map(|l| {
                let w: Vec<&str> = l.split_whitespace().collect();
                w.windows(2)
                    .find(|p| matches!(p[0], "--resume" | "resume" | "--name"))
                    .and_then(|p| names.get(p[1]))
            });
            if let Some(want) = want
                && *want != current
            {
                let script = format!(
                    "tell application \"iTerm2\" to repeat with w in windows\nrepeat with t in tabs of w\nif id of current session of t is {} then set name of current session of t to {}\nend repeat\nend repeat",
                    osa_str(&id),
                    osa_str(want)
                );
                if run("osascript", &["-e", &script]).is_ok() {
                    fixed += 1;
                }
            }
        }
        fixed
    }

    fn focus(&self, name: &str) -> Result<(), String> {
        let script = format!(
            "tell application \"iTerm2\"\nactivate\nrepeat with w in windows\nrepeat with t in tabs of w\nif name of current session of t is {} then\nselect w\nselect t\nreturn\nend if\nend repeat\nend repeat\nend tell",
            osa_str(name)
        );
        run("osascript", &["-e", &script]).map(|_| ())
    }

    fn focus_tty(&self, tty: &str) -> Result<(), String> {
        let script = format!(
            "tell application \"iTerm2\"\nactivate\nrepeat with w in windows\nrepeat with t in tabs of w\nrepeat with s in sessions of t\nif tty of s is {} then\nselect w\nselect t\nselect s\nreturn\nend if\nend repeat\nend repeat\nend repeat\nend tell",
            osa_str(tty)
        );
        run("osascript", &["-e", &script]).map(|_| ())
    }

    fn has_tab(&self, name: &str) -> Option<bool> {
        Some(Self::tabs().iter().any(|(_, _, n)| n.contains(name)))
    }
}

/// `WezTerm`, through `wezterm cli`.
#[derive(Debug)]
pub struct Wezterm;

impl Terminal for Wezterm {
    fn name(&self) -> &'static str {
        "wezterm"
    }

    fn open(&self, tabs: &[Tab]) -> Result<(), String> {
        for t in tabs {
            let script = t.script.display().to_string();
            let pane = run(
                "wezterm",
                &["cli", "spawn", "--", "/bin/bash", "-l", &script],
            )?;
            let pane = pane.trim();
            if !pane.is_empty() {
                let _ = run(
                    "wezterm",
                    &["cli", "set-tab-title", "--pane-id", pane, &t.name],
                );
            }
            std::thread::sleep(STAGGER);
        }
        Ok(())
    }
}

/// tmux: one window per tab in the session `foremain` (created detached when
/// absent), or in the current session when run inside tmux.
#[derive(Debug)]
pub struct Tmux {
    /// Inside a tmux client already.
    pub inside: bool,
}

/// The tmux session foremAIn opens windows in when not inside tmux.
pub const TMUX_SESSION: &str = "foremain";

/// The tmux argv lists that open `tabs`.
pub fn tmux_commands(tabs: &[Tab], inside: bool, session_exists: bool) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    for (i, t) in tabs.iter().enumerate() {
        let script = t.script.display().to_string();
        let mut v: Vec<String> = if !inside && !session_exists && i == 0 {
            vec![
                "new-session".into(),
                "-d".into(),
                "-s".into(),
                TMUX_SESSION.into(),
                "-n".into(),
                t.name.clone(),
            ]
        } else if inside {
            vec!["new-window".into(), "-n".into(), t.name.clone()]
        } else {
            vec![
                "new-window".into(),
                "-t".into(),
                format!("{TMUX_SESSION}:"),
                "-n".into(),
                t.name.clone(),
            ]
        };
        v.extend(["/bin/bash".into(), "-l".into(), script]);
        out.push(v);
        // Keep the name: tmux renames windows after their program otherwise.
        out.push(vec![
            "set-window-option".into(),
            "-t".into(),
            if inside {
                t.name.clone()
            } else {
                format!("{TMUX_SESSION}:{}", t.name)
            },
            "automatic-rename".into(),
            "off".into(),
        ]);
    }
    out
}

impl Terminal for Tmux {
    fn name(&self) -> &'static str {
        "tmux"
    }

    fn open(&self, tabs: &[Tab]) -> Result<(), String> {
        let exists = run("tmux", &["has-session", "-t", TMUX_SESSION]).is_ok();
        for (n, argv) in tmux_commands(tabs, self.inside, exists)
            .into_iter()
            .enumerate()
        {
            let args: Vec<&str> = argv.iter().map(String::as_str).collect();
            run("tmux", &args)?;
            if n % 2 == 1 {
                std::thread::sleep(STAGGER);
            }
        }
        if !self.inside {
            eprintln!("opened in tmux session '{TMUX_SESSION}': tmux attach -t {TMUX_SESSION}");
        }
        Ok(())
    }

    fn has_tab(&self, name: &str) -> Option<bool> {
        let out = run("tmux", &["list-windows", "-a", "-F", "#{window_name}"]).ok()?;
        Some(out.lines().any(|l| l == name))
    }
}

/// Pick a terminal: the flag, then `sessions.terminal`, then iTerm2 where it
/// is installed on macOS, `WezTerm` on macOS otherwise, tmux elsewhere.
pub fn pick(
    flag: Option<&str>,
    config: Option<&str>,
    home: &Path,
    in_tmux: bool,
) -> Result<Box<dyn Terminal>, String> {
    let want = flag.or(config).map_or_else(
        || {
            if cfg!(target_os = "macos") {
                if Path::new("/Applications/iTerm.app").is_dir() {
                    "iterm".into()
                } else {
                    "wezterm".into()
                }
            } else {
                "tmux".into()
            }
        },
        str::to_owned,
    );
    match want.as_str() {
        "iterm" | "iterm2" if cfg!(target_os = "macos") => Ok(Box::new(Iterm::new(home))),
        "iterm" | "iterm2" => Err("iTerm2 runs only on macOS\nfix: pass --terminal tmux".into()),
        "wezterm" => Ok(Box::new(Wezterm)),
        "tmux" => Ok(Box::new(Tmux { inside: in_tmux })),
        other => Err(format!(
            "terminal '{other}' is not one of iterm, wezterm, tmux\nfix: pass --terminal iterm|wezterm|tmux, or set sessions.terminal in the foremain config"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tabs() -> Vec<Tab> {
        vec![
            Tab {
                script: "/s/a.sh".into(),
                name: "api \"x\"".into(),
            },
            Tab {
                script: "/s/b.sh".into(),
                name: "b".into(),
            },
        ]
    }

    #[test]
    fn iterm_script_names_each_tab_and_escapes() {
        let s = iterm_script(&tabs());
        assert!(s.contains("set name to \"api \\\"x\\\"\""));
        assert!(s.contains("command \"/bin/bash -l /s/b.sh\""));
        assert!(!s.contains("defaults"), "no global preference change");
    }

    #[test]
    fn tmux_creates_session_once_then_windows() {
        let c = tmux_commands(&tabs(), false, false);
        assert_eq!(c[0][..4], ["new-session", "-d", "-s", "foremain"]);
        assert_eq!(c[2][..3], ["new-window", "-t", "foremain:"]);
        assert_eq!(c[1][3..], ["automatic-rename", "off"]);
        let inside = tmux_commands(&tabs(), true, false);
        assert_eq!(inside[0][..3], ["new-window", "-n", "api \"x\""]);
    }

    #[test]
    fn pick_refuses_unknown() {
        let e = pick(Some("kitty"), None, Path::new("/h"), false)
            .err()
            .unwrap();
        assert!(e.contains("fix:"));
        assert_eq!(
            pick(Some("tmux"), None, Path::new("/h"), false)
                .unwrap()
                .name(),
            "tmux"
        );
    }
}
