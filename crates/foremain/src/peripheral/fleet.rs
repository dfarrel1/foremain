//! `foremain peripheral diff` and `fleet` (design 30.2, 30.3).
//!
//! The fleet is this computer, every computer in `sessions.machines`
//! (over SSH, through the routes `top` uses), and each exec target: a
//! container or VM reached by a command prefix that ends in its
//! `foremain` (`peripheral.exec` in the user config, or `--exec`). Two
//! computers listed with the same routes are one machine and read once.
//! A second pass asks each SSH computer for the folders other machines'
//! sessions run in, so their project memory is compared too. The result
//! goes to `${XDG_STATE_HOME}/foremain/peripheral/fleet.json`, which `top`
//! and the keeper read.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use foremain_core::peripheral::Fingerprint;
use foremain_core::peripheral_drift::{self, Drift, Severity};
use serde::{Deserialize, Serialize};

use super::collect;
use crate::sessions::ctx::SessionsConfig;

/// How a target is reached.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reach {
    /// This process.
    Local,
    /// SSH through the computer's routes; the remote `foremain` path.
    Ssh(String),
    /// A local command prefix that runs the target's `foremain`.
    Exec(String),
}

/// One machine, VM or container to fingerprint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// Its name.
    pub name: String,
    /// How to reach it.
    pub reach: Reach,
}

/// The remote `foremain` from a computer's `remote_cmd`: its first word
/// when that word names `foremain`, else `foremain`.
pub fn remote_bin(remote_cmd: &str) -> String {
    let first = remote_cmd.split_whitespace().next().unwrap_or("");
    if first.ends_with("/foremain") || first.ends_with("/foremain\"") || first == "foremain" {
        first.to_owned()
    } else {
        "foremain".to_owned()
    }
}

/// The fleet: this computer, the configured computers (one per set of
/// routes), then the exec targets.
pub fn targets(
    me: &str,
    config: &SessionsConfig,
    hosts: Option<&[String]>,
    exec: &BTreeMap<String, String>,
) -> Vec<Target> {
    let mut out = vec![Target {
        name: me.to_owned(),
        reach: Reach::Local,
    }];
    let mut seen_routes: BTreeSet<Vec<String>> = BTreeSet::new();
    let machines: Vec<String> = hosts.map_or_else(|| config.machines.clone(), <[String]>::to_vec);
    for m in machines {
        if m == me {
            continue;
        }
        if !seen_routes.insert(config.routes_for(&m)) {
            continue;
        }
        out.push(Target {
            reach: Reach::Ssh(remote_bin(&config.remote_cmd_for(&m))),
            name: m,
        });
    }
    for (name, cmd) in exec {
        out.push(Target {
            name: name.clone(),
            reach: Reach::Exec(cmd.clone()),
        });
    }
    out
}

/// A shell word in single quotes.
fn sq(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// The remote command: `<bin> peripheral fingerprint --compact`, with each
/// `~`-relative folder passed under the remote home.
pub fn remote_command(bin: &str, cwds: &[String]) -> String {
    let mut c = format!("{bin} peripheral fingerprint --compact");
    for d in cwds {
        let arg = match d.strip_prefix("~/") {
            Some(rest) => format!("\"$HOME\"/{}", sq(rest)),
            None if d == "~" => "\"$HOME\"".to_owned(),
            None => sq(d),
        };
        c.push_str(" --cwd ");
        c.push_str(&arg);
    }
    c
}

/// What one target returned.
#[derive(Debug, Clone)]
pub struct Got {
    /// The target.
    pub target: Target,
    /// Its fingerprint, or why there is none.
    pub result: Result<Fingerprint, String>,
}

fn parse(text: &str) -> Result<Fingerprint, String> {
    let line = text
        .lines()
        .rev()
        .find(|l| l.trim_start().starts_with('{'))
        .unwrap_or(text);
    serde_json::from_str(line).map_err(|e| {
        format!(
            "not a peripheral fingerprint ({e}); is a foremain with `peripheral` installed there?"
        )
    })
}

/// Reads targets; the seam tests replace.
pub trait Reader {
    /// This computer's fingerprint with extra folders.
    fn this_machine(&self, cwds: &[PathBuf]) -> Result<Fingerprint, String>;
    /// Run `cmd` on `host` over SSH.
    fn ssh(&self, host: &str, cmd: &str) -> Result<String, String>;
    /// Run `cmd` here through `sh -c`.
    fn exec(&self, cmd: &str) -> Result<String, String>;
}

/// Fingerprint every target, then ask again for folders a target lacks.
pub fn collect_all(targets: &[Target], home: &Path, reader: &dyn Reader) -> Vec<Got> {
    let fetch = |t: &Target, cwds: &[String]| -> Result<Fingerprint, String> {
        match &t.reach {
            Reach::Local => reader.this_machine(
                &cwds
                    .iter()
                    .map(|d| match d.strip_prefix("~/") {
                        Some(r) => home.join(r),
                        None if d == "~" => home.to_path_buf(),
                        None => PathBuf::from(d),
                    })
                    .collect::<Vec<_>>(),
            ),
            Reach::Ssh(bin) => parse(&reader.ssh(&t.name, &remote_command(bin, cwds))?),
            Reach::Exec(prefix) => {
                parse(&reader.exec(&format!("{prefix} peripheral fingerprint --compact"))?)
            }
        }
    };
    let mut got: Vec<Got> = targets
        .iter()
        .map(|t| Got {
            target: t.clone(),
            result: fetch(t, &[]),
        })
        .collect();
    let all: BTreeSet<String> = got
        .iter()
        .filter_map(|g| g.result.as_ref().ok())
        .flat_map(|f| {
            f.projects
                .iter()
                .filter(|p| p.harness == "claude-code")
                .map(|p| p.cwd.clone())
        })
        .collect();
    for g in &mut got {
        if matches!(g.target.reach, Reach::Exec(_)) {
            continue;
        }
        let Ok(fp) = &g.result else { continue };
        let have: BTreeSet<&String> = fp
            .projects
            .iter()
            .filter(|p| p.harness == "claude-code")
            .map(|p| &p.cwd)
            .collect();
        let missing: Vec<String> = all.iter().filter(|c| !have.contains(c)).cloned().collect();
        if missing.is_empty() {
            continue;
        }
        if let Ok(again) = fetch(&g.target, &missing) {
            g.result = Ok(again);
        }
    }
    got
}

/// The fleet check's record, read by `top` and the keeper.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FleetState {
    /// When the check ran, RFC 3339 UTC.
    pub taken_at: String,
    /// The machine every other was compared with.
    pub reference: String,
    /// Per machine: rows that matter, minor rows, bare sessions, or an error.
    pub machines: BTreeMap<String, MachineState>,
    /// Every drift row.
    pub drift: Vec<Drift>,
}

/// One machine in a fleet check.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MachineState {
    /// Rows that matter against the reference.
    pub matters: usize,
    /// Minor rows.
    pub minor: usize,
    /// Sessions whose folder loads no project context.
    pub bare_sessions: usize,
    /// Why it could not be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Compare every target with the reference and record the result.
pub fn assess(
    got: &[Got],
    reference: &str,
    taken_at: &str,
) -> (FleetState, BTreeMap<String, Vec<Drift>>) {
    let refp = got
        .iter()
        .find(|g| g.target.name == reference)
        .and_then(|g| g.result.as_ref().ok());
    let mut state = FleetState {
        taken_at: taken_at.into(),
        reference: reference.into(),
        ..FleetState::default()
    };
    let mut per = BTreeMap::new();
    for g in got {
        let m = match &g.result {
            Err(e) => MachineState {
                error: Some(e.clone()),
                ..MachineState::default()
            },
            Ok(fp) => {
                let rows = match refp {
                    Some(r) if g.target.name != reference => peripheral_drift::diff(r, fp),
                    _ => Vec::new(),
                };
                let m = MachineState {
                    matters: rows
                        .iter()
                        .filter(|d| d.severity == Severity::Matters)
                        .count(),
                    minor: rows
                        .iter()
                        .filter(|d| d.severity == Severity::Minor)
                        .count(),
                    bare_sessions: fp.bare_sessions().len(),
                    error: None,
                };
                state.drift.extend(rows.iter().cloned());
                per.insert(fp.machine.clone(), rows);
                m
            }
        };
        state.machines.insert(g.target.name.clone(), m);
    }
    (state, per)
}

/// The sessions whose folder loads no project context, as a table.
pub fn render_bare(got: &[Got]) -> String {
    let mut out = String::new();
    for g in got {
        let Ok(fp) = &g.result else { continue };
        for s in fp.bare_sessions() {
            let sid: String = s.session_id.chars().take(8).collect();
            out.push_str(&format!(
                "  {:<12} {:<12} {:<9} {:<5} {}\n",
                fp.machine,
                s.harness,
                sid,
                if s.live { "live" } else { "" },
                s.cwd
            ));
        }
    }
    if out.is_empty() {
        "Every session's folder loads project instructions or memory.\n".into()
    } else {
        format!("Sessions whose folder loads no project instructions and no memory:\n{out}")
    }
}

/// The whole report: one block per machine against the reference.
pub fn render(got: &[Got], per: &BTreeMap<String, Vec<Drift>>, reference: &str) -> String {
    let mut out = String::new();
    for g in got {
        match &g.result {
            Err(e) => out.push_str(&format!("{}: not read: {e}\n\n", g.target.name)),
            Ok(fp) if g.target.name == reference => {
                out.push_str(&format!(
                    "{}: reference ({} sessions)\n\n",
                    fp.machine,
                    fp.sessions.len()
                ));
            }
            Ok(fp) => {
                let rows = per.get(&fp.machine).map_or(&[][..], Vec::as_slice);
                let matters = rows
                    .iter()
                    .filter(|d| d.severity == Severity::Matters)
                    .count();
                out.push_str(&format!(
                    "{} against {reference}: {matters} matter, {} minor\n",
                    fp.machine,
                    rows.len() - matters
                ));
                out.push_str(&peripheral_drift::render(rows));
                out.push('\n');
            }
        }
    }
    out.push_str(&render_bare(got));
    out
}

/// The record's path.
pub fn state_path(state_dir: &Path) -> PathBuf {
    state_dir.join("peripheral/fleet.json")
}

/// Read the last fleet check.
pub fn load(state_dir: &Path) -> Option<FleetState> {
    serde_json::from_slice(&std::fs::read(state_path(state_dir)).ok()?).ok()
}

/// Write it.
pub fn save(state_dir: &Path, s: &FleetState) -> Result<(), String> {
    let p = state_path(state_dir);
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    let tmp = p.with_extension("json.tmp");
    let text = serde_json::to_vec_pretty(s).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &p).map_err(|e| format!("{}: {e}", p.display()))
}

/// Rows that matter in `new` and were not in `old` (same machine, kind and
/// item), for the keeper's one bus line.
pub fn new_matters<'a>(old: Option<&FleetState>, new: &'a FleetState) -> Vec<&'a Drift> {
    let key = |d: &Drift| {
        (
            d.machine_b.clone(),
            d.harness.clone(),
            d.account.clone(),
            d.kind.clone(),
            d.item.clone(),
        )
    };
    let before: BTreeSet<_> = old.map_or_default(|o| {
        o.drift
            .iter()
            .filter(|d| d.severity == Severity::Matters)
            .map(key)
            .collect()
    });
    new.drift
        .iter()
        .filter(|d| d.severity == Severity::Matters && !before.contains(&key(d)))
        .collect()
}

/// Seconds between the keeper's fleet checks.
pub const EVERY: i64 = 24 * 3600;

/// Whether the keeper's daily check is due: no record, an unreadable time,
/// or the last check a day old.
pub fn due(last: Option<&FleetState>, now: i64) -> bool {
    last.and_then(|s| foremain_core::time::parse_utc_seconds(&s.taken_at))
        .is_none_or(|t| now - t >= EVERY)
}

/// Rows that matter per machine, machines with none left out: `top`'s
/// drift badge.
pub fn badges(s: &FleetState) -> BTreeMap<String, usize> {
    s.machines
        .iter()
        .filter(|(_, m)| m.matters > 0)
        .map(|(k, m)| (k.clone(), m.matters))
        .collect()
}

/// The keeper's one bus line for rows that matter and are new, or `None`.
pub fn bus_line(reference: &str, new: &[&Drift]) -> Option<String> {
    const SHOWN: usize = 5;
    if new.is_empty() {
        return None;
    }
    let mut items: Vec<String> = new
        .iter()
        .take(SHOWN)
        .map(|d| {
            let who = d
                .account
                .as_ref()
                .map_or_else(|| d.harness.clone(), |a| format!("{}/{a}", d.harness));
            format!("{} {who} {} {}", d.machine_b, d.kind, d.item)
        })
        .collect();
    if new.len() > SHOWN {
        items.push(format!("and {} more", new.len() - SHOWN));
    }
    Some(format!(
        "peripheral drift: {} new row{} that matter{} against {reference}: {}. See: foremain peripheral fleet",
        new.len(),
        if new.len() == 1 { "" } else { "s" },
        if new.len() == 1 { "s" } else { "" },
        items.join("; ")
    ))
}

/// The real reader.
#[derive(Debug)]
pub struct Live {
    /// The sessions config, for routes.
    pub config: SessionsConfig,
}

impl Reader for Live {
    fn this_machine(&self, cwds: &[PathBuf]) -> Result<Fingerprint, String> {
        Ok(collect::fingerprint(&super::process_inputs(cwds.to_vec())?))
    }

    fn ssh(&self, host: &str, cmd: &str) -> Result<String, String> {
        let mut good = None;
        crate::sessions::remote::run_on(&self.config, host, cmd, &mut good)
    }

    fn exec(&self, cmd: &str) -> Result<String, String> {
        match foremain_git::run("sh", ["-c", cmd], None, Duration::from_secs(60)) {
            foremain_git::Outcome::Success(o) => Ok(o.stdout),
            other => Err(crate::tools::common::describe(cmd, &other)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use foremain_core::peripheral::{FileSig, HarnessContext, ProjectContext, SCHEMA_VERSION};
    use std::cell::RefCell;

    fn fp(machine: &str, file: &str, projects: &[&str]) -> Fingerprint {
        Fingerprint {
            schema: "peripheral-fingerprint".into(),
            schema_version: SCHEMA_VERSION,
            machine: machine.into(),
            taken_at: "2026-12-04T00:00:00Z".into(),
            foremain_version: "0".into(),
            harnesses: vec![HarnessContext {
                harness: "claude-code".into(),
                account: Some("default".into()),
                config_dir: "~/.claude".into(),
                present: true,
                instructions: vec![FileSig::of("~/.claude/CLAUDE.md", file, None)],
                ..HarnessContext::default()
            }],
            projects: projects
                .iter()
                .map(|c| ProjectContext {
                    cwd: (*c).into(),
                    harness: "claude-code".into(),
                    account: Some("default".into()),
                    instructions: vec![],
                    memory: None,
                })
                .collect(),
            sessions: vec![],
            resources: None,
        }
    }

    struct Fake {
        calls: RefCell<Vec<String>>,
    }

    impl Reader for Fake {
        fn this_machine(&self, cwds: &[PathBuf]) -> Result<Fingerprint, String> {
            self.calls.borrow_mut().push(format!("local {cwds:?}"));
            Ok(fp("host-a", "# U\n## New\n", &["~/src/a"]))
        }
        fn ssh(&self, host: &str, cmd: &str) -> Result<String, String> {
            self.calls.borrow_mut().push(format!("ssh {host} {cmd}"));
            if host == "host-c" {
                return Err("host-c: no route".into());
            }
            Ok(serde_json::to_string(&fp(host, "# U\n", &["~"])).unwrap())
        }
        fn exec(&self, cmd: &str) -> Result<String, String> {
            self.calls.borrow_mut().push(format!("exec {cmd}"));
            Ok(format!(
                "noise\n{}",
                serde_json::to_string(&fp("box", "# U\n## New\n", &[])).unwrap()
            ))
        }
    }

    fn config() -> SessionsConfig {
        let mut c = SessionsConfig {
            machines: vec!["host-b".into(), "host-b-queue".into(), "host-c".into()],
            ..SessionsConfig::default()
        };
        c.routes
            .insert("host-b".into(), vec!["b".into(), "b-ts".into()]);
        c.routes
            .insert("host-b-queue".into(), vec!["b".into(), "b-ts".into()]);
        c
    }

    #[test]
    fn one_machine_per_route_set_and_exec_targets_last() {
        let mut exec = BTreeMap::new();
        exec.insert("box".to_owned(), "docker exec box foremain".to_owned());
        let t = targets("host-a", &config(), None, &exec);
        let names: Vec<&str> = t.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, vec!["host-a", "host-b", "host-c", "box"]);
        assert_eq!(
            remote_bin("\"$HOME\"/.local/bin/foremain top --json"),
            "\"$HOME\"/.local/bin/foremain"
        );
        assert_eq!(remote_bin("session-top --json"), "foremain");
    }

    #[test]
    fn the_remote_command_quotes_folders_under_the_remote_home() {
        assert_eq!(
            remote_command("foremain", &["~/src/it's".into(), "~".into()]),
            "foremain peripheral fingerprint --compact --cwd \"$HOME\"/'src/it'\\''s' --cwd \"$HOME\""
        );
    }

    #[test]
    fn fleet_asks_again_for_missing_folders_and_reports_drift_and_errors() {
        let mut exec = BTreeMap::new();
        exec.insert("box".to_owned(), "docker exec box foremain".to_owned());
        let t = targets("host-a", &config(), None, &exec);
        let r = Fake {
            calls: RefCell::new(vec![]),
        };
        let got = collect_all(&t, Path::new("/h/me"), &r);
        let calls = r.calls.borrow().clone();
        assert!(
            calls.iter().any(|c| c.contains(
                "ssh host-b foremain peripheral fingerprint --compact --cwd \"$HOME\"/'src/a'"
            )),
            "{calls:?}"
        );
        assert!(
            calls.iter().any(|c| c.starts_with("local [\"/h/me\"]")),
            "{calls:?}"
        );
        let (state, per) = assess(&got, "host-a", "2026-12-04T00:00:00Z");
        assert_eq!(state.machines["host-b"].matters, 1);
        assert_eq!(state.machines["box"].matters, 0);
        assert!(state.machines["host-c"].error.is_some());
        let text = render(&got, &per, "host-a");
        assert!(
            text.contains("host-b against host-a: 1 matter, 0 minor"),
            "{text}"
        );
        assert!(text.contains("host-c: not read"));
        assert!(text.contains("## New"));
    }

    fn row(machine: &str, kind: &str, item: &str, severity: Severity) -> Drift {
        Drift {
            machine_a: "host-a".into(),
            machine_b: machine.into(),
            harness: "claude-code".into(),
            account: Some("default".into()),
            kind: kind.into(),
            item: item.into(),
            a: "x".into(),
            b: "-".into(),
            newer: None,
            severity,
        }
    }

    #[test]
    fn a_check_is_due_once_a_day() {
        let at = |t: &str| FleetState {
            taken_at: t.into(),
            ..FleetState::default()
        };
        let now = foremain_core::time::parse_utc_seconds("2026-12-05T10:00:00Z").unwrap();
        assert!(due(None, now));
        assert!(due(Some(&at("2026-12-04T09:59:59Z")), now));
        assert!(!due(Some(&at("2026-12-04T10:00:01Z")), now));
        assert!(due(Some(&at("not a time")), now));
    }

    #[test]
    fn badges_count_rows_that_matter_per_machine() {
        let mut s = FleetState::default();
        s.machines.insert(
            "host-b".into(),
            MachineState {
                matters: 3,
                minor: 9,
                ..MachineState::default()
            },
        );
        s.machines.insert("host-a".into(), MachineState::default());
        let b = badges(&s);
        assert_eq!(b.get("host-b"), Some(&3));
        assert_eq!(b.get("host-a"), None);
    }

    #[test]
    fn the_bus_line_names_new_rows_and_the_command() {
        let rows = [
            row("host-b", "hook", "Stop", Severity::Matters),
            row("host-b", "plugin", "x@m", Severity::Matters),
        ];
        let refs: Vec<&Drift> = rows.iter().collect();
        let l = bus_line("host-a", &refs).unwrap();
        assert!(
            l.starts_with("peripheral drift: 2 new rows that matter against host-a"),
            "{l}"
        );
        assert!(l.contains("host-b claude-code/default hook Stop"), "{l}");
        assert!(l.contains("foremain peripheral fleet"), "{l}");
        assert_eq!(bus_line("host-a", &[]), None);
        let many: Vec<Drift> = (0..9)
            .map(|i| row("host-b", "skill", &format!("s{i}"), Severity::Matters))
            .collect();
        let refs: Vec<&Drift> = many.iter().collect();
        let l = bus_line("host-a", &refs).unwrap();
        assert!(l.contains("and 4 more"), "{l}");
    }

    #[test]
    fn only_new_rows_that_matter_are_news() {
        let r = Fake {
            calls: RefCell::new(vec![]),
        };
        let t = targets(
            "host-a",
            &config(),
            Some(&["host-b".to_owned()]),
            &BTreeMap::new(),
        );
        let got = collect_all(&t, Path::new("/h/me"), &r);
        let (s1, _) = assess(&got, "host-a", "t1");
        assert_eq!(new_matters(None, &s1).len(), 1);
        assert_eq!(new_matters(Some(&s1), &s1), Vec::<&Drift>::new());
        let dir = tempfile::tempdir().unwrap();
        save(dir.path(), &s1).unwrap();
        assert_eq!(load(dir.path()), Some(s1));
    }
}
