//! Asks across machines and people (design 11.1, 20.2): `asks raise`
//! publishes an ask on the bus, `asks list` shows asks raised on other
//! machines that need this person, `asks answer` answers one by posting a
//! resolution, and the asking machine applies remote resolutions to its own
//! asks before it lists or delivers them. The formats and the rules are in
//! `foremain_core::ask_bus`; this module reads and posts bus files.

use std::path::{Path, PathBuf};

use foremain_bus::Env;
use foremain_bus::ops::{self, Opened, PostOpts};
use foremain_core::ask::{Ask, Format};
use foremain_core::ask_bus::{self, Folded, Kind, Placement, Reader};
use foremain_core::bus::{Event, INTERNAL};
use foremain_core::team::TeamDirectory;

use super::asks;

/// The team this machine has converged to, as the asks need it.
#[derive(Debug, Clone)]
pub struct Team {
    /// The team space's namespace, `shared/team-<name>`.
    pub ns: String,
    /// The directory.
    pub directory: TeamDirectory,
}

/// Where convergence applies the team directory:
/// `${XDG_CONFIG_HOME:-~/.config}/foremain/converged/team/directory.json`;
/// `None` when there is no config directory.
pub fn directory_path(env: &Env) -> Option<PathBuf> {
    env.paths()
        .config()
        .ok()
        .map(|c| c.join("converged/team/directory.json"))
}

/// The applied team directory: `None` when this machine has none. A file
/// that is present but does not read, does not parse or has problems is an
/// error naming the file, so an ask or claim meant for teammates is refused
/// and never posted on `internal` where they cannot see it.
pub fn team(env: &Env) -> Result<Option<Team>, String> {
    let Some(path) = directory_path(env) else {
        return Ok(None);
    };
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("team directory {}: {e}", path.display())),
    };
    let directory: TeamDirectory = serde_json::from_str(&text)
        .map_err(|e| format!("team directory {}: {e}", path.display()))?;
    let problems = directory.problems();
    if !problems.is_empty() {
        return Err(format!(
            "team directory {}: {}",
            path.display(),
            problems.join("; ")
        ));
    }
    Ok(Some(Team {
        ns: format!("shared/{}", directory.space_name()),
        directory,
    }))
}

/// Who is reading, with their roles from the team directory.
pub fn reader(opened: &Opened, team: Option<&Team>) -> Reader {
    let handle = opened.identity.owner.clone();
    let party = opened.config.party.clone();
    let roles = team
        .and_then(|t| t.directory.person(&handle))
        .map_or_default(|p| p.roles.clone());
    Reader {
        handle,
        party,
        roles,
    }
}

/// The namespaces asks travel on for this machine: `internal`, and the team
/// space when there is a team.
pub fn namespaces(team: Option<&Team>) -> Vec<String> {
    let mut v = vec![INTERNAL.to_owned()];
    if let Some(t) = team {
        v.push(t.ns.clone());
    }
    v
}

/// Every event on those namespaces of the bus.
pub fn events(opened: &Opened, namespaces: &[String]) -> Vec<Event> {
    let mut out = vec![];
    for ns in namespaces {
        if let Ok((records, _)) = opened.bus.read(ns, 0) {
            out.extend(records.into_iter().map(|r| r.event));
        }
    }
    out
}

/// Put remote resolutions into this machine's own asks and save the ones
/// that changed. Returns their ids.
pub fn apply_remote(
    asks_dir: &Path,
    events: &[Event],
    team: Option<&Team>,
    now: i64,
) -> Vec<String> {
    let mut skipped = vec![];
    let loaded: Vec<asks::Loaded> = asks::load_dir(asks_dir, &mut skipped)
        .into_iter()
        .filter(|l| l.format == Format::V1)
        .collect();
    let mut own: Vec<Ask> = loaded.iter().map(|l| l.ask.clone()).collect();
    let changed = ask_bus::apply(&mut own, events, team.map(|t| &t.directory), now);
    for id in &changed {
        if let (Some(l), Some(a)) = (
            loaded.iter().find(|l| &l.ask.id == id),
            own.iter().find(|a| &a.id == id),
        ) {
            let mut l = l.clone();
            l.ask = a.clone();
            if let Err(e) = asks::save(&l, now) {
                eprintln!("asks: could not record the remote answer to {id}: {e}");
            }
        }
    }
    changed
}

/// The namespace an ask is published on, or why it cannot be.
pub fn ns_for(a: &Ask, team: Option<&Team>) -> Result<String, String> {
    match ask_bus::ns_for(&a.route) {
        Placement::Own => Ok(INTERNAL.to_owned()),
        Placement::Team => team.map(|t| t.ns.clone()).ok_or_else(|| {
            format!(
                "ask {} is routed to {}, which needs a team, and this machine has no team directory\n  fix: join a team (foremain team join), or raise it with --route self",
                a.id, a.route
            )
        }),
    }
}

/// Publish an ask. Returns the namespace it went on.
pub fn publish_ask(opened: &Opened, a: &Ask, ns: &str, shared_ok: bool) -> Result<(), String> {
    let o = PostOpts {
        topic: ask_bus::TOPIC_ASK.into(),
        ns: ns.into(),
        msg: ask_bus::ask_event(a),
        force: true,
        shared_ok,
        ..PostOpts::default()
    };
    post_with_ref(opened, &o, &a.id)
}

/// Publish a resolution of `ask_id` on `ns`.
#[allow(clippy::too_many_arguments)] // the resolution's fields, in order
pub fn publish_resolution(
    opened: &Opened,
    ns: &str,
    ask_id: &str,
    kind: Kind,
    text: &str,
    by: &str,
    at: &str,
    shared_ok: bool,
) -> Result<(), String> {
    let o = PostOpts {
        topic: ask_bus::TOPIC_RESOLVED.into(),
        ns: ns.into(),
        msg: ask_bus::resolution_event(ask_id, kind, text, by, at),
        force: true,
        shared_ok,
        ..PostOpts::default()
    };
    post_with_ref(opened, &o, ask_id)
}

/// Post with `ref_id` set to the ask id. `PostOpts::reference` looks up an
/// existing event, and an ask id is not one, so the event is built here.
fn post_with_ref(opened: &Opened, o: &PostOpts, ask_id: &str) -> Result<(), String> {
    ops::check_shared(&o.ns, o.shared_ok).map_err(|e| format!("{e:#}"))?;
    let mut ev = opened
        .bus
        .new_event(&opened.identity)
        .map_err(|e| format!("{e:#}"))?;
    ev.ns.clone_from(&o.ns);
    ev.topic.clone_from(&o.topic);
    ev.msg.clone_from(&o.msg);
    ask_id.clone_into(&mut ev.ref_id);
    if ev.ns != INTERNAL {
        ev.host.clear();
        ev.cwd.clear();
    }
    opened
        .bus
        .append(&ev, o.force)
        .map_err(|e| format!("{e:#}"))
}

/// Open asks from other machines that need this reader, oldest first.
/// Asks this machine holds a file for are left out: they are listed from
/// the file.
pub fn remote_open<'a>(
    folded: &'a std::collections::BTreeMap<String, Folded>,
    local_ids: &[String],
    me: &Reader,
) -> Vec<&'a Folded> {
    let mut v: Vec<&Folded> = folded
        .values()
        .filter(|f| f.open() && !local_ids.contains(&f.ask.id))
        .filter(|f| ask_bus::addressed_to(&f.ask, me))
        .collect();
    v.sort_by(|a, b| a.ask.raised_at.cmp(&b.ask.raised_at));
    v
}

/// Open the bus for `dir`: `None` when no bus is declared there, an error
/// when one is and it does not open.
pub fn open(env: &Env, dir: &Path) -> Result<Option<Opened>, String> {
    // Outside a git repository, with no bus named, nothing declares one.
    if env.first(&["FOREMAIN_BUS"]).is_none() && foremain_bus::location::git_roots(dir).is_none() {
        return Ok(None);
    }
    let (_, source) =
        foremain_bus::location::resolve_bus(env, dir, None).map_err(|e| format!("{e:#}"))?;
    if !source.declared() {
        return Ok(None);
    }
    ops::open(env, dir, None)
        .map(Some)
        .map_err(|e| format!("{e:#}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The team directory's place follows the XDG rule: a relative
    /// `XDG_CONFIG_HOME` is ignored for `$HOME/.config`, and with no
    /// absolute `HOME` there is no place at all.
    #[test]
    fn directory_path_ignores_a_relative_config_home() {
        type Case<'a> = (&'a [(&'a str, &'a str)], Option<String>);
        let tail = "foremain/converged/team/directory.json";
        let cases: &[Case] = &[
            (
                &[("HOME", "/h"), ("XDG_CONFIG_HOME", "/c")],
                Some(format!("/c/{tail}")),
            ),
            (
                &[("HOME", "/h"), ("XDG_CONFIG_HOME", "rel/config")],
                Some(format!("/h/.config/{tail}")),
            ),
            (
                &[("HOME", "/h"), ("XDG_CONFIG_HOME", "")],
                Some(format!("/h/.config/{tail}")),
            ),
            (&[("XDG_CONFIG_HOME", "rel/config")], None),
            (&[("HOME", "rel-home"), ("XDG_CONFIG_HOME", "rel")], None),
        ];
        for (vars, want) in cases {
            let env = Env::from_pairs(vars.iter().copied());
            assert_eq!(
                directory_path(&env),
                want.as_deref().map(PathBuf::from),
                "{vars:?}"
            );
        }
    }
}
