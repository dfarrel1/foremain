//! Placement on this machine (design 48): the placements register in the
//! fleet store, the inputs the rule reads, and writing a placed lane's
//! lease for its target (48.5). The rule itself is
//! [`foremain_core::placement`].

use std::path::{Path, PathBuf};

use foremain_core::fleet::{self, FleetConfig, Lease, MachineFile, TakeRequest};
use foremain_core::placement::{self, Answer, Kind, Placement, Rules};
use foremain_workgraph::hunger;

use crate::fleet_cmd::Store;
use crate::hunger_cmd;
use crate::sessions::ctx::Ctx as SCtx;

/// Where a register line is cut back.
const LOG_CAP: u64 = 8 << 20;

/// The placements register folder: in the fleet store when there is one.
pub fn register_dir(store: Option<&Store>, state: &Path) -> PathBuf {
    store
        .map_or_else(|| state.join("hunger"), |s| s.dir.clone())
        .join("registers")
        .join("placements")
}

/// Every line of every machine's placements register, oldest first. A
/// file that does not parse is an error naming it: skipping it would let
/// two placements choose the same machine.
pub fn register(dir: &Path) -> Result<Vec<Placement>, String> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Ok(Vec::new());
    };
    let mut files: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
        .collect();
    files.sort();
    let mut out = Vec::new();
    for f in files {
        let text = std::fs::read_to_string(&f).map_err(|e| format!("{}: {e}", f.display()))?;
        out.extend(placement::parse(&text).map_err(|e| format!("{}: {e}", f.display()))?);
    }
    out.sort_by_key(|p| p.at);
    Ok(out)
}

/// Append `p` to this machine's register file.
pub fn record(dir: &Path, p: &Placement) -> Result<(), String> {
    let file = dir.join(format!("{}.jsonl", p.by));
    let line = serde_json::to_string(p).map_err(|e| e.to_string())?;
    foremain_sys::fsx::append_line(&file, &line, LOG_CAP)
        .map_err(|e| format!("{}: {e}", file.display()))
}

/// What the rule reads on this machine.
#[derive(Debug)]
pub struct Inputs {
    /// Every machine's heartbeat in the store, this machine's taken now.
    pub machines: Vec<MachineFile>,
    /// Every machine's placements.
    pub register: Vec<Placement>,
    /// What the hunger setting allows.
    pub rules: Rules,
}

/// The inputs from the user config, the hunger setting and the fleet store
/// as of this machine's last sync. Without a store, this machine alone.
pub fn inputs(sctx: &SCtx, config: &FleetConfig, store: Option<&Store>) -> Result<Inputs, String> {
    let user = sctx.user_config().or_default();
    let limits = hunger_cmd::limits_of(&user)?;
    let d = config.durations()?;
    // Machines past `severed_after` are not up, but are still listed, each
    // named with its heartbeat's age.
    let live = hunger_cmd::live_others(sctx, config, store)?;
    let up = u32::try_from(live.len() + 1).unwrap_or(u32::MAX);
    let others: Vec<MachineFile> = store.map_or_else(Vec::new, |s| {
        s.machines()
            .into_iter()
            .filter(|f| f.machine != sctx.machine)
            .collect()
    });
    let machines = hunger_cmd::with_own(sctx, config, store, others);
    let setting = hunger_cmd::entries(&hunger_cmd::registers(store, &sctx.state))?;
    let allowed = hunger::allowed(setting.last(), &limits, up, sctx.now);
    let rules = allowed.rules(&limits, config.min_disk_gib, d.heartbeat);
    let register = register(&register_dir(store, &sctx.state))?;
    Ok(Inputs {
        machines,
        register,
        rules,
    })
}

/// Where `lane` would go now.
pub fn answer(inputs: &Inputs, lane: &str, kind: Kind, now: i64) -> Answer {
    placement::place(
        lane,
        kind,
        &inputs.machines,
        &inputs.register,
        &inputs.rules,
        now,
    )
}

/// A lane placed and its lease written.
#[derive(Debug, Clone)]
pub struct Placed {
    /// The lease as the store holds it after the sync.
    pub lease: Lease,
    /// The line written to the register.
    pub line: Placement,
}

/// The lease `lane` would have on `target`: a new lease at generation 1,
/// or for a restart the generation raised and `moved_from` set when the
/// machine changes. Refused while another machine holds an unexpired
/// lease, as `lane take` refuses (design 45.4).
pub fn lease_for(
    existing: Option<&Lease>,
    me: &str,
    lane: &str,
    target: &str,
    req: &TakeRequest,
    now: i64,
    ttl: i64,
) -> Result<Lease, String> {
    match existing {
        None => fleet::take(None, target, lane, req, now, ttl).map(|(l, _)| l),
        Some(l) if l.owner != me && !l.expired(now) => Err(format!(
            "{} holds lane {lane} until {}\nwhy: one machine works a lane at a time, and its lease has not expired (design 45.4)\nfix: foremain lane show {lane}; ask {} to run foremain lane restart {lane}, or wait for the lease to expire",
            l.owner, l.expires_at, l.owner
        )),
        Some(l) => {
            let mut l = l.clone();
            let before = l.owner.clone();
            l.transfer(target, None, now, ttl);
            if before == target {
                l.moved_from = None;
            }
            let (mut l, _) = fleet::take(Some(&l), target, lane, req, now, ttl)?;
            l.session = None;
            Ok(l)
        }
    }
}

/// How the target starts a placed lane: what `lane start` was given.
#[derive(Debug, Clone, Default)]
pub struct Launch {
    /// The harness, when not Claude Code.
    pub harness: Option<String>,
    /// Prepare the checkout and launcher, open no session.
    pub no_launch: bool,
}

/// Write `lane`'s lease for `target` and its placement line, in one sync,
/// then read the lease back (design 48.5). When another machine's lease was
/// the one kept, this machine's placement is voided and the answer names
/// the holder.
#[allow(clippy::too_many_arguments)]
pub fn commit(
    store: &Store,
    lane: &str,
    kind: Kind,
    target: &str,
    account: Option<&str>,
    headroom: Option<f64>,
    launch: &Launch,
    req: &TakeRequest,
    now: i64,
    ttl: i64,
) -> Result<Placed, String> {
    let existing = store.read_lease(lane)?;
    let lease = lease_for(
        existing.as_ref(),
        &store.machine,
        lane,
        target,
        req,
        now,
        ttl,
    )?;
    let dir = register_dir(Some(store), Path::new(""));
    let entry = Placement {
        schema_version: placement::PLACEMENT_SCHEMA_VERSION,
        at: now,
        lane: lane.to_owned(),
        target: target.to_owned(),
        account: account.map(str::to_owned),
        restart: kind == Kind::Restart,
        generation: lease.generation,
        by: store.machine.clone(),
        headroom,
        void: false,
        harness: launch.harness.clone(),
        no_launch: launch.no_launch,
    };
    store.write_lease(&lease)?;
    record(&dir, &entry)?;
    if let Err(e) = store.sync() {
        return Err(take_back(store, &dir, existing.as_ref(), &entry, &e));
    }
    let held = store.read_lease(lane)?;
    if held
        .as_ref()
        .is_some_and(|h| h.owner == target && h.generation == lease.generation)
    {
        return Ok(Placed {
            lease: held.unwrap_or(lease),
            line: entry,
        });
    }
    let void = Placement {
        void: true,
        at: now,
        ..entry
    };
    record(&dir, &void)?;
    store.sync()?;
    let who = held.map_or_else(|| "no machine".to_owned(), |h| h.owner);
    Err(format!(
        "another machine placed lane {lane} first; {who} holds it now\nwhy: two machines placed it at once, and the lease pushed first is the one kept (design 48.5)\nfix: foremain lane show {lane}"
    ))
}

/// After a sync that failed: put the lease back as it was and void the
/// placement in this machine's clone, so the next sync shares no placement
/// the person was told failed. The message says which happened.
fn take_back(
    store: &Store,
    dir: &Path,
    existing: Option<&Lease>,
    entry: &Placement,
    e: &str,
) -> String {
    let lease = match existing {
        Some(l) => store.write_lease(l),
        None => store.remove_lease(&entry.lane),
    };
    let void = Placement {
        void: true,
        ..entry.clone()
    };
    match lease.and_then(|()| record(dir, &void)) {
        Ok(()) => format!(
            "{e}\nwhy: lane {} was not placed: the fleet store did not sync, and its lease and placement were taken back in this machine's clone\nfix: run foremain fleet sync to see why the store does not sync, then try again",
            entry.lane
        ),
        Err(u) => format!(
            "{e}\nwhy: the placement of lane {} on {} could not be taken back ({u}), so it stands in this machine's clone and the next fleet sync shares it\nfix: foremain lane show {}; foremain lane release {} on {} if it should not run",
            entry.lane, entry.target, entry.lane, entry.lane, entry.target
        ),
    }
}

/// The bus line for a placement, on the `capacity` topic (design 48.6).
pub fn bus_line(p: &Placement) -> String {
    let account = p
        .account
        .as_deref()
        .map_or_else(String::new, |a| format!(" on account {a}"));
    let headroom = p
        .headroom
        .map_or_else(|| ", by hand".to_owned(), |h| format!(", headroom {h:.2}"));
    format!(
        "lane {} {} on {}{account}{headroom}",
        p.lane,
        if p.restart { "restarts" } else { "starts" },
        p.target
    )
}

/// Post `msg` on the `capacity` topic of the configured bus; false when no
/// bus is configured or the post failed.
pub fn post(sctx: &SCtx, msg: &str) -> bool {
    let Some(bus) = sctx.config.bus.as_deref() else {
        return false;
    };
    let Ok(opened) = foremain_bus::ops::open(&sctx.env, &sctx.home, Some(bus)) else {
        return false;
    };
    let o = foremain_bus::ops::PostOpts {
        level: "info".into(),
        topic: "capacity".into(),
        msg: msg.to_owned(),
        ..Default::default()
    };
    foremain_bus::ops::post(&opened.bus, &opened.identity, &o).is_ok()
}

/// The standing placement that put the lease's current generation on this
/// machine, if one did.
pub fn placed_here<'a>(register: &'a [Placement], me: &str, l: &Lease) -> Option<&'a Placement> {
    placement::standing(register)
        .into_iter()
        .find(|p| p.lane == l.lane && p.target == me && p.generation == l.generation)
}

/// The standing placements in the plain facts the effort board links
/// (design 50.5), each with why it went there or that it never started.
pub fn placed(inputs: &Inputs, now: i64) -> Vec<foremain_core::effort_links::Placed> {
    placement::standing(&inputs.register)
        .into_iter()
        .map(|p| foremain_core::effort_links::Placed {
            lane: p.lane.clone(),
            target: p.target.clone(),
            account: p.account.clone(),
            at: p.at,
            why: match (
                placement::pending(p, &inputs.machines, &inputs.rules, now),
                p.headroom,
            ) {
                (Err(_), _) => "it has not started there".into(),
                (Ok(_), Some(h)) => format!("headroom {h:.2}"),
                (Ok(_), None) => "named by hand".into(),
            },
        })
        .collect()
}

/// The lines `foremain hunger` shows for pending placements and those that
/// never started.
pub fn pending_lines(inputs: &Inputs, now: i64) -> Vec<String> {
    let mut out = Vec::new();
    for p in placement::standing(&inputs.register) {
        match placement::pending(p, &inputs.machines, &inputs.rules, now) {
            Ok(true) => out.push(format!(
                "  pending      {} on {}{} · placed {} ago",
                p.lane,
                p.target,
                p.account
                    .as_deref()
                    .map_or_else(String::new, |a| format!(" ({a})")),
                foremain_core::session_view::ago(now, p.at)
            )),
            Ok(false) => {}
            Err(e) => out.push(format!("  not started  {e}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_000_000;

    fn lease(owner: &str, generation: u64, expires: i64) -> Lease {
        let (mut l, _) =
            fleet::take(None, owner, "l1", &TakeRequest::default(), NOW - 10, 60).unwrap();
        l.generation = generation;
        l.expires_at = foremain_core::time::utc_seconds(expires);
        l.session = Some("s1".into());
        l
    }

    #[test]
    fn a_placement_says_why_it_went_there_or_that_it_never_started() {
        let p = |lane: &str, ago: i64, headroom: Option<f64>| Placement {
            schema_version: 1,
            at: NOW - ago,
            lane: lane.into(),
            target: "host-b".into(),
            account: None,
            restart: false,
            generation: 1,
            by: "host-a".into(),
            headroom,
            void: false,
            harness: None,
            no_launch: false,
        };
        let i = Inputs {
            machines: Vec::new(),
            register: vec![
                p("a", 10, Some(0.4)),
                p("b", 10, None),
                p("c", 20_000, Some(0.4)),
            ],
            rules: hunger::allowed(None, &hunger::Limits::default(), 1, NOW).rules(
                &hunger::Limits::default(),
                20,
                60,
            ),
        };
        let got: Vec<(String, String)> = placed(&i, NOW)
            .into_iter()
            .map(|p| (p.lane, p.why))
            .collect();
        let want = [
            ("a", "headroom 0.40"),
            ("b", "named by hand"),
            ("c", "it has not started there"),
        ];
        assert_eq!(got, want.map(|(l, w)| (l.to_owned(), w.to_owned())));
    }

    #[test]
    fn a_new_lane_is_leased_to_its_target_at_generation_one() {
        let l = lease_for(
            None,
            "host-a",
            "l1",
            "host-b",
            &TakeRequest::default(),
            NOW,
            60,
        )
        .unwrap();
        assert_eq!((l.owner.as_str(), l.generation), ("host-b", 1));
        assert_eq!(l.moved_from, None);
    }

    #[test]
    fn a_restart_raises_the_generation_and_names_the_machine_it_left() {
        let held = lease("host-a", 3, NOW + 600);
        let moved = lease_for(
            Some(&held),
            "host-a",
            "l1",
            "host-b",
            &TakeRequest::default(),
            NOW,
            60,
        )
        .unwrap();
        assert_eq!(moved.owner, "host-b");
        assert_eq!(moved.generation, 4);
        assert_eq!(moved.moved_from.as_deref(), Some("host-a"));
        assert_eq!(moved.session, None);
        let here = lease_for(
            Some(&held),
            "host-a",
            "l1",
            "host-a",
            &TakeRequest::default(),
            NOW,
            60,
        )
        .unwrap();
        assert_eq!((here.generation, here.moved_from), (4, None));
    }

    #[test]
    fn another_machines_live_lease_is_refused_and_an_expired_one_is_taken() {
        let theirs = lease("host-c", 2, NOW + 600);
        let e = lease_for(
            Some(&theirs),
            "host-a",
            "l1",
            "host-b",
            &TakeRequest::default(),
            NOW,
            60,
        )
        .unwrap_err();
        assert!(e.starts_with("host-c holds lane l1"), "{e}");
        let expired = lease("host-c", 2, NOW - 1);
        let l = lease_for(
            Some(&expired),
            "host-a",
            "l1",
            "host-b",
            &TakeRequest::default(),
            NOW,
            60,
        )
        .unwrap();
        assert_eq!((l.owner.as_str(), l.generation), ("host-b", 3));
    }

    #[test]
    fn the_register_reads_every_machines_file_oldest_first() {
        let d = tempfile::tempdir().unwrap();
        let p = |by: &str, at: i64| Placement {
            schema_version: 1,
            at,
            lane: format!("l{at}"),
            target: "host-b".into(),
            account: None,
            restart: false,
            generation: 1,
            by: by.into(),
            headroom: None,
            void: false,
            harness: None,
            no_launch: false,
        };
        record(d.path(), &p("host-b", 3)).unwrap();
        record(d.path(), &p("host-a", 2)).unwrap();
        record(d.path(), &p("host-b", 1)).unwrap();
        let at: Vec<i64> = register(d.path()).unwrap().iter().map(|p| p.at).collect();
        assert_eq!(at, [1, 2, 3]);
        assert_eq!(register(&d.path().join("none")).unwrap().len(), 0);
        assert_eq!(
            bus_line(&p("host-a", 2)),
            "lane l2 starts on host-b, by hand"
        );
    }
}
