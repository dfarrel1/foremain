//! A lane: one namespace of one bus and the carriers that move its events.
//! Publishing, receiving, catch-up, day-digest repair and the repair ladder.

use crate::core::{
    DigestReply, Envelope, FallbackSsh, INTERNAL, Lane, LegacySource, LogQuery, Machine, Page,
    Policy, RetentionFiles, Trust, check_wire_line, format_ts, line_topic, lock, not_before,
    now_secs, page_key, parse_line, parse_ts, verify,
};
use crate::net::Transport;
use crate::{health, repair, stall, supervised};
use anyhow::Result;
use ed25519_dalek::SigningKey;
use foremain_bus::file::Layout;
use std::future::Future;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tokio::sync::mpsc;

/// One namespace of one bus, and the transports that carry it.
pub(crate) struct LaneCtx<T: Transport> {
    pub(crate) lane: Mutex<Lane>,
    /// Version 1 per-clone files imported into this lane (internal only).
    pub(crate) sources: Mutex<Vec<LegacySource>>,
    /// Key prefix up to and including the bus: agentbus/v1/<party>/internal/<bus>
    /// or agentbus/v1/shared/<space>/<bus>.
    pub(crate) base: String,
    pub(crate) ns: String,
    pub(crate) bus: String,
    /// Parties allowed to sign in this namespace. A team lane's parties
    /// change when the team directory does.
    pub(crate) parties: RwLock<Vec<String>>,
    pub(crate) carriers: Vec<T>,
    /// The team's link session, for a team lane: replaced when the
    /// directory changes who is linked, empty while there is nobody to link
    /// to. Its carrier index is `carriers.len()`.
    pub(crate) team: Option<TeamSlot<T>>,
    /// What arrived from each other computer, written to the health file.
    pub(crate) health: Mutex<health::Health>,
    /// When this lane last heard from every peer before this start, from
    /// the previous health file: where the first catch-up starts.
    pub(crate) resume_from: Option<i64>,
    /// Held while a catch-up runs, so the start-up catch-up and one for a
    /// peer that appeared do not ask the same peer for the same pages at
    /// once.
    pub(crate) catching: tokio::sync::Mutex<()>,
}

pub(crate) struct TeamSlot<T> {
    pub(crate) transport: RwLock<Option<T>>,
    pub(crate) tasks: Mutex<Vec<tokio::task::AbortHandle>>,
}

impl<T: Transport> LaneCtx<T> {
    /// Every carrier the lane has now, with its index.
    pub(crate) fn all_carriers(&self) -> Vec<(usize, T)> {
        let mut v: Vec<(usize, T)> = self.carriers.iter().cloned().enumerate().collect();
        if let Some(slot) = &self.team
            && let Some(t) = slot
                .transport
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone()
        {
            v.push((self.carriers.len(), t));
        }
        v
    }

    fn parties(&self) -> Vec<String> {
        self.parties
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

pub(crate) struct Shared {
    pub(crate) machine: Machine,
    pub(crate) key: SigningKey,
    /// Where relay hops are recorded (design 26.1); `None` without a state
    /// directory.
    pub(crate) hops: Option<std::path::PathBuf>,
    /// The person this computer's daemon runs for, on relay hops.
    pub(crate) owner: String,
    /// trust.json plus the team directory's keys; replaced when either
    /// changes, so a removed teammate's events are refused without a
    /// restart.
    pub(crate) trust: RwLock<Trust>,
    /// This computer's internal buses, sorted, as canaries report them.
    pub(crate) buses: Vec<String>,
    /// `state/agent-bus/health`: one file per lane.
    pub(crate) health_dir: std::path::PathBuf,
    /// Where the retention period is read: a catch-up asks for nothing
    /// older (design 39.10).
    pub(crate) retention: RetentionFiles,
}

impl Shared {
    fn trust(&self) -> std::sync::RwLockReadGuard<'_, Trust> {
        self.trust
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// A fresh health record for a lane, expecting the trusted machines of
    /// its parties.
    pub(crate) fn new_health(
        &self,
        bus: &str,
        ns: &str,
        parties: &[String],
        limits: Limits,
    ) -> Mutex<health::Health> {
        let mut h = health::Health::new(
            bus,
            ns,
            &self.machine.machine,
            now_secs(),
            &health::expected_peers(&self.trust(), parties, &self.machine.machine),
        );
        h.stale_after = limits.stale;
        h.degraded_after = limits.degraded;
        h.dials = limits.dials;
        // Reconnects over the last hour survive a restart.
        if let Some(prev) = self.previous_health(&h) {
            for (m, p) in prev.peers {
                h.peers.entry(m).or_default().appeared = p.appeared;
            }
            h.repair = prev.repair;
        }
        Mutex::new(h)
    }

    /// The health file this lane's daemon wrote before this start.
    fn previous_health(&self, h: &health::Health) -> Option<health::Health> {
        let b = std::fs::read(self.health_dir.join(h.file_name())).ok()?;
        serde_json::from_slice(&b).ok()
    }

    /// When a lane last heard from every peer before this start.
    pub(crate) fn resume_from(&self, bus: &str, ns: &str) -> Option<i64> {
        let prev = self.previous_health(&health::Health::new(bus, ns, "", 0, &[]))?;
        prev.peers
            .values()
            .map(health::PeerHealth::last_heard)
            .collect::<Option<Vec<i64>>>()
            .and_then(|v| v.into_iter().min())
    }
}

/// The health limits every lane gets from abusd.json.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    pub(crate) stale: i64,
    pub(crate) degraded: i64,
    pub(crate) dials: bool,
}

/// One bus line from abusd about the link (topic `link`), as a version 2
/// event of this computer's party.
pub(crate) fn link_line(party: &str, machine: &str, bus: &str, level: &str, msg: &str) -> String {
    let mut random = [0u8; 10];
    // A repeated id would only make the line a duplicate the bus drops.
    let _ = getrandom::fill(&mut random);
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(0));
    foremain_core::bus::Event {
        v: 2,
        id: foremain_core::bus::ulid::new_id(ms, random),
        ts: format_ts(now_secs()),
        level: level.into(),
        topic: "link".into(),
        msg: msg.into(),
        ns: INTERNAL.into(),
        bus: bus.into(),
        owner: "abusd".into(),
        party: party.into(),
        session_id: "abusd".into(),
        host: machine.into(),
        ..Default::default()
    }
    .to_line()
}

/// Logs a repair step and posts it on the lane's bus. Only internal lanes
/// carry these lines: they are about this party's own computers. The line
/// goes out on this computer's outgoing direction, the one that still
/// works when the other does not.
fn post<T: Transport>(lc: &LaneCtx<T>, shared: &Shared, level: &str, msg: &str) {
    eprintln!("abusd: {} {}: {msg}", lc.bus, lc.ns);
    if lc.ns != INTERNAL {
        return;
    }
    let line = link_line(
        &shared.machine.party,
        &shared.machine.machine,
        &lc.bus,
        level,
        &format!("abusd {}: {msg}", shared.machine.machine),
    );
    if let Err(e) = lock(&lc.lane).import(&line) {
        eprintln!("abusd: {} {}: post: {e:#}", lc.bus, lc.ns);
    }
}

/// The repair ladder's memory across canary rounds: which lanes were
/// degraded, and when each last ran the ssh fallback.
#[derive(Default)]
pub(crate) struct Ladder {
    degraded: std::collections::HashSet<String>,
    fallback_at: std::collections::HashMap<String, i64>,
    reported_stale: std::collections::HashSet<String>,
}

impl Ladder {
    /// One round for a lane: post a direction going late or healing, run
    /// the ssh fallback while degraded, and return the reason to exit when
    /// a restart step is due.
    pub(crate) async fn step<T: Transport>(
        &mut self,
        lc: &LaneCtx<T>,
        shared: &Shared,
        fallback: Option<&FallbackSsh>,
        stale: Option<String>,
    ) -> Option<String> {
        let now = now_secs();
        let key = format!("{} {}", lc.bus, lc.ns);
        let h = lock(&lc.health).clone();
        match repair::late_summary(&h, now) {
            Some(late) => {
                if self.degraded.insert(key.clone()) {
                    post(lc, shared, "warn", &format!("link degraded: {late}"));
                }
            }
            None => {
                if self.degraded.remove(&key) {
                    post(lc, shared, "info", "link healed: both directions deliver");
                    record(lc, shared, "healed", "", "both directions deliver");
                    self.fallback_at.remove(&key);
                    // What was sent while the link was down may never have
                    // arrived, and a peer whose daemon restarted while its
                    // old session lingered is never announced as new: ask
                    // for the gap now instead of at the next daily-digest
                    // repair.
                    for (i, t) in lc.all_carriers() {
                        catch_up(lc, shared, i, &t).await;
                    }
                }
            }
        }
        if h.degraded(now)
            && lc.ns == INTERNAL
            && let Some(fb) = fallback
            && now - self.fallback_at.get(&key).copied().unwrap_or(0) >= FALLBACK_EVERY
        {
            self.fallback_at.insert(key.clone(), now);
            let first = lock(&lc.health).fallback.is_none();
            let f = sync_over_ssh(fb, shared, &lc.bus).await;
            if first || f.error.is_some() {
                let what = match &f.error {
                    None => format!(
                        "link degraded: copying over ssh to {} until it heals (pulled {}, pushed {})",
                        f.host, f.pulled, f.pushed
                    ),
                    Some(e) => format!("link degraded: ssh copy to {} failed: {e}", f.host),
                };
                post(lc, shared, "warn", &what);
            }
            lock(&lc.health).fallback = Some(f);
            record(lc, shared, "ssh-sync", "", "");
        }
        if let Some(s) = repair::decide(&h, now) {
            post(
                lc,
                shared,
                "warn",
                &format!(
                    "repair {}: {}; restarting abusd so the link reconnects",
                    s.word(),
                    s.why()
                ),
            );
            record(lc, shared, s.word(), s.peer(), s.why());
            return Some(format!("repair {}: {}", s.word(), s.why()));
        }
        // Nothing from any peer for stale_seconds: a dialer redials, a
        // listener waits to be dialed.
        match stale {
            Some(why) if h.dials => Some(format!("watchdog: {why}")),
            Some(why) => {
                if self.reported_stale.insert(key) {
                    eprintln!("abusd: watchdog: {why}; waiting for the other computer to dial in");
                }
                None
            }
            None => {
                if self.reported_stale.remove(&key) {
                    eprintln!("abusd: watchdog: {} {} healthy again", lc.bus, lc.ns);
                }
                None
            }
        }
    }
}

/// Seconds between ssh fallback runs on a degraded lane.
const FALLBACK_EVERY: i64 = 60;

/// Records the last repair step in the lane's health file.
fn record<T: Transport>(lc: &LaneCtx<T>, shared: &Shared, step: &str, peer: &str, detail: &str) {
    let h = {
        let mut h = lock(&lc.health);
        if step == "ssh-sync" && h.repair.as_ref().is_some_and(|r| r.step == "ssh-sync") {
            return;
        }
        h.repair = Some(foremain_core::bus::health::Repair {
            step: step.into(),
            peer: peer.into(),
            at: now_secs(),
            detail: detail.into(),
        });
        h.clone()
    };
    if let Err(e) = health::write(&h, &shared.health_dir) {
        eprintln!("abusd: health file {}: {e:#}", lc.bus);
    }
}

/// Sends one signed canary on every carrier of a lane, writes its health
/// file, and returns why the lane is stale, if it is.
pub(crate) async fn send_canary<T: Transport>(lc: &LaneCtx<T>, shared: &Shared) -> Option<String> {
    let now = now_secs();
    let c = health::Canary {
        machine: shared.machine.machine.clone(),
        party: shared.machine.party.clone(),
        ts: now,
        buses: shared.buses.clone(),
        trust_hash: health::trust_hash(&shared.trust()),
    };
    let heard = lock(&lc.health).heard();
    let payload = health::sign_canary(&shared.key, &c, &heard);
    for (_, t) in lc.all_carriers() {
        if let Err(e) = t
            .publish(format!("{}/@canary", lc.base), payload.clone())
            .await
        {
            eprintln!("abusd: canary {} {}: {e:#}", lc.bus, lc.ns);
        }
    }
    let (stale, h) = {
        let mut h = lock(&lc.health);
        h.updated = now;
        (h.stale(now), h.clone())
    };
    if let Err(e) = health::write(&h, &shared.health_dir) {
        eprintln!("abusd: health file {}: {e:#}", lc.bus);
    }
    stale
}

/// The degraded path: copy one internal bus's missing lines both ways over
/// ssh, and log what it did. Lines copied in are signed and published by the
/// next scan; the other computer's daemon does the same with what was pushed.
async fn sync_over_ssh(
    fb: &FallbackSsh,
    shared: &Shared,
    bus: &str,
) -> foremain_core::bus::health::Fallback {
    let mut out = foremain_core::bus::health::Fallback {
        host: fb.host.clone(),
        at: now_secs(),
        ..Default::default()
    };
    let local = match Layout::new(&crate::core::env(), bus, shared.machine.legacy)
        .and_then(|l| l.real_file(INTERNAL))
    {
        Ok(p) => p,
        Err(e) => {
            out.error = Some(format!("{e:#}"));
            return out;
        }
    };
    let (host, bus_name) = (fb.host.clone(), bus.to_string());
    let run = tokio::task::spawn_blocking(move || {
        foremain_bus::syncssh::sync_ssh(
            &foremain_bus::syncssh::ssh_program(),
            &local,
            &bus_name,
            &host,
            &foremain_bus::syncssh::default_remote_file(&bus_name),
            now_secs(),
        )
    });
    match tokio::time::timeout(Duration::from_secs(60), run).await {
        Ok(Ok(Ok(r))) => {
            eprintln!(
                "abusd: fallback: sync-ssh {bus} {}: pulled {}, pushed {}",
                fb.host, r.pulled, r.pushed
            );
            out.pulled = r.pulled;
            out.pushed = r.pushed;
        }
        Ok(Ok(Err(e))) => out.error = Some(format!("{e:#}")),
        Ok(Err(e)) => out.error = Some(e.to_string()),
        Err(_) => out.error = Some("timed out after 60s".into()),
    }
    if let Some(e) = &out.error {
        eprintln!("abusd: fallback: sync-ssh {bus} {} failed: {e}", fb.host);
    }
    out
}

/// Appends new lines of the lane's legacy sources to its file, once each.
pub(crate) fn import_sources<T: Transport>(lc: &LaneCtx<T>) {
    let mut sources = lock(&lc.sources);
    for src in sources.iter_mut() {
        let lines = match src.poll() {
            Ok(l) => l,
            Err(e) => {
                eprintln!("abusd: legacy source {}: {e:#}", src.path.display());
                continue;
            }
        };
        let mut lane = lock(&lc.lane);
        let mut n = 0;
        for l in lines {
            match lane.import(&l) {
                Ok(true) => n += 1,
                Ok(false) => {}
                Err(e) => eprintln!("abusd: import into {}: {e:#}", lc.bus),
            }
        }
        if n > 0 {
            eprintln!(
                "abusd: imported {n} line(s) from {} into bus {}",
                src.path.display(),
                lc.bus
            );
        }
    }
}

/// Whether two paths name the same existing file.
pub(crate) fn fs_same(a: &std::path::Path, b: &std::path::Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

/// Spawns one of a carrier's tasks: supervised (its end stops the daemon)
/// for a carrier that lives as long as the daemon, or plain, with a handle
/// to stop it, for the team link, which is replaced when the directory
/// changes.
fn spawn_task<F>(
    died: Option<&mpsc::UnboundedSender<String>>,
    name: String,
    fut: F,
) -> Option<tokio::task::AbortHandle>
where
    F: Future<Output = ()> + Send + 'static,
{
    match died {
        Some(d) => {
            supervised(d, name, fut);
            None
        }
        None => Some(tokio::spawn(fut).abort_handle()),
    }
}

pub(crate) async fn start_carrier<T: Transport>(
    lc: Arc<LaneCtx<T>>,
    shared: Arc<Shared>,
    idx: usize,
    t: T,
    died: Option<&mpsc::UnboundedSender<String>>,
) -> Result<Vec<tokio::task::AbortHandle>> {
    let label = |what: &str| format!("{what} {} {} carrier {idx}", lc.bus, lc.ns);
    let mut handles = vec![];
    // Receive published events.
    let mut rx = t.subscribe(format!("{}/*", lc.base)).await?;
    {
        let (lc, shared) = (lc.clone(), shared.clone());
        handles.extend(spawn_task(died, label("subscriber"), async move {
            while let Some(m) = rx.recv().await {
                let topic = m.key.rsplit('/').next().unwrap_or("").to_string();
                ingest(&lc, &shared, idx, &m.payload, Some(&topic)).await;
            }
        }));
    }
    // Answer log queries.
    let mut qrx = t.serve_log(format!("{}/@log", lc.base)).await?;
    {
        let lc = lc.clone();
        handles.extend(spawn_task(died, label("log queryable"), async move {
            while let Some(req) = qrx.recv().await {
                let q = LogQuery::parse(&req.params);
                let page = Page::parse(&req.params);
                let payloads = lock(&lc.lane).answer(&q, &page);
                let _ = req.reply.send(payloads);
            }
        }));
    }
    // Canaries from other computers.
    let mut crx = t.subscribe(format!("{}/@canary", lc.base)).await?;
    {
        let (lc, shared) = (lc.clone(), shared.clone());
        handles.extend(spawn_task(died, label("canary listener"), async move {
            while let Some(m) = crx.recv().await {
                hear_canary(&lc, &shared, &m.payload);
            }
        }));
    }
    // Announce, and catch up whenever another computer appears.
    let me = format!("{}.{}", shared.machine.party, shared.machine.machine);
    t.announce(format!("{}/@peer/{me}", lc.base)).await?;
    let mut prx = t.peers(format!("{}/@peer/*", lc.base)).await?;
    {
        let (lc, shared, t) = (lc.clone(), shared.clone(), t.clone());
        handles.extend(spawn_task(died, label("peer watch"), async move {
            while let Some(first) = prx.recv().await {
                // Everything queued while the last catch-up ran is one
                // batch: at most one catch-up for it, however often peers
                // came and went meanwhile.
                let mut batch = vec![first];
                while let Ok(more) = prx.try_recv() {
                    batch.push(more);
                }
                let mut appeared = false;
                for (k, up) in batch {
                    if k.ends_with(&format!("/{me}")) {
                        continue;
                    }
                    let peer = k.rsplit('/').next().unwrap_or(&k).to_string();
                    // `<party>.<machine>`: the health record is per machine.
                    let machine = peer.split_once('.').map_or(peer.as_str(), |(_, m)| m);
                    let was_up = {
                        let mut h = lock(&lc.health);
                        let was = h.peers.get(machine).and_then(|p| p.up) == Some(true);
                        h.presence(machine, up, now_secs());
                        was
                    };
                    if was_up != up {
                        stall::peer(up);
                    }
                    if up {
                        eprintln!("abusd: {} {}: peer {peer} appeared", lc.bus, lc.ns);
                        appeared = true;
                    } else {
                        // The link to that computer is gone: say so, instead
                        // of reporting ready while nothing crosses.
                        eprintln!(
                            "abusd: {} {}: peer {peer} gone (link closed or its daemon stopped)",
                            lc.bus, lc.ns
                        );
                    }
                }
                if appeared {
                    catch_up(&lc, &shared, idx, &t).await;
                }
            }
        }));
    }
    {
        let (lc, shared, t) = (lc.clone(), shared.clone(), t.clone());
        handles.push(
            tokio::spawn(async move { catch_up(&lc, &shared, idx, &t).await }).abort_handle(),
        );
    }
    Ok(handles)
}

/// Records a canary from another computer, with the configuration drift it
/// shows, and rewrites the lane's health file.
fn hear_canary<T: Transport>(lc: &LaneCtx<T>, shared: &Shared, payload: &[u8]) {
    let verdict = health::verify_canary(payload, &shared.trust(), &lc.parties());
    match verdict {
        Ok(v) if v.canary.machine == shared.machine.machine => {}
        Ok(v) => {
            let c = &v.canary;
            let my_trust = health::trust_hash(&shared.trust());
            let h = {
                let mut h = lock(&lc.health);
                h.canary(c, v.heard.as_ref(), now_secs(), (&shared.buses, &my_trust));
                h.clone()
            };
            if let Some(d) = h.peers.get(&c.machine).and_then(|p| p.drift.as_ref()) {
                eprintln!(
                    "abusd: {} {}: configuration drift with {}: {d}",
                    lc.bus, lc.ns, c.machine
                );
            }
            if let Err(e) = health::write(&h, &shared.health_dir) {
                eprintln!("abusd: health file {}: {e:#}", lc.bus);
            }
        }
        Err(e) => eprintln!("abusd: {} {}: dropped canary: {e:#}", lc.bus, lc.ns),
    }
}

/// Verifies and appends one envelope that arrived on carrier `from`; forwards
/// it to the lane's other carriers when it is new.
async fn ingest<T: Transport>(
    lc: &LaneCtx<T>,
    shared: &Shared,
    from: usize,
    payload: &[u8],
    topic: Option<&str>,
) {
    let Ok(env) = serde_json::from_slice::<Envelope>(payload) else {
        eprintln!(
            "abusd: {} {}: dropped a payload that is not an envelope",
            lc.bus, lc.ns
        );
        return;
    };
    let parties = lc.parties();
    let policy = Policy {
        own_party: &shared.machine.party,
        ns: &lc.ns,
        bus: &lc.bus,
        parties: &parties,
    };
    let verdict = verify(&env, &shared.trust(), &policy, topic);
    if let Err(e) = verdict {
        relay_hop(
            shared,
            &env,
            Some(foremain_bus::hops::reason_class(&e.to_string())),
        );
        eprintln!(
            "abusd: {} {}: dropped {} from {}: {e:#}",
            lc.bus, lc.ns, env.id, env.signer
        );
        return;
    }
    // The signature says who sent the line; this says the line is one the
    // bus accepts (level, size, ts, recipients) before it is appended,
    // forwarded and delivered into agents' context.
    if let Err(e) = check_wire_line(&env.line, &lc.ns, &lc.bus, now_secs()) {
        relay_hop(shared, &env, Some("bad-line"));
        eprintln!(
            "abusd: {} {}: dropped {} from {}: {e}",
            lc.bus, lc.ns, env.id, env.signer
        );
        return;
    }
    let new = match lock(&lc.lane).accept(env.clone()) {
        Ok(n) => n,
        Err(e) => {
            eprintln!("abusd: {} {}: append {}: {e:#}", lc.bus, lc.ns, env.id);
            return;
        }
    };
    if new {
        relay_hop(shared, &env, None);
        let machine = shared
            .trust()
            .keys
            .get(&env.signer)
            .map(|e| e.machine.clone());
        if let Some(m) = machine {
            lock(&lc.health).event(&m, &env.id, now_secs());
        }
        publish_all(lc, &env, Some(from)).await;
    }
}

/// Record that an event from another computer was appended here, or
/// refused with a reason class. Never fails: a hop record must not change
/// what happens to the event.
fn relay_hop(shared: &Shared, env: &Envelope, refused: Option<&str>) {
    let Some(path) = &shared.hops else { return };
    let ev: foremain_core::bus::Event = serde_json::from_str(&env.line).unwrap_or_default();
    let mut hop =
        foremain_bus::hops::of_event(&ev, foremain_bus::hops::Hop::Relay, &shared.machine.machine);
    hop.event_id.clone_from(&env.id);
    hop.ns.clone_from(&env.ns);
    hop.bus.clone_from(&env.bus);
    hop.party.clone_from(&shared.machine.party);
    hop.owner.clone_from(&shared.owner);
    hop.session.clear();
    hop.harness.clear();
    if hop.origin_party.is_empty() {
        hop.origin_party.clone_from(&env.party);
    }
    if let Some(r) = refused {
        hop.outcome = "refused".into();
        r.clone_into(&mut hop.reason);
    }
    foremain_bus::hops::record_to(path, &hop);
}

pub(crate) async fn publish_all<T: Transport>(
    lc: &LaneCtx<T>,
    env: &Envelope,
    except: Option<usize>,
) {
    let topic = parse_line(&env.line).map_or_else(|| "update".into(), |v| line_topic(&v));
    let Ok(payload) = serde_json::to_vec(env) else {
        return;
    };
    for (i, t) in lc.all_carriers() {
        if Some(i) == except {
            continue;
        }
        if let Err(e) = t
            .publish(format!("{}/{topic}", lc.base), payload.clone())
            .await
        {
            eprintln!("abusd: publish {}: {e:#}", env.id);
        }
    }
}

/// Most pages one catch-up or repair of one day asks for: 200 pages of 200.
const MAX_PAGES: usize = 200;

/// How many times in a row a page may come back empty because the query
/// timed out before the paging stops.
const CUT_RETRIES: usize = 3;

/// Asks every peer for a query's answer one page at a time, ingesting each
/// page before asking for the next, so no reply burst outgrows the link.
/// Returns the number of envelopes received.
async fn fetch_paged<T: Transport>(
    lc: &LaneCtx<T>,
    shared: &Shared,
    idx: usize,
    t: &T,
    q: &LogQuery,
    what: &str,
) -> usize {
    let key = format!("{}/@log", lc.base);
    let mut page = Page::default();
    let mut total = 0;
    let mut cut = 0;
    for _ in 0..MAX_PAGES {
        let params = format!("{};{}", q.params(), page.params());
        let answers = match t.query_log(key.clone(), params).await {
            Ok(r) => r,
            Err(e) => {
                eprintln!("abusd: {what} {} {}: {e:#}", lc.bus, lc.ns);
                return total;
            }
        };
        let n = answers.replies.len();
        let last = answers.replies.iter().filter_map(|p| page_key(p)).max();
        for p in answers.replies {
            ingest(lc, shared, idx, &p, None).await;
        }
        total += n;
        if !answers.complete {
            // The query timed out while a peer was still answering: ask on
            // from the last envelope received, or for the same page again
            // when none arrived.
            match last {
                Some(k) if page.after.as_ref() != Some(&k) => {
                    page.after = Some(k);
                    cut = 0;
                }
                _ => cut += 1,
            }
            if cut >= CUT_RETRIES {
                eprintln!(
                    "abusd: {what} {} {}: no answer within the query timeout {CUT_RETRIES} times; stopping",
                    lc.bus, lc.ns
                );
                return total;
            }
            continue;
        }
        // A full page (from any peer) may have more behind it.
        match last {
            Some(k) if n >= page.limit && page.after.as_ref() != Some(&k) => page.after = Some(k),
            _ => return total,
        }
    }
    eprintln!(
        "abusd: {what} {} {}: stopped after {MAX_PAGES} pages",
        lc.bus, lc.ns
    );
    total
}

/// How far before the last receipt from a peer a catch-up asks: clock
/// offset between computers and events written late.
const CATCH_UP_MARGIN: i64 = 600;

/// Asks the other computers for what this one may have missed: events since
/// it last heard from each of them (less a margin), at most a day before its
/// newest event, then the days whose digests still differ. Neither asks for
/// anything older than the retention period (design 39.10). Asking for the
/// whole last day on every reconnect sent 2,000 to 12,000 envelopes each
/// time, and the link dropped under that load and reconnected, which asked
/// again (4 Dec 2026).
async fn catch_up<T: Transport>(lc: &LaneCtx<T>, shared: &Shared, idx: usize, t: &T) {
    let _one = lc.catching.lock().await;
    let heard = {
        let h = lock(&lc.health);
        h.peers
            .values()
            .map(|p| p.last_heard().or(lc.resume_from))
            .collect::<Option<Vec<i64>>>()
            .and_then(|v| v.into_iter().min())
    };
    let floor = shared.retention.floor(now_secs());
    let q = not_before(
        catch_up_query(lock(&lc.lane).newest_ts().and_then(parse_ts), heard),
        floor,
    );
    let n = fetch_paged(lc, shared, idx, t, &q, "catch-up").await;
    eprintln!(
        "abusd: catch-up {} {}: {} {n} envelope(s) received",
        lc.bus,
        lc.ns,
        q.params()
    );
    // An event can arrive long after its ts (a version 1 line imported
    // late, a computer whose clock was behind): compare day digests and
    // fetch only the days that still differ. In sync, that is none.
    repair(lc, shared, idx, t).await;
}

/// The catch-up query for a lane whose newest event is at `newest` and which
/// last heard from every peer at or after `heard` (this computer's clock).
fn catch_up_query(newest: Option<i64>, heard: Option<i64>) -> LogQuery {
    match (newest, heard) {
        (None, _) => LogQuery::All,
        (Some(n), Some(h)) => LogQuery::Since(format_ts((h - CATCH_UP_MARGIN).max(n - 86400))),
        (Some(n), None) => LogQuery::Since(format_ts(n - 86400)),
    }
}

pub(crate) async fn repair<T: Transport>(lc: &LaneCtx<T>, shared: &Shared, idx: usize, t: &T) {
    let now = now_secs();
    let since = format_ts((now - 30 * 86400).max(shared.retention.floor(now).unwrap_or(i64::MIN)));
    let key = format!("{}/@log", lc.base);
    let replies = match t
        .query_log(
            key.clone(),
            LogQuery::Digest {
                since: since.clone(),
            }
            .params(),
        )
        .await
    {
        Ok(r) => r.replies,
        Err(e) => {
            eprintln!("abusd: repair {} {}: {e:#}", lc.bus, lc.ns);
            return;
        }
    };
    let mine = lock(&lc.lane).digest(&since);
    let mut days = std::collections::BTreeSet::new();
    for p in replies {
        if let Ok(theirs) = serde_json::from_slice::<DigestReply>(&p) {
            for (day, d) in theirs.digest {
                if mine.digest.get(&day) != Some(&d) {
                    days.insert(day);
                }
            }
        }
    }
    for day in days {
        fetch_paged(lc, shared, idx, t, &LogQuery::Day(day), "repair").await;
    }
}
