//! The repair ladder, decided from a lane's health record. Each step is
//! taken by the daemon that can take it, and the evidence names the step:
//!
//! 1. `redial`: a dialing daemon whose peer reports it has received nothing
//!    from here (while this side still hears the peer) exits, so its service
//!    manager restarts it and it dials a fresh session.
//! 2. `drop-session`: a listening daemon that hears nothing from a peer whose
//!    daemon is still announced on the link exits, dropping every inbound
//!    session; the dialer reconnects to the restarted listener. It waits half
//!    a limit longer than step 1, so the dialer's redial comes first.
//! 3. The stalled-receive detector (`crate::stall`) exits a daemon that no
//!    longer receives at all, whichever side it is.
//! 4. `ssh-sync`: while any direction is late, the computer with
//!    `fallback_ssh` copies missing events both ways over ssh.
//!
//! Every step is logged and posted on the bus (`crate::main::post`).

use foremain_core::bus::health::{Dir, Health};

/// One step the daemon should take now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Redial { peer: String, why: String },
    DropSession { peer: String, why: String },
}

impl Step {
    pub fn word(&self) -> &'static str {
        match self {
            Step::Redial { .. } => "redial",
            Step::DropSession { .. } => "drop-session",
        }
    }

    pub fn peer(&self) -> &str {
        match self {
            Step::Redial { peer, .. } | Step::DropSession { peer, .. } => peer,
        }
    }

    pub fn why(&self) -> &str {
        match self {
            Step::Redial { why, .. } | Step::DropSession { why, .. } => why,
        }
    }
}

/// The restart step the lane needs now, if any.
pub fn decide(h: &Health, now: i64) -> Option<Step> {
    for l in h.links(now) {
        match (&l.from, &l.to) {
            (Dir::Ok { .. }, Dir::Late { since, .. }) if h.dials => {
                return Some(Step::Redial {
                    why: format!(
                        "{} reports it has received nothing from {} for {}s",
                        l.peer,
                        h.me,
                        now - since
                    ),
                    peer: l.peer,
                });
            }
            (Dir::Late { since, .. }, _)
                if !h.dials
                    && h.peers.get(&l.peer).is_some_and(|p| p.up == Some(true))
                    && now - since > h.degraded_after + h.degraded_after / 2 =>
            {
                return Some(Step::DropSession {
                    why: format!(
                        "nothing from {} for {}s while its daemon is on the link",
                        l.peer,
                        now - since
                    ),
                    peer: l.peer,
                });
            }
            _ => {}
        }
    }
    None
}

/// One line naming each late direction of a lane, for the log and the bus.
pub fn late_summary(h: &Health, now: i64) -> Option<String> {
    let mut parts = vec![];
    for l in h.links(now) {
        if let Dir::Late { since, .. } = l.from {
            parts.push(format!(
                "{} to {}: nothing for {}s",
                l.peer,
                h.me,
                now - since
            ));
        }
        if let Dir::Late { since, .. } = l.to {
            parts.push(format!(
                "{} to {}: {} reports nothing for {}s",
                h.me,
                l.peer,
                l.peer,
                now - since
            ));
        }
    }
    (!parts.is_empty()).then(|| parts.join("; "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use foremain_core::bus::health::{Canary, Heard};
    use std::collections::BTreeMap;

    fn canary(machine: &str, ts: i64) -> Canary {
        Canary {
            machine: machine.into(),
            party: "p".into(),
            ts,
            buses: vec![],
            trust_hash: "t".into(),
        }
    }

    fn report(of: &str, last: i64) -> BTreeMap<String, Heard> {
        BTreeMap::from([(
            of.to_string(),
            Heard {
                last,
                last_event: None,
            },
        )])
    }

    /// The 4 Dec shape on the laptop (the dialer): it hears the workhorse,
    /// the workhorse reports hearing nothing from it. Step 1: redial.
    #[test]
    fn the_dialer_redials_when_the_peer_hears_nothing_from_it() {
        let mut h = Health::new("ops", "internal", "laptop", 0, &["workhorse".into()]);
        h.dials = true;
        h.canary(
            &canary("workhorse", 100),
            Some(&report("laptop", 99)),
            100,
            (&[], "t"),
        );
        assert_eq!(decide(&h, 100), None);
        let t = 100 + h.degraded_after + 60;
        h.canary(
            &canary("workhorse", t),
            Some(&report("laptop", 99)),
            t,
            (&[], "t"),
        );
        let s = decide(&h, t).unwrap();
        assert_eq!(s.word(), "redial");
        assert!(
            s.why()
                .contains("workhorse reports it has received nothing from laptop")
        );
        assert!(late_summary(&h, t).unwrap().contains("laptop to workhorse"));
        // The listener never redials.
        h.dials = false;
        assert_eq!(decide(&h, t), None);
    }

    /// The same outage on the workhorse (the listener): the laptop's daemon
    /// is on the link but nothing arrives. Step 2, after step 1's chance.
    #[test]
    fn the_listener_drops_a_silent_session_after_the_dialer_had_its_chance() {
        let mut h = Health::new("ops", "internal", "workhorse", 0, &["laptop".into()]);
        h.presence("laptop", true, 10);
        h.event("laptop", "E", 20);
        let first = 20 + h.degraded_after + 1;
        assert_eq!(decide(&h, first), None, "the dialer redials first");
        let later = 20 + h.degraded_after * 3 / 2 + 1;
        assert_eq!(decide(&h, later).unwrap().word(), "drop-session");
        // A peer whose daemon is gone from the link is not a stalled session.
        h.presence("laptop", false, later);
        assert_eq!(decide(&h, later), None);
    }
}
