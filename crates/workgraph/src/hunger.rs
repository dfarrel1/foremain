//! Hunger (design 46): how hard foremAIn uses the capacity a deployment
//! has. One level, with any value set on its own, held under the limits the
//! deployment's config gives. [`crate::goldilocks`] reads the result.
//!
//! A setting is one line of a register, one file per writing machine; the
//! setting in force is the newest line of all of them. No file has two
//! writers, so two machines that set it at once never conflict.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use foremain_core::placement::Rules;

use crate::goldilocks::Band;

/// The version of [`Entry`].
pub const ENTRY_SCHEMA_VERSION: u32 = 1;

/// How hard foremAIn uses the capacity there is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    /// Nothing new starts; running lanes finish.
    #[default]
    Off,
    /// One machine, a little of each account.
    Low,
    /// The machines that are up, most of each account.
    Medium,
    /// One more machine at a time, nearly all of each account.
    High,
    /// Everything the deployment's limits allow.
    Max,
}

impl Level {
    /// Every level, least first.
    pub const ALL: [Level; 5] = [
        Level::Off,
        Level::Low,
        Level::Medium,
        Level::High,
        Level::Max,
    ];

    /// Its name, as typed and shown.
    pub fn name(self) -> &'static str {
        match self {
            Level::Off => "off",
            Level::Low => "low",
            Level::Medium => "medium",
            Level::High => "high",
            Level::Max => "max",
        }
    }

    /// The level of this name.
    pub fn parse(s: &str) -> Option<Level> {
        Level::ALL.into_iter().find(|l| l.name() == s)
    }

    /// Live sessions an account may carry before it gets no new lane.
    pub fn lanes_per_account(self) -> u32 {
        match self {
            Level::Off => 0,
            Level::Low => 2,
            Level::Medium => 4,
            Level::High => 8,
            Level::Max => 12,
        }
    }

    /// An account whose fullest usage window is at or past this percent
    /// gets no new lane.
    pub fn ceiling(self) -> f64 {
        match self {
            Level::Off => 0.0,
            Level::Low => 50.0,
            Level::Medium => 70.0,
            Level::High => 85.0,
            Level::Max => 90.0,
        }
    }

    /// Work machines allowed with `up` running now, before the limit.
    fn machines(self, up: u32, limit: Option<u32>) -> u32 {
        match self {
            Level::Off | Level::Medium => up,
            Level::Low => 1,
            Level::High => up.saturating_add(1),
            Level::Max => limit.unwrap_or(up),
        }
    }
}

/// The `hunger` section of the user config: what this deployment can ever
/// allow. Every level stays under it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    /// Most work machines, counting every one that is up; none is added
    /// beyond those up when absent.
    pub max_machines: Option<u32>,
    /// Most live sessions on one account.
    pub max_lanes_per_account: Option<u32>,
    /// The accounts new lanes may use; every signed-in account when empty.
    pub accounts: Vec<String>,
    /// Monthly spend on all work machines, US dollars (design 46.3); none is
    /// added without it.
    pub spend_cap_usd: Option<f64>,
    /// UTC windows (`22:00-06:00`) in which `high` may start lanes in bursts.
    /// They shape that level only and are no limit: `max` and a burst set on
    /// its own hold at any hour.
    pub burst_windows: Vec<String>,
    /// How long a session is idle before it is proposed for closing.
    pub idle_after: String,
    /// The load per core a machine is held within.
    pub band: Band,
    /// A machine's own band, by name.
    pub machine_bands: BTreeMap<String, Band>,
    /// What an idle focus lane is told (design 46.8); [`FOCUS_PROMPT`] when
    /// absent.
    pub focus_prompt: Option<String>,
}

/// What an idle focus lane is told when the config gives no text.
pub const FOCUS_PROMPT: &str = "Keep going: do the next step of your work now. If you wait on a review, CI or another lane, do the next independent piece of work meanwhile. Answer any review that blocks your own pull requests first.";

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_machines: None,
            max_lanes_per_account: None,
            accounts: Vec::new(),
            spend_cap_usd: None,
            burst_windows: Vec::new(),
            idle_after: "2h".into(),
            band: Band::default(),
            machine_bands: BTreeMap::new(),
            focus_prompt: None,
        }
    }
}

/// Minutes of the day of an `HH:MM`.
fn minutes(s: &str) -> Option<i64> {
    let (h, m) = s.trim().split_once(':')?;
    let (h, m): (i64, i64) = (h.parse().ok()?, m.parse().ok()?);
    ((0..24).contains(&h) && (0..60).contains(&m)).then_some(h * 60 + m)
}

fn window(s: &str) -> Option<(i64, i64)> {
    let (a, b) = s.split_once('-')?;
    let (a, b) = (minutes(a)?, minutes(b)?);
    (a != b).then_some((a, b))
}

impl Limits {
    /// The first value that cannot be used, naming its key.
    pub fn check(&self) -> Result<(), String> {
        if let Some(w) = self.burst_windows.iter().find(|w| window(w).is_none()) {
            return Err(format!(
                "hunger.burst_windows: {w:?} is not a UTC window such as 22:00-06:00"
            ));
        }
        self.idle_secs()?;
        if self
            .focus_prompt
            .as_ref()
            .is_some_and(|p| p.trim().is_empty() || p.contains(char::is_control))
        {
            return Err("hunger.focus_prompt: must be one line of text".into());
        }
        check_cap("hunger.spend_cap_usd", self.spend_cap_usd)?;
        self.band.check("hunger.band")?;
        self.machine_bands
            .iter()
            .try_for_each(|(m, b)| b.check(&format!("hunger.machine_bands.{m}")))
    }

    /// `idle_after` in seconds.
    pub fn idle_secs(&self) -> Result<i64, String> {
        crate::secs(&self.idle_after)
            .filter(|s| *s > 0)
            .ok_or_else(|| {
                format!(
                    "hunger.idle_after: {:?} is not a duration such as 45m or 2h",
                    self.idle_after
                )
            })
    }

    /// The band of one machine.
    pub fn band_of(&self, machine: &str) -> Band {
        self.machine_bands
            .get(machine)
            .copied()
            .unwrap_or(self.band)
    }

    fn in_burst_window(&self, now: i64) -> bool {
        let t = now.rem_euclid(86_400) / 60;
        self.burst_windows
            .iter()
            .filter_map(|w| window(w))
            .any(|(a, b)| {
                if a < b {
                    (a..b).contains(&t)
                } else {
                    t >= a || t < b
                }
            })
    }
}

fn check_cap(key: &str, v: Option<f64>) -> Result<(), String> {
    match v {
        Some(c) if !c.is_finite() || c < 0.0 => {
            Err(format!("{key}: {c} is not an amount of US dollars"))
        }
        _ => Ok(()),
    }
}

/// Values set on their own, in place of the level's.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Overrides {
    /// Most work machines, counting every one that is up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_machines: Option<u32>,
    /// Most live sessions on one account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_lanes_per_account: Option<u32>,
    /// The accounts new lanes may use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accounts: Option<Vec<String>>,
    /// Whether lanes may start in bursts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub burst: Option<bool>,
    /// Monthly spend on all work machines, US dollars.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spend_cap_usd: Option<f64>,
}

impl Overrides {
    /// Nothing is set.
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// These values, with each one `over` sets in its place.
    #[must_use]
    pub fn with(&self, over: &Overrides) -> Overrides {
        Overrides {
            max_machines: over.max_machines.or(self.max_machines),
            max_lanes_per_account: over.max_lanes_per_account.or(self.max_lanes_per_account),
            accounts: over.accounts.clone().or_else(|| self.accounts.clone()),
            burst: over.burst.or(self.burst),
            spend_cap_usd: over.spend_cap_usd.or(self.spend_cap_usd),
        }
    }

    /// Each value set, as `name value`.
    pub fn words(&self) -> Vec<String> {
        let mut v = Vec::new();
        if let Some(n) = self.max_machines {
            v.push(format!("max-machines {n}"));
        }
        if let Some(n) = self.max_lanes_per_account {
            v.push(format!("max-lanes-per-account {n}"));
        }
        if let Some(a) = &self.accounts {
            v.push(format!("accounts {}", a.join(",")));
        }
        if let Some(b) = self.burst {
            v.push(format!("burst {}", if b { "on" } else { "off" }));
        }
        if let Some(c) = self.spend_cap_usd {
            v.push(format!("spend-cap {c}"));
        }
        v
    }
}

/// One setting: a line of `registers/hunger/<machine>.jsonl`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// Always [`ENTRY_SCHEMA_VERSION`].
    pub schema_version: u32,
    /// When (Unix seconds).
    pub at: i64,
    /// The machine it was set on.
    pub machine: String,
    /// The level.
    pub level: Level,
    /// The values set on their own.
    #[serde(default, skip_serializing_if = "Overrides::is_empty")]
    pub overrides: Overrides,
    /// The keeper carries out goldilocks' start and stop cards (design
    /// 46.7); off, it only proposes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub act: bool,
    /// The focus lanes, sorted: the keeper tells each to go on when it sits
    /// idle at its prompt (design 46.8).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub focus: Vec<String>,
}

/// The entries of one register file. A line that does not parse is an
/// error: skipping it could bring an older setting back in force.
pub fn parse(text: &str) -> Result<Vec<Entry>, String> {
    text.lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
        .map(|(i, l)| {
            serde_json::from_str::<Entry>(l)
                .map_err(|e| format!("line {}: {e}", i + 1))
                .and_then(|e| {
                    if e.schema_version == ENTRY_SCHEMA_VERSION {
                        Ok(e)
                    } else {
                        Err(format!(
                            "line {}: schema_version {} is not {ENTRY_SCHEMA_VERSION}",
                            i + 1,
                            e.schema_version
                        ))
                    }
                })
        })
        .collect()
}

/// Oldest first; entries of one second go by machine name.
pub fn sort(entries: &mut [Entry]) {
    entries.sort_by(|a, b| a.at.cmp(&b.at).then_with(|| a.machine.cmp(&b.machine)));
}

/// The entry a `set` writes. Naming a level starts from that level's own
/// values; without one, the current level and values stay and `over`
/// changes what it sets. Its time is always after the current entry's, so
/// a machine whose clock is behind still takes effect.
pub fn next(
    current: Option<&Entry>,
    level: Option<Level>,
    over: &Overrides,
    machine: &str,
    now: i64,
) -> Entry {
    let base = match (level, current) {
        (None, Some(c)) => c.overrides.clone(),
        _ => Overrides::default(),
    };
    Entry {
        schema_version: ENTRY_SCHEMA_VERSION,
        at: current.map_or(now, |c| now.max(c.at + 1)),
        machine: machine.to_owned(),
        level: level.or(current.map(|c| c.level)).unwrap_or_default(),
        overrides: base.with(over),
        act: current.is_some_and(|c| c.act),
        focus: current.map_or_default(|c| c.focus.clone()),
    }
}

/// The entry `hunger focus add|remove` writes: the current setting with
/// `add` in its focus lanes and `remove` out of them.
pub fn with_focus(
    current: Option<&Entry>,
    add: &[String],
    remove: &[String],
    machine: &str,
    now: i64,
) -> Entry {
    let mut e = next(current, None, &Overrides::default(), machine, now);
    e.focus.extend_from_slice(add);
    e.focus.retain(|l| !remove.contains(l));
    e.focus.sort();
    e.focus.dedup();
    e
}

/// The entry `hunger act on|off` writes: the current level and values,
/// with acting turned on or off.
pub fn with_act(current: Option<&Entry>, act: bool, machine: &str, now: i64) -> Entry {
    Entry {
        act,
        ..next(current, None, &Overrides::default(), machine, now)
    }
}

/// The entry that last turned acting on or off; none when it never was.
pub fn act_set(entries: &[Entry]) -> Option<&Entry> {
    let mut was = false;
    let mut by = None;
    for e in entries {
        if e.act != was {
            by = Some(e);
            was = e.act;
        }
    }
    by
}

/// What is allowed now: the level and the values set on their own, under
/// the deployment's limits.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Allowed {
    /// The level.
    pub level: Level,
    /// Work machines.
    pub machines: u32,
    /// Live sessions on one account.
    pub lanes_per_account: u32,
    /// An account at or past this percent gets no new lane.
    pub ceiling: f64,
    /// The accounts new lanes may use; `None` for every signed-in account.
    pub accounts: Option<Vec<String>>,
    /// Lanes may start in bursts now.
    pub burst: bool,
    /// Monthly spend on all work machines, US dollars.
    pub spend_cap_usd: Option<f64>,
    /// More machines than are up were asked for and `max_machines` permits
    /// them, but no spend cap does.
    #[serde(skip)]
    pub needs_spend_cap: bool,
    /// Each value the deployment's limits lowered, in words.
    pub held: Vec<String>,
}

impl Allowed {
    /// Whether a new lane may use this account.
    pub fn account_ok(&self, name: &str) -> bool {
        self.accounts
            .as_ref()
            .is_none_or(|a| a.iter().any(|x| x == name))
    }

    /// The placement rules (design 48.4) this allows under `limits`, with
    /// `min_disk_gib` free disk needed and heartbeats written every
    /// `heartbeat_secs`: a heartbeat older than two is not read, and a
    /// placement whose session has not appeared after three stops counting.
    pub fn rules(&self, limits: &Limits, min_disk_gib: u64, heartbeat_secs: i64) -> Rules {
        Rules {
            level: self.level.name().to_owned(),
            starts_new: self.level != Level::Off,
            machines: Some(self.machines),
            lanes_per_account: self.lanes_per_account,
            max_lanes_per_account: limits.max_lanes_per_account,
            ceiling: self.ceiling,
            accounts: self.accounts.clone(),
            burst: self.burst,
            min_disk_gib,
            high: limits.band.high,
            machine_high: limits
                .machine_bands
                .iter()
                .map(|(m, b)| (m.clone(), b.high))
                .collect(),
            fresh_secs: heartbeat_secs.saturating_mul(2),
            start_secs: heartbeat_secs.saturating_mul(3),
        }
    }
}

/// What `entry` allows under `limits`, with `up` machines running at `now`.
/// No entry is the level `off`.
pub fn allowed(entry: Option<&Entry>, limits: &Limits, up: u32, now: i64) -> Allowed {
    let level = entry.map_or_else(Level::default, |e| e.level);
    let none = Overrides::default();
    let o = entry.map_or(&none, |e| &e.overrides);
    let mut held = Vec::new();
    let mut cap = |name: &str, want: u32, limit: Option<u32>, asked: bool| match limit {
        Some(l) if l < want => {
            if asked {
                held.push(format!("{name} {want} is held to {l}"));
            }
            l
        }
        _ => want,
    };
    let machines = cap(
        "max-machines",
        o.max_machines
            .unwrap_or_else(|| level.machines(up, limits.max_machines)),
        Some(limits.max_machines.unwrap_or(up)),
        o.max_machines.is_some(),
    );
    let lanes = cap(
        "max-lanes-per-account",
        o.max_lanes_per_account
            .unwrap_or_else(|| level.lanes_per_account()),
        limits.max_lanes_per_account,
        o.max_lanes_per_account.is_some(),
    );
    let accounts = match (&o.accounts, limits.accounts.is_empty()) {
        (None, true) => None,
        (None, false) => Some(limits.accounts.clone()),
        (Some(a), true) => Some(a.clone()),
        (Some(a), false) => {
            let (ok, no): (Vec<String>, Vec<String>) =
                a.iter().cloned().partition(|x| limits.accounts.contains(x));
            if !no.is_empty() {
                held.push(format!("accounts {} are not allowed here", no.join(",")));
            }
            Some(ok)
        }
    };
    let spend_cap_usd = match (o.spend_cap_usd, limits.spend_cap_usd) {
        (Some(_), None) => {
            held.push("spend-cap has no effect: the deployment sets none".into());
            None
        }
        (Some(a), Some(l)) if a > l => {
            held.push(format!("spend-cap {a} is held to {l}"));
            Some(l)
        }
        (Some(a), Some(_)) => Some(a),
        (None, l) => l,
    };
    // No machine is added unless the limits set both (46.2).
    let needs_spend_cap = machines > up && spend_cap_usd.is_none_or(|c| c <= 0.0);
    if needs_spend_cap {
        held.push(format!(
            "max-machines {machines} is held to the {up} up: no spend cap allows another"
        ));
    }
    Allowed {
        level,
        machines: if needs_spend_cap { up } else { machines },
        lanes_per_account: if level == Level::Off { 0 } else { lanes },
        ceiling: level.ceiling(),
        accounts,
        burst: level != Level::Off
            && o.burst.unwrap_or(match level {
                Level::Max => true,
                Level::High => limits.in_burst_window(now),
                _ => false,
            }),
        spend_cap_usd,
        needs_spend_cap,
        held,
    }
}

/// Refuse a value no deployment could mean.
pub fn check_overrides(o: &Overrides) -> Result<(), String> {
    if o.max_machines == Some(0) || o.max_lanes_per_account == Some(0) {
        return Err(
            "0 is not a limit to set\nwhy: the level off is what stops new lanes\nfix: foremain hunger set off"
                .into(),
        );
    }
    if o.accounts
        .as_ref()
        .is_some_and(|a| a.is_empty() || a.iter().any(|x| x.trim().is_empty()))
    {
        return Err(
            "--accounts names no account\nfix: foremain hunger set --accounts work,team".into(),
        );
    }
    check_cap("--spend-cap", o.spend_cap_usd)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(level: Level, overrides: Overrides) -> Entry {
        Entry {
            schema_version: 1,
            at: 100,
            machine: "host-a".into(),
            level,
            overrides,
            act: false,
            focus: Vec::new(),
        }
    }

    #[test]
    fn focus_lanes_stay_through_every_other_change() {
        let names = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        let a = with_focus(None, &names(&["b", "a", "b"]), &[], "host-a", 100);
        assert_eq!((a.focus.clone(), a.level), (names(&["a", "b"]), Level::Off));
        let set = next(
            Some(&a),
            Some(Level::High),
            &Overrides::default(),
            "host-b",
            200,
        );
        assert_eq!(with_act(Some(&set), true, "host-b", 300).focus, a.focus);
        let less = with_focus(Some(&set), &[], &names(&["a", "not-there"]), "host-a", 400);
        assert_eq!((less.focus, less.level), (names(&["b"]), Level::High));
    }

    #[test]
    fn no_setting_is_off_and_starts_nothing() {
        let a = allowed(None, &Limits::default(), 2, 0);
        assert_eq!(
            (a.level, a.lanes_per_account, a.burst),
            (Level::Off, 0, false)
        );
        // Values set beside `off` start nothing either.
        let o = Overrides {
            max_lanes_per_account: Some(9),
            burst: Some(true),
            ..Overrides::default()
        };
        let a = allowed(Some(&entry(Level::Off, o)), &Limits::default(), 2, 0);
        assert_eq!((a.lanes_per_account, a.burst), (0, false));
    }

    #[test]
    fn each_level_allows_at_least_what_the_one_below_does() {
        let limits = Limits {
            max_machines: Some(6),
            spend_cap_usd: Some(100.0),
            ..Limits::default()
        };
        let all: Vec<Allowed> = Level::ALL
            .into_iter()
            .skip(1)
            .map(|l| allowed(Some(&entry(l, Overrides::default())), &limits, 2, 0))
            .collect();
        assert_eq!(
            all.iter().map(|a| a.machines).collect::<Vec<_>>(),
            [1, 2, 3, 6]
        );
        for w in all.windows(2) {
            assert!(w[0].lanes_per_account < w[1].lanes_per_account);
            assert!(w[0].ceiling < w[1].ceiling);
        }
    }

    #[test]
    fn the_deployments_limits_hold_every_value_and_say_so() {
        let limits = Limits {
            max_machines: Some(2),
            max_lanes_per_account: Some(6),
            accounts: vec!["work".into(), "team".into()],
            spend_cap_usd: Some(100.0),
            ..Limits::default()
        };
        // The level's own values are held without a note: nobody asked for more.
        let a = allowed(
            Some(&entry(Level::Max, Overrides::default())),
            &limits,
            1,
            0,
        );
        assert_eq!((a.machines, a.lanes_per_account), (2, 6));
        assert!(a.held.is_empty(), "{:?}", a.held);
        let o = Overrides {
            max_machines: Some(9),
            max_lanes_per_account: Some(20),
            accounts: Some(vec!["work".into(), "other".into()]),
            spend_cap_usd: Some(500.0),
            burst: None,
        };
        let a = allowed(Some(&entry(Level::Low, o)), &limits, 1, 0);
        assert_eq!((a.machines, a.lanes_per_account), (2, 6));
        assert_eq!(a.accounts, Some(vec!["work".to_owned()]));
        assert_eq!(a.spend_cap_usd, Some(100.0));
        assert_eq!(a.held.len(), 4, "{:?}", a.held);
    }

    #[test]
    fn no_machine_is_added_and_nothing_is_spent_without_the_deployments_word() {
        for l in Level::ALL {
            let o = Overrides {
                spend_cap_usd: Some(50.0),
                ..Overrides::default()
            };
            let a = allowed(Some(&entry(l, o)), &Limits::default(), 2, 0);
            assert!(a.machines <= 2, "{l:?}");
            assert_eq!(a.spend_cap_usd, None);
        }
    }

    #[test]
    fn machines_stay_at_those_up_without_a_spend_cap_and_the_note_says_why() {
        let with = |cap| Limits {
            max_machines: Some(6),
            spend_cap_usd: cap,
            ..Limits::default()
        };
        let own = Overrides {
            max_machines: Some(4),
            ..Overrides::default()
        };
        for (l, o) in [
            (Level::High, Overrides::default()),
            (Level::Max, Overrides::default()),
            (Level::Low, own),
        ] {
            let e = entry(l, o);
            for cap in [None, Some(0.0)] {
                let a = allowed(Some(&e), &with(cap), 2, 0);
                assert_eq!((a.machines, a.needs_spend_cap), (2, true), "{l:?} {cap:?}");
                assert_eq!(a.held.len(), 1, "{:?}", a.held);
                assert!(a.held[0].contains("held to the 2 up"), "{:?}", a.held);
            }
            let a = allowed(Some(&e), &with(Some(100.0)), 2, 0);
            assert!(a.machines > 2 && !a.needs_spend_cap, "{l:?}");
            assert!(a.held.is_empty(), "{:?}", a.held);
        }
        // A level that asks for none beyond those up needs no cap.
        let a = allowed(
            Some(&entry(Level::Medium, Overrides::default())),
            &with(None),
            2,
            0,
        );
        assert!(!a.needs_spend_cap && a.held.is_empty(), "{:?}", a.held);
    }

    #[test]
    fn bursts_follow_the_window_at_high_only() {
        let limits = Limits {
            burst_windows: vec!["22:00-06:00".into()],
            ..Limits::default()
        };
        let at =
            |l, h: i64| allowed(Some(&entry(l, Overrides::default())), &limits, 1, h * 3600).burst;
        assert!(at(Level::High, 23) && at(Level::High, 5));
        assert!(!at(Level::High, 6) && !at(Level::High, 12));
        assert!(!at(Level::Medium, 23) && at(Level::Max, 12));
        // The windows are no limit: a burst set on its own holds at any hour.
        let on = Overrides {
            burst: Some(true),
            ..Overrides::default()
        };
        assert!(allowed(Some(&entry(Level::High, on)), &limits, 1, 12 * 3600).burst);
    }

    #[test]
    fn naming_a_level_starts_fresh_and_a_value_alone_keeps_the_rest() {
        let o = Overrides {
            max_lanes_per_account: Some(6),
            ..Overrides::default()
        };
        let first = next(None, Some(Level::Medium), &o, "host-a", 100);
        let burst = Overrides {
            burst: Some(true),
            ..Overrides::default()
        };
        // A clock behind the last setting's still gives the newest entry.
        let second = next(Some(&first), None, &burst, "host-b", 50);
        assert_eq!(second.at, 101);
        assert_eq!(second.level, Level::Medium);
        assert_eq!(
            second.overrides.words(),
            ["max-lanes-per-account 6", "burst on"]
        );
        let third = next(
            Some(&second),
            Some(Level::High),
            &Overrides::default(),
            "host-a",
            200,
        );
        assert!(third.overrides.is_empty());
    }

    #[test]
    fn acting_is_its_own_switch_and_a_level_change_carries_it() {
        let medium = next(None, Some(Level::Medium), &Overrides::default(), "a", 100);
        assert!(!medium.act && act_set(std::slice::from_ref(&medium)).is_none());
        let on = with_act(Some(&medium), true, "b", 200);
        assert!(on.act && on.level == Level::Medium);
        let high = next(
            Some(&on),
            Some(Level::High),
            &Overrides::default(),
            "a",
            300,
        );
        assert!(high.act, "a level change keeps acting on");
        let off = with_act(Some(&high), false, "a", 400);
        let all = [medium, on.clone(), high, off.clone()];
        assert_eq!(act_set(&all), Some(&off));
        assert_eq!(act_set(&all[..3]), Some(&on));
        // Off is not written, so older lines read as off.
        assert!(!serde_json::to_string(&off).unwrap().contains("act"));
    }

    #[test]
    fn a_register_line_that_does_not_parse_is_an_error() {
        let e = entry(Level::High, Overrides::default());
        let line = serde_json::to_string(&e).unwrap();
        assert_eq!(parse(&format!("{line}\n\n")).unwrap(), [e]);
        assert!(
            parse(&format!("{line}\n{{\"level\""))
                .unwrap_err()
                .starts_with("line 2")
        );
        assert!(parse(&line.replace("\"schema_version\":1", "\"schema_version\":2")).is_err());
        assert!(parse(&line.replace("high", "higher")).is_err());
    }

    #[test]
    fn limits_that_cannot_be_used_are_refused_by_key() {
        let bad = |y: &str| {
            serde_norway::from_str::<Limits>(y)
                .map_err(|e| e.to_string())
                .and_then(|l| l.check())
                .unwrap_err()
        };
        assert!(bad("burst_windows: [late]").contains("burst_windows"));
        assert!(bad("burst_windows: ['25:00-06:00']").contains("burst_windows"));
        assert!(bad("idle_after: soon").contains("idle_after"));
        assert!(bad("spend_cap_usd: -1").contains("spend_cap_usd"));
        assert!(bad("band: {low: 0.9, high: 0.5}").contains("band"));
        assert!(bad("max_machine: 3").contains("max_machine"));
        Limits::default().check().unwrap();
    }
}
