//! The link health of one bus lane on one computer (`health.v2`): what
//! arrived from each other computer, and what each other computer reports
//! it last received from this one. `abusd` writes it to
//! `state/agent-bus/health/<bus>.json` (shared spaces:
//! `<bus>@<space>.json`); `foremain bus status`, `foremain top` and
//! `foremain bus watch` read it.
//!
//! Both directions are judged from evidence, never from whether a process
//! runs: "from" by what arrived here, "to" by the other computer's own
//! report, carried on its canary. A link where one direction delivers and the
//! other does not is degraded, and says which.
//!
//! No I/O: the caller passes the time.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The schema version abusd writes. Version 1 files (the agent-bus daemon's)
/// have no `schema` key and read as 1.
pub const SCHEMA: u32 = 2;
/// Seconds between canaries, by default.
pub const CANARY_SECONDS: u64 = 30;
/// A direction is degraded when nothing crossed it for this long.
pub const DEGRADED_SECONDS: i64 = 300;
/// A dialing daemon whose lane heard nothing from any peer for this long
/// exits so its service manager restarts it.
pub const STALE_SECONDS: i64 = 900;
/// Reconnects are counted over this window.
pub const RECONNECT_WINDOW: i64 = 3600;

/// What a canary says about its sender. Signed as it is serialized here, so
/// its fields and their order are wire format, shared with the agent-bus
/// daemon: a field added here would make agent-bus reject the signature.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Canary {
    pub machine: String,
    pub party: String,
    /// Sender's clock, seconds.
    pub ts: i64,
    /// The sender's internal buses, sorted: differs from ours = drift.
    pub buses: Vec<String>,
    /// SHA-256 over the sorted key IDs in the sender's trust.json.
    pub trust_hash: String,
}

/// What a computer last received from one other computer, as it reports it
/// beside its canary.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Heard {
    /// When it last received anything from that computer, in the reporter's
    /// clock.
    pub last: i64,
    /// The id of the last event it received from that computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_event: Option<String>,
}

/// What one computer knows about another on one lane.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeerHealth {
    /// When its last canary arrived (this computer's clock).
    pub last_canary: Option<i64>,
    /// When its last event arrived.
    pub last_event: Option<i64>,
    /// How its configuration differs from ours, if it does.
    pub drift: Option<String>,
    /// The id of the last event that arrived from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_event_id: Option<String>,
    /// Whether its canaries report what it hears (agent-bus builds do not).
    #[serde(default)]
    pub reports_heard: bool,
    /// When its last report arrived (this computer's clock).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report_at: Option<i64>,
    /// When, by its last report, it last received from this computer,
    /// converted to this computer's clock. `None` with `reports_heard`: it
    /// has never received from this computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heard_me: Option<i64>,
    /// The id of the last event of ours it reports receiving.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heard_me_event: Option<String>,
    /// Whether its daemon is announced on the link now (liveliness).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub up: Option<bool>,
    /// When it appeared on the link, over the last hour.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub appeared: Vec<i64>,
}

impl PeerHealth {
    /// The latest time anything arrived from it.
    pub fn last_heard(&self) -> Option<i64> {
        self.last_canary.max(self.last_event)
    }

    /// Times it appeared on the link in the last hour, the first one not
    /// counted: the number of reconnects.
    pub fn reconnects(&self, now: i64) -> usize {
        self.appeared
            .iter()
            .filter(|t| now - **t <= RECONNECT_WINDOW)
            .count()
            .saturating_sub(1)
    }
}

/// The last repair step a daemon took on a lane.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Repair {
    /// `redial`, `drop-session`, `restart`, `ssh-sync`, or `healed`.
    pub step: String,
    pub peer: String,
    pub at: i64,
    pub detail: String,
}

/// The last ssh fallback run on a lane.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fallback {
    pub host: String,
    pub at: i64,
    pub pulled: usize,
    pub pushed: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The health file of one lane.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Health {
    /// 2 for this format; absent (1) in the agent-bus daemon's files.
    #[serde(default = "schema_one")]
    pub schema: u32,
    pub bus: String,
    pub ns: String,
    pub me: String,
    pub started: i64,
    pub updated: i64,
    pub stale_after: i64,
    #[serde(default = "default_degraded")]
    pub degraded_after: i64,
    /// Whether this computer dials (has connect endpoints).
    #[serde(default)]
    pub dials: bool,
    pub peers: BTreeMap<String, PeerHealth>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repair: Option<Repair>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback: Option<Fallback>,
}

fn schema_one() -> u32 {
    1
}

fn default_degraded() -> i64 {
    DEGRADED_SECONDS
}

/// The state of one direction of a link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dir {
    /// Delivering: the last delivery was at `last`.
    Ok { last: i64 },
    /// Nothing crossed since `since`; `last` is the last delivery, if any.
    Late { last: Option<i64>, since: i64 },
    /// No evidence either way, and why.
    Unknown(String),
}

impl Dir {
    pub fn is_late(&self) -> bool {
        matches!(self, Dir::Late { .. })
    }
}

/// Both directions between this computer and one peer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkView {
    pub peer: String,
    /// From the peer to this computer.
    pub from: Dir,
    /// From this computer to the peer.
    pub to: Dir,
}

/// How events cross on a lane now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Both directions deliver to every peer.
    Live,
    /// A direction is late and the ssh fallback copied in the last
    /// `degraded_after` seconds.
    Ssh,
    /// A direction is late and nothing carries it.
    Off,
}

impl Mode {
    pub fn word(self) -> &'static str {
        match self {
            Mode::Live => "live",
            Mode::Ssh => "ssh fallback",
            Mode::Off => "off",
        }
    }
}

impl Health {
    /// A fresh record for a lane, expecting the given peers.
    pub fn new(bus: &str, ns: &str, me: &str, started: i64, expected: &[String]) -> Health {
        Health {
            schema: SCHEMA,
            bus: bus.into(),
            ns: ns.into(),
            me: me.into(),
            started,
            updated: started,
            stale_after: STALE_SECONDS,
            degraded_after: DEGRADED_SECONDS,
            dials: false,
            peers: expected
                .iter()
                .map(|m| (m.clone(), PeerHealth::default()))
                .collect(),
            repair: None,
            fallback: None,
        }
    }

    /// The name of the file this lane's record is written to.
    pub fn file_name(&self) -> String {
        match self.ns.strip_prefix("shared/") {
            Some(space) => format!("{}@{space}.json", self.bus),
            None => format!("{}.json", self.bus),
        }
    }

    /// Records a canary that arrived at `now`, with the drift it shows
    /// against our own view and, when it carries one, its sender's report of
    /// what it last received from each computer.
    pub fn canary(
        &mut self,
        c: &Canary,
        heard: Option<&BTreeMap<String, Heard>>,
        now: i64,
        mine: (&[String], &str),
    ) {
        let (my_buses, my_trust) = mine;
        let mut drift = vec![];
        if c.buses != my_buses {
            drift.push(format!("buses {:?} vs ours {:?}", c.buses, my_buses));
        }
        if c.trust_hash != my_trust {
            drift.push(format!("trust {} vs ours {my_trust}", c.trust_hash));
        }
        let me = self.me.clone();
        let p = self.peers.entry(c.machine.clone()).or_default();
        p.last_canary = Some(now);
        p.drift = (!drift.is_empty()).then(|| drift.join("; "));
        if let Some(map) = heard {
            p.reports_heard = true;
            p.report_at = Some(now);
            // Its clock may differ from ours: carry the age it reports
            // (its canary's ts less its last receipt), not its timestamp.
            if let Some(h) = map.get(&me) {
                p.heard_me = Some(now - (c.ts - h.last).max(0));
                p.heard_me_event.clone_from(&h.last_event);
            } else {
                p.heard_me = None;
                p.heard_me_event = None;
            }
            }
        }
        self.updated = now;
    }

    /// Records an event that arrived from a machine.
    pub fn event(&mut self, machine: &str, id: &str, now: i64) {
        let p = self.peers.entry(machine.to_string()).or_default();
        p.last_event = Some(now);
        p.last_event_id = Some(id.to_string());
        self.updated = now;
    }

    /// Records a peer's daemon appearing on or leaving the link.
    pub fn presence(&mut self, machine: &str, up: bool, now: i64) {
        let p = self.peers.entry(machine.to_string()).or_default();
        p.up = Some(up);
        if up {
            p.appeared.retain(|t| now - *t <= RECONNECT_WINDOW);
            p.appeared.push(now);
        }
    }

    /// What this computer reports beside its canary: when it last received
    /// from each other computer.
    pub fn heard(&self) -> BTreeMap<String, Heard> {
        self.peers
            .iter()
            .filter_map(|(m, p)| {
                p.last_heard().map(|last| {
                    (
                        m.clone(),
                        Heard {
                            last,
                            last_event: p.last_event_id.clone(),
                        },
                    )
                })
            })
            .collect()
    }

    /// From a peer to this computer: late when nothing arrived for
    /// `degraded_after` (from start-up, for a peer never heard).
    pub fn from_dir(&self, p: &PeerHealth, now: i64) -> Dir {
        let last = p.last_heard();
        let base = last.unwrap_or(self.started);
        if now - base > self.degraded_after {
            Dir::Late { last, since: base }
        } else {
            match last {
                Some(l) => Dir::Ok { last: l },
                None => Dir::Unknown("not heard from yet".into()),
            }
        }
    }

    /// From this computer to a peer, by the peer's own report: late when,
    /// at its last report, it had received nothing from here for
    /// `degraded_after`. Unknown when it does not report, or its last report
    /// is itself older than `degraded_after` (the other direction is then
    /// late too).
    pub fn to_dir(&self, p: &PeerHealth, now: i64) -> Dir {
        if !p.reports_heard {
            return Dir::Unknown("it does not report what it receives".into());
        }
        let Some(at) = p.report_at else {
            return Dir::Unknown("no report yet".into());
        };
        let since = p.heard_me.unwrap_or(self.started);
        if at - since > self.degraded_after {
            return Dir::Late {
                last: p.heard_me,
                since,
            };
        }
        if now - at > self.degraded_after {
            return Dir::Unknown(format!("no report from it for {}s", now - at));
        }
        match p.heard_me {
            Some(l) => Dir::Ok { last: l },
            None => Dir::Unknown("it has not received from here yet".into()),
        }
    }

    /// Both directions to every peer.
    pub fn links(&self, now: i64) -> Vec<LinkView> {
        self.peers
            .iter()
            .map(|(m, p)| LinkView {
                peer: m.clone(),
                from: self.from_dir(p, now),
                to: self.to_dir(p, now),
            })
            .collect()
    }

    /// Whether any direction to any peer is late.
    pub fn degraded(&self, now: i64) -> bool {
        self.links(now)
            .iter()
            .any(|l| l.from.is_late() || l.to.is_late())
    }

    /// How events cross on this lane now.
    pub fn mode(&self, now: i64) -> Mode {
        if !self.degraded(now) {
            return Mode::Live;
        }
        match &self.fallback {
            Some(f) if f.error.is_none() && now - f.at <= self.degraded_after => Mode::Ssh,
            _ => Mode::Off,
        }
    }

    /// Why the lane is stale, if nothing arrived from any expected peer for
    /// `stale_after` seconds (counting from start-up for a peer never heard).
    /// `None` when healthy or when there is no peer to hear from.
    pub fn stale(&self, now: i64) -> Option<String> {
        if self.peers.is_empty() {
            return None;
        }
        let newest = self
            .peers
            .values()
            .map(|p| p.last_heard().unwrap_or(self.started))
            .max()
            .unwrap_or(self.started);
        let age = now - newest;
        (age > self.stale_after).then(|| {
            format!(
                "nothing from {} on {} {} for {age}s (limit {}s)",
                self.peers.keys().cloned().collect::<Vec<_>>().join(", "),
                self.bus,
                self.ns,
                self.stale_after
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn canary(machine: &str, ts: i64) -> Canary {
        Canary {
            machine: machine.into(),
            party: "p".into(),
            ts,
            buses: vec!["goat".into()],
            trust_hash: "t".into(),
        }
    }

    const MINE: (&[String], &str) = (&[], "t");

    fn heard_of(m: &str, last: i64) -> BTreeMap<String, Heard> {
        BTreeMap::from([(
            m.to_string(),
            Heard {
                last,
                last_event: Some("E1".into()),
            },
        )])
    }

    /// The 4 Dec shape: events from the workhorse arrive at the laptop, but
    /// the workhorse's canaries report it has heard nothing from the laptop
    /// for 18 minutes. The laptop's record says from-workhorse delivers and
    /// to-workhorse is late, by the workhorse's own clock, whatever the
    /// offset between the two clocks.
    #[test]
    fn one_way_loss_shows_on_the_side_that_still_receives() {
        let buses = vec!["goat".to_string()];
        let mine = (buses.as_slice(), "t");
        let mut h = Health::new("goat", "internal", "laptop", 0, &["workhorse".into()]);
        // The workhorse's clock runs 500 s ahead of the laptop's.
        let skew = 500;
        h.canary(
            &canary("workhorse", 1_000 + skew),
            Some(&heard_of("laptop", 990 + skew)),
            1_000,
            mine,
        );
        let l = &h.links(1_000)[0];
        assert_eq!(l.to, Dir::Ok { last: 990 });
        assert!(!h.degraded(1_000));
        // 18 minutes later: canaries keep arriving, the report does not move.
        let t = 1_000 + 18 * 60;
        h.canary(
            &canary("workhorse", t + skew),
            Some(&heard_of("laptop", 990 + skew)),
            t,
            mine,
        );
        let l = &h.links(t)[0];
        assert_eq!(l.from, Dir::Ok { last: t });
        assert_eq!(
            l.to,
            Dir::Late {
                last: Some(990),
                since: 990
            }
        );
        assert!(h.degraded(t));
        assert_eq!(h.mode(t), Mode::Off);
        h.fallback = Some(Fallback {
            host: "workhorse".into(),
            at: t,
            pulled: 0,
            pushed: 3,
            error: None,
        });
        assert_eq!(h.mode(t), Mode::Ssh);
        // The canary itself still carried no drift.
        assert_eq!(h.peers["workhorse"].drift, None);
    }

    /// An agent-bus peer sends canaries without a report: "to" is unknown,
    /// never late, and only "from" can degrade the lane.
    #[test]
    fn a_peer_without_reports_leaves_to_unknown() {
        let mut h = Health::new("goat", "internal", "laptop", 0, &["workhorse".into()]);
        h.canary(&canary("workhorse", 100), None, 100, MINE);
        assert!(matches!(h.links(100)[0].to, Dir::Unknown(_)));
        assert!(!h.degraded(100));
        assert!(h.links(100 + DEGRADED_SECONDS + 1)[0].from.is_late());
    }

    /// When nothing arrives from the peer, its last report is old evidence:
    /// "to" turns unknown instead of late, and "from" is late.
    #[test]
    fn an_old_report_is_not_evidence() {
        let mut h = Health::new("goat", "internal", "laptop", 0, &["workhorse".into()]);
        h.canary(
            &canary("workhorse", 100),
            Some(&heard_of("laptop", 99)),
            100,
            MINE,
        );
        let later = 100 + DEGRADED_SECONDS + 5;
        let l = &h.links(later)[0];
        assert!(l.from.is_late());
        assert!(matches!(l.to, Dir::Unknown(_)), "{:?}", l.to);
    }

    #[test]
    fn heard_reports_the_last_arrival_and_event_per_peer() {
        let mut h = Health::new(
            "goat",
            "internal",
            "laptop",
            0,
            &["workhorse".into(), "pi".into()],
        );
        h.event("workhorse", "01EVENT", 50);
        h.canary(&canary("workhorse", 60), None, 70, MINE);
        let r = h.heard();
        assert_eq!(r.len(), 1, "a peer never heard is not reported");
        assert_eq!(
            r["workhorse"],
            Heard {
                last: 70,
                last_event: Some("01EVENT".into())
            }
        );
    }

    #[test]
    fn reconnects_count_appearances_in_the_last_hour() {
        let mut h = Health::new("goat", "internal", "laptop", 0, &["workhorse".into()]);
        for t in [10, 20, 30, 4_000] {
            h.presence("workhorse", true, t);
            h.presence("workhorse", false, t + 1);
        }
        let p = &h.peers["workhorse"];
        assert_eq!(p.up, Some(false));
        // At 4,000 s, only 4,000 is within the hour: one appearance, no reconnect.
        assert_eq!(p.reconnects(4_000), 0);
        h.presence("workhorse", true, 4_010);
        assert_eq!(h.peers["workhorse"].reconnects(4_010), 1);
    }

    /// A version 1 file (the agent-bus daemon's) still reads.
    #[test]
    fn reads_a_version_1_file() {
        let v1 = r#"{"bus":"goat","ns":"internal","me":"laptop","started":1,"updated":2,"stale_after":900,
            "peers":{"workhorse":{"last_canary":2,"last_event":null,"drift":null}}}"#;
        let h: Health = serde_json::from_str(v1).unwrap();
        assert_eq!(h.schema, 1);
        assert_eq!(h.degraded_after, DEGRADED_SECONDS);
        assert!(!h.peers["workhorse"].reports_heard);
        let back: Health = serde_json::from_str(&serde_json::to_string(&h).unwrap()).unwrap();
        assert_eq!(back, h);
    }

    #[test]
    fn staleness_counts_from_start_up_and_any_arrival() {
        let mut h = Health::new("goat", "internal", "alpha", 1_000, &["beta".into()]);
        assert_eq!(
            h.stale(1_000 + STALE_SECONDS),
            None,
            "grace period from start-up"
        );
        assert!(h.stale(1_001 + STALE_SECONDS).unwrap().contains("beta"));
        h.event("beta", "E", 3_000);
        assert_eq!(h.stale(3_000 + STALE_SECONDS), None);
        assert_eq!(
            Health::new("solo", "internal", "alpha", 0, &[]).stale(1 << 40),
            None
        );
    }
}
