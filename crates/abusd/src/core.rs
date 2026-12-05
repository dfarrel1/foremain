//! Paths, configuration, keys and the per-namespace log store. The event
//! model and signatures live in `foremain_core::bus`, shared with
//! `foremain bus`. Nothing in this module touches the network.

use anyhow::{Context, Result, anyhow, bail};
use base64::{Engine, engine::general_purpose::STANDARD as B64};
use ed25519_dalek::SigningKey;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

pub use foremain_bus::Env;
use foremain_bus::file::Layout;
use foremain_bus::{identity, location};
pub use foremain_core::bus::time::{format_ts, parse_ts};
pub use foremain_core::bus::{
    Envelope, INTERNAL, KEY_ROOT, LineView, Policy, SHARED_PREFIX, Trust, TrustEntry,
    check_wire_line, line_id, line_topic, parse_line, sign, space_of, valid_bus, valid_name,
    verify,
};
use foremain_core::team::{TeamDirectory, TeamView};
use foremain_sys::fsx::ensure_private_dir;

// ---------- paths and machine configuration ----------
//
// Paths, `config.yaml` and the host name come from `foremain_bus`, the
// code `foremain bus` uses, so the CLI and the daemon always agree on the
// bus directories, the party, the legacy layout and the machine name.

/// The environment of this process, as `foremain_bus` reads it.
pub fn env() -> Env {
    Env::from_process()
}

/// `${XDG_CONFIG_HOME:-~/.config}/agent-bus`.
pub fn config_dir() -> Result<PathBuf> {
    env().config_dir()
}

/// Envelope store of the daemon for a namespace.
pub fn env_store(state: &Path, bus: &str, ns: &str) -> PathBuf {
    let rel = match space_of(ns) {
        Some(space) => Path::new("shared").join(space),
        None => PathBuf::from("internal"),
    };
    let mut p = state.join("sync").join(bus).join(rel);
    p.set_extension("env.jsonl");
    p
}

/// This computer's party and machine name, and whether it uses the version 1
/// layout: `config.yaml` and the environment, read by
/// [`foremain_bus::location::load_config`].
#[derive(Debug, Clone)]
#[allow(clippy::struct_field_names)] // `machine` is the config.yaml key
pub struct Machine {
    pub party: String,
    pub machine: String,
    pub legacy: bool,
}

/// The machine name as it goes into a certificate common name: lower case,
/// and anything but `[a-z0-9._-]` as `-`.
fn cert_name(raw: &str) -> String {
    raw.to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '-'
            }
        })
        .collect()
}

pub fn load_machine(env: &Env) -> Result<Machine> {
    let cfg = location::load_config(env)?;
    if !valid_name(&cfg.party) {
        bail!(
            "party {:?} must be set (party: in {}, or FOREMAIN_BUS_PARTY) and match ^[a-z0-9][a-z0-9._-]{{0,62}}$",
            cfg.party,
            env.config_dir()?.join("config.yaml").display()
        );
    }
    let machine = if cfg.machine.is_empty() {
        // The short host name, as the certificate names a computer, not a
        // domain.
        let h = identity::hostname(env);
        let short = h.split('.').next().unwrap_or("").to_string();
        if short.is_empty() {
            "machine".into()
        } else {
            short
        }
    } else {
        cfg.machine
    };
    Ok(Machine {
        party: cfg.party,
        machine: cert_name(&machine),
        legacy: cfg.legacy,
    })
}

/// Daemon configuration: abusd.json in the configuration directory.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct DaemonConfig {
    /// Buses whose internal namespace this computer syncs with its own party.
    #[serde(default)]
    pub buses: Vec<String>,
    /// Zenoh endpoints of the session for the operator's own computers.
    #[serde(default)]
    pub listen: Vec<String>,
    #[serde(default)]
    pub connect: Vec<String>,
    /// Extra Zenoh configuration for the own-party session: key path -> JSON5 value.
    #[serde(default)]
    pub zenoh: BTreeMap<String, serde_json::Value>,
    /// Shared spaces: name -> buses and member parties.
    #[serde(default)]
    pub spaces: BTreeMap<String, Space>,
    /// One Zenoh session per other party.
    #[serde(default)]
    pub links: Vec<Link>,
    /// A team whose space, member parties, trusted keys and link come from
    /// its signed team directory (design 20.4), reloaded when it changes.
    #[serde(default)]
    pub team: Option<TeamConfig>,
    /// Mutual TLS and generated access control. Required: an absent `tls`
    /// refuses to run; `"tls": false` turns it off explicitly.
    #[serde(default)]
    pub tls: crate::tls::TlsSetting,
    /// Version 1 per-clone bus files imported into a bus's internal file:
    /// bus -> absolute paths (docs/design.md section 12).
    #[serde(default)]
    pub legacy_sources: BTreeMap<String, Vec<String>>,
    #[serde(default = "default_poll_ms")]
    pub poll_ms: u64,
    #[serde(default = "default_repair_seconds")]
    pub repair_seconds: u64,
    /// Seconds between canaries (`crate::health`).
    #[serde(default = "default_canary_seconds")]
    pub canary_seconds: u64,
    /// Seconds without a canary or event from any peer before a lane is
    /// stale: a dialing daemon then exits to be restarted.
    #[serde(default = "default_stale_seconds")]
    pub stale_seconds: u64,
    /// Seconds without delivery before one direction of a link to a peer
    /// is degraded (`foremain_core::bus::health`).
    #[serde(default = "default_degraded_seconds")]
    pub degraded_seconds: u64,
    /// Seconds a peer may be on the link with nothing received before the
    /// stalled-receive detector restarts the daemon (`crate::stall`).
    #[serde(default = "default_stall_seconds")]
    pub stall_seconds: u64,
    /// The degraded path while the live link is stale: copy the internal
    /// buses' missing lines both ways over ssh to this host.
    #[serde(default)]
    pub fallback_ssh: Option<FallbackSsh>,
}

/// `fallback_ssh` in abusd.json.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FallbackSsh {
    /// An ssh destination that works without a prompt (`BatchMode`).
    pub host: String,
    /// The `abus` program the agent-bus daemon ran for this. abusd copies
    /// in-process instead; the key is accepted so an agent-bus abusd.json
    /// still loads.
    #[serde(default)]
    pub abus: Option<String>,
}

fn default_canary_seconds() -> u64 {
    crate::health::CANARY_SECONDS
}

fn default_stall_seconds() -> u64 {
    600
}

fn default_degraded_seconds() -> u64 {
    foremain_core::bus::health::DEGRADED_SECONDS.unsigned_abs()
}

fn default_stale_seconds() -> u64 {
    crate::health::STALE_SECONDS.unsigned_abs()
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Space {
    pub buses: Vec<String>,
    pub parties: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Link {
    pub party: String,
    pub spaces: Vec<String>,
    #[serde(default)]
    pub listen: Vec<String>,
    #[serde(default)]
    pub connect: Vec<String>,
    #[serde(default)]
    pub zenoh: BTreeMap<String, serde_json::Value>,
}

/// The `team` key of abusd.json. Only what the directory cannot say is
/// here: which buses carry the team space on this computer and where its
/// link session listens.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TeamConfig {
    /// The team's name; a directory for another team is refused.
    pub name: String,
    /// The applied team directory, `team-directory.v1`: absolute, or
    /// relative to the agent-bus configuration directory. Convergence
    /// writes it to `${XDG_CONFIG_HOME}/foremain/converged/team/directory.json`.
    pub directory: String,
    /// Buses that carry the team space.
    pub buses: Vec<String>,
    /// Endpoints the team's link session listens on.
    #[serde(default)]
    pub listen: Vec<String>,
    /// Extra Zenoh configuration for the team's link session.
    #[serde(default)]
    pub zenoh: BTreeMap<String, serde_json::Value>,
    /// How often the directory and trust.json are checked for changes.
    #[serde(default = "default_reload_ms")]
    pub reload_ms: u64,
}

impl TeamConfig {
    /// The team space, `team-<name>`.
    pub fn space(&self) -> String {
        format!("team-{}", self.name)
    }

    /// The directory file's path.
    pub fn directory_path(&self, config_dir: &Path) -> PathBuf {
        let p = Path::new(&self.directory);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            config_dir.join(p)
        }
    }
}

fn default_reload_ms() -> u64 {
    1000
}

/// Reads the applied team directory. An absent file is `None`: the machine
/// has not converged to one yet and carries nothing for the team. A file
/// that does not parse, names another team or has problems is refused with
/// every problem, and the caller keeps what it last applied.
pub fn load_team_directory(path: &Path, team: &str) -> Result<Option<TeamDirectory>> {
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("read {}", path.display())),
    };
    let d: TeamDirectory = serde_json::from_str(&text)
        .with_context(|| format!("parse {} as team-directory.v1", path.display()))?;
    if d.team != team {
        bail!(
            "{} is the directory of team {:?}, but abusd.json team.name is {team:?}\n  fix: point team.directory at team {team}'s directory, or change team.name",
            path.display(),
            d.team
        );
    }
    let problems = d.problems();
    if !problems.is_empty() {
        bail!(
            "{} is not applied: {}\n  fix: correct the directory in the team state repo and let it converge again",
            path.display(),
            problems.join("; ")
        );
    }
    Ok(Some(d))
}

/// trust.json's keys plus the keys a team directory lists. A key in both
/// is taken from the directory, which is the signed source.
pub fn merged_trust(file: &Trust, view: Option<&TeamView>) -> Trust {
    let mut t = file.clone();
    if let Some(v) = view {
        for (kid, e) in &v.trust {
            t.keys.insert(kid.clone(), e.clone());
        }
    }
    t
}

fn default_poll_ms() -> u64 {
    250
}
fn default_repair_seconds() -> u64 {
    600
}

pub fn load_daemon_config(path: &Path) -> Result<DaemonConfig> {
    let text = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    let c: DaemonConfig =
        serde_json::from_str(&text).with_context(|| format!("parse {}", path.display()))?;
    for b in &c.buses {
        if !valid_bus(b) {
            bail!("bus name {b:?} is not valid");
        }
    }
    for (name, s) in &c.spaces {
        if !valid_name(name) {
            bail!("space name {name:?} is not valid");
        }
        if s.buses.iter().any(|b| !valid_bus(b)) || s.parties.iter().any(|p| !valid_name(p)) {
            bail!("space {name}: invalid bus or party name");
        }
    }
    for (bus, paths) in &c.legacy_sources {
        if !c.buses.contains(bus) {
            bail!("legacy_sources names bus {bus}, which is not in buses");
        }
        for p in paths {
            if !Path::new(p).is_absolute() {
                bail!("legacy source {p:?} of bus {bus} must be an absolute path");
            }
        }
    }
    if let Some(t) = &c.team {
        if !valid_name(&t.space()) {
            bail!(
                "team name {:?}: team-<name> must match ^[a-z0-9][a-z0-9._-]{{0,62}}$",
                t.name
            );
        }
        if t.buses.is_empty() || t.buses.iter().any(|b| !valid_bus(b)) {
            bail!(
                "team {}: buses must list at least one valid bus name",
                t.name
            );
        }
        if c.spaces.contains_key(&t.space()) {
            bail!(
                "space {} is the team's space, written from its directory; remove it from spaces",
                t.space()
            );
        }
    }
    for l in &c.links {
        if !valid_name(&l.party) {
            bail!("link party {:?} is not valid", l.party);
        }
        for s in &l.spaces {
            let sp = c
                .spaces
                .get(s)
                .ok_or_else(|| anyhow!("link to {} names unknown space {s}", l.party))?;
            if !sp.parties.contains(&l.party) {
                bail!(
                    "link to {} carries space {s}, but {} is not a member of it",
                    l.party,
                    l.party
                );
            }
        }
    }
    Ok(c)
}

// ---------- keys and trust ----------

/// Loads machine.key, creating it from 32 bytes of /dev/urandom when absent.
pub fn load_or_create_key(dir: &Path) -> Result<SigningKey> {
    let p = dir.join("machine.key");
    if let Ok(text) = fs::read_to_string(&p) {
        let bytes = B64
            .decode(text.trim())
            .context("machine.key is not base64")?;
        let seed: [u8; 32] = bytes
            .try_into()
            .map_err(|_| anyhow!("machine.key must hold 32 bytes"))?;
        return Ok(SigningKey::from_bytes(&seed));
    }
    let mut seed = [0u8; 32];
    File::open("/dev/urandom")?.read_exact(&mut seed)?;
    ensure_private_dir(dir)?;
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts
        .open(&p)
        .with_context(|| format!("create {}", p.display()))?;
    writeln!(f, "{}", B64.encode(seed))?;
    Ok(SigningKey::from_bytes(&seed))
}

/// Loads trust.json; an absent file trusts nobody.
pub fn load_trust(path: &Path) -> Result<Trust> {
    if !path.exists() {
        return Ok(Trust::default());
    }
    let text = fs::read_to_string(path)?;
    Trust::parse(&text).with_context(|| format!("parse {}", path.display()))
}

/// The trust.json entry of this computer's key.
pub fn trust_entry(key: &SigningKey, m: &Machine) -> (String, TrustEntry) {
    Trust::entry_for(key, &m.party, &m.machine)
}

pub fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

// ---------- log queries ----------

#[derive(Debug, Clone, PartialEq)]
pub enum LogQuery {
    All,
    Since(String),
    Digest { since: String },
    Day(String),
}

impl LogQuery {
    pub fn parse(params: &str) -> LogQuery {
        let kv: HashMap<&str, &str> = params
            .split([';', '&'])
            .filter_map(|p| p.split_once('='))
            .collect();
        if let Some(day) = kv.get("day") {
            return LogQuery::Day(day.to_string());
        }
        let since = kv
            .get("since")
            .map_or_else(String::new, ToString::to_string);
        if kv.get("digest") == Some(&"day") {
            return LogQuery::Digest { since };
        }
        if since.is_empty() {
            LogQuery::All
        } else {
            LogQuery::Since(since)
        }
    }

    pub fn params(&self) -> String {
        match self {
            LogQuery::All => String::new(),
            LogQuery::Since(s) => format!("since={s}"),
            LogQuery::Digest { since } => format!("digest=day;since={since}"),
            LogQuery::Day(d) => format!("day={d}"),
        }
    }
}

/// Most envelopes one log query is answered with. Replies are sent as
/// non-droppable messages with a 5 s congestion deadline: a reply burst
/// larger than the link drains in that time makes Zenoh close the
/// transport ("Unable to push non droppable network message"). Askers page
/// with `after_ts`/`after_id`. The same value as the agent-bus daemon.
pub const MAX_PAGE: usize = 200;

/// Which page of a log query's answer: at most `limit` envelopes in
/// (ts, id) order, after the (ts, id) the asker last received.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub limit: usize,
    pub after: Option<(String, String)>,
}

impl Default for Page {
    fn default() -> Self {
        Page {
            limit: MAX_PAGE,
            after: None,
        }
    }
}

impl Page {
    /// The page of query parameters; a missing or larger limit is
    /// `MAX_PAGE`, so an asker that does not page still gets a bounded burst.
    pub fn parse(params: &str) -> Page {
        let kv: HashMap<&str, &str> = params
            .split([';', '&'])
            .filter_map(|p| p.split_once('='))
            .collect();
        let limit = kv
            .get("limit")
            .and_then(|l| l.parse::<usize>().ok())
            .map_or(MAX_PAGE, |l| l.clamp(1, MAX_PAGE));
        let after = match (kv.get("after_ts"), kv.get("after_id")) {
            (Some(t), Some(i)) => Some(((*t).to_string(), (*i).to_string())),
            _ => None,
        };
        Page { limit, after }
    }

    pub fn params(&self) -> String {
        let mut s = format!("limit={}", self.limit);
        if let Some((t, i)) = &self.after {
            s.push_str(&format!(";after_ts={t};after_id={i}"));
        }
        s
    }
}

/// The (ts, id) of a reply payload, for the next page's `after`.
pub fn page_key(payload: &[u8]) -> Option<(String, String)> {
    let env: Envelope = serde_json::from_slice(payload).ok()?;
    let ts = parse_line(&env.line).map_or_else(String::new, |v| v.ts);
    Some((ts, env.id))
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct DayDigest {
    pub count: u64,
    pub xor: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct DigestReply {
    pub digest: BTreeMap<String, DayDigest>,
}

// ---------- locks ----------

/// Lock a mutex, recovering it when a panic poisoned it. A panic while one
/// task holds a lane must not stop every later task on that lane: the data
/// behind the lock is an append-only index, and a half-finished update
/// leaves at worst a line that the next scan or repair picks up again.
pub fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// The day of an event's `ts`: its first 10 bytes, when they end on a
/// character boundary.
pub fn day_of(ts: &str) -> Option<&str> {
    ts.get(..10)
}

// ---------- files ----------

/// Open a file for appending, created 0600 when absent.
fn open_private_append(p: &Path) -> std::io::Result<File> {
    let mut o = OpenOptions::new();
    o.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(p)
}

/// Refuse a file that another user, or the user's group, can write: who can
/// edit `trust.json` decides whose events are believed, and who can edit
/// `abusd.json` or `machine.key` decides what is sent and as whom.
pub fn check_not_writable_by_others(p: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(m) = fs::metadata(p) {
            let mode = m.permissions().mode() & 0o777;
            if mode & 0o022 != 0 {
                bail!(
                    "{} is writable by group or others (mode {mode:o}); whoever can write it decides what abusd trusts or sends\n  fix: chmod 600 {}",
                    p.display(),
                    p.display()
                );
            }
        }
    }
    #[cfg(not(unix))]
    let _ = p;
    Ok(())
}

// ---------- lane: one namespace of one bus ----------

struct Held {
    env: Envelope,
    ts: String,
}

/// The daemon's state for one namespace of one bus on this computer.
pub struct Lane {
    pub ns: String,
    pub bus: String,
    pub file: PathBuf,
    env_path: PathBuf,
    ids: HashSet<String>,
    /// IDs of lines imported from a legacy source and not yet scanned.
    imported: HashSet<String>,
    held: Vec<Held>,
    offset: u64,
}

impl Lane {
    /// Open one namespace of a bus: the files `foremain bus` uses (created
    /// and checked by [`Layout::prepare`]) and the daemon's envelope store.
    pub fn open(layout: &Layout, ns: &str) -> Result<Lane> {
        layout.prepare(ns)?;
        let file = layout.real_file(ns)?;
        let bus = layout.bus.as_str();
        let env_path = env_store(&layout.state, bus, ns);
        if let Some(d) = env_path.parent() {
            ensure_private_dir(d)?;
        }
        let mut lane = Lane {
            ns: ns.into(),
            bus: bus.into(),
            file,
            env_path,
            ids: HashSet::new(),
            imported: HashSet::new(),
            held: vec![],
            offset: 0,
        };
        if let Ok(f) = File::open(&lane.env_path) {
            for read in BufReader::new(f).lines() {
                let text = read?;
                if let Ok(env) = serde_json::from_str::<Envelope>(&text) {
                    lane.remember(env);
                }
            }
        }
        Ok(lane)
    }

    fn remember(&mut self, env: Envelope) -> bool {
        if !self.ids.insert(env.id.clone()) {
            return false;
        }
        let ts = parse_line(&env.line).map_or_else(String::new, |v| v.ts);
        self.held.push(Held { env, ts });
        true
    }

    fn store(&mut self, env: &Envelope) -> Result<()> {
        let mut f = open_private_append(&self.env_path)?;
        let mut line = serde_json::to_vec(env)?;
        line.push(b'\n');
        f.write_all(&line)?;
        Ok(())
    }

    /// Reads lines appended to the namespace file since the last scan and
    /// returns signed envelopes for those not yet held: lines written on this
    /// computer. A file smaller than the offset was rotated; scanning restarts.
    pub fn scan_local(&mut self, key: &SigningKey, party: &str) -> Result<Vec<Envelope>> {
        let mut f = match File::open(&self.file) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.offset = 0;
                return Ok(vec![]);
            }
            Err(e) => return Err(e.into()),
        };
        let size = f.metadata()?.len();
        if size < self.offset {
            self.offset = 0;
        }
        if size == self.offset {
            return Ok(vec![]);
        }
        f.seek(SeekFrom::Start(self.offset))?;
        let mut buf = Vec::with_capacity(usize::try_from(size - self.offset).unwrap_or(0));
        f.take(size - self.offset).read_to_end(&mut buf)?;
        let complete = match buf.iter().rposition(|&c| c == b'\n') {
            Some(i) => i + 1,
            None => return Ok(vec![]),
        };
        self.offset += complete as u64;
        let mut out = vec![];
        for raw in buf[..complete].split(|&c| c == b'\n') {
            let Ok(line) = std::str::from_utf8(raw) else {
                continue;
            };
            let line = line.trim_end_matches('\r');
            let Some(view) = parse_line(line) else {
                continue;
            };
            let id = line_id(line, &view);
            if self.ids.contains(&id) {
                continue;
            }
            if !self.publishable(&view, party) {
                eprintln!(
                    "abusd: {} {}: not publishing {id}: its ns, bus or party does not belong here",
                    self.bus, self.ns
                );
                self.ids.insert(id);
                continue;
            }
            if let Err(e) = check_wire_line(line, &self.ns, &self.bus, now_secs()) {
                eprintln!("abusd: {} {}: not publishing {id}: {e}", self.bus, self.ns);
                self.ids.insert(id);
                continue;
            }
            let env = sign(key, party, &self.ns, &self.bus, &id, line);
            self.store(&env)?;
            self.remember(env.clone());
            out.push(env);
        }
        Ok(out)
    }

    fn publishable(&self, view: &LineView, party: &str) -> bool {
        let ns_ok = match view.ns.as_deref() {
            Some(ns) => ns == self.ns,
            None => self.ns == INTERNAL,
        };
        let bus_ok = view.bus.as_deref().is_none_or(|b| b == self.bus);
        let party_ok = self.ns == INTERNAL || view.party.as_deref() == Some(party);
        let topic_ok = valid_name(&line_topic(view));
        ns_ok && bus_ok && party_ok && topic_ok
    }

    /// Appends a verified remote event, byte for byte, unless it is held.
    /// Returns whether it was new.
    pub fn accept(&mut self, env: Envelope) -> Result<bool> {
        if self.ids.contains(&env.id) {
            return Ok(false);
        }
        // The line first, then the envelope. A crash between the two leaves
        // a line in the file whose envelope is not stored; the start-up scan
        // (run before any carrier, see `main::run`) indexes it, so catch-up
        // never appends it a second time.
        let mut f = open_private_append(&self.file)?;
        let mut line = env.line.clone().into_bytes();
        line.push(b'\n');
        f.write_all(&line)?;
        self.store(&env)?;
        self.remember(env);
        Ok(true)
    }

    /// Appends a line from a legacy source, byte for byte, unless a line
    /// with its ID is already held or already imported. Returns whether it
    /// was appended. The next scan signs and publishes it as a local line.
    pub fn import(&mut self, line: &str) -> Result<bool> {
        let Some(view) = parse_line(line) else {
            return Ok(false);
        };
        let id = line_id(line, &view);
        if self.ids.contains(&id) || self.imported.contains(&id) {
            return Ok(false);
        }
        if let Err(e) = check_wire_line(line, &self.ns, &self.bus, now_secs()) {
            eprintln!("abusd: {} {}: not importing {id}: {e}", self.bus, self.ns);
            self.imported.insert(id);
            return Ok(false);
        }
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.file)?;
        let mut b = line.as_bytes().to_vec();
        b.push(b'\n');
        f.write_all(&b)?;
        self.imported.insert(id);
        Ok(true)
    }

    pub fn newest_ts(&self) -> Option<&str> {
        self.held.iter().map(|h| h.ts.as_str()).max()
    }

    /// Answers a log query with envelope payloads: one page, in (ts, id)
    /// order, at most `page.limit` envelopes after `page.after`.
    pub fn answer(&self, q: &LogQuery, page: &Page) -> Vec<Vec<u8>> {
        let mut pick: Vec<&Held> = match q {
            LogQuery::All => self.held.iter().collect(),
            LogQuery::Since(s) => self
                .held
                .iter()
                .filter(|h| h.ts.as_str() >= s.as_str())
                .collect(),
            LogQuery::Day(d) => self
                .held
                .iter()
                .filter(|h| h.ts.starts_with(d.as_str()))
                .collect(),
            LogQuery::Digest { since } => {
                return vec![serde_json::to_vec(&self.digest(since)).unwrap_or_default()];
            }
        };
        pick.sort_by(|a, b| {
            (a.ts.as_str(), a.env.id.as_str()).cmp(&(b.ts.as_str(), b.env.id.as_str()))
        });
        pick.into_iter()
            .filter(|h| {
                page.after.as_ref().is_none_or(|(t, i)| {
                    (h.ts.as_str(), h.env.id.as_str()) > (t.as_str(), i.as_str())
                })
            })
            .take(page.limit)
            .map(|h| serde_json::to_vec(&h.env).unwrap_or_default())
            .collect()
    }

    pub fn digest(&self, since: &str) -> DigestReply {
        let mut acc: BTreeMap<String, (u64, [u8; 32])> = BTreeMap::new();
        for h in self.held.iter().filter(|h| h.ts.as_str() >= since) {
            // The day is the first 10 bytes of `ts`. A `ts` whose first 10
            // bytes are not whole characters (from another computer or a
            // hand-edited file) has no day and is left out, never sliced.
            let Some(day) = day_of(&h.ts) else { continue };
            let e = acc.entry(day.to_string()).or_insert((0, [0u8; 32]));
            e.0 += 1;
            let d = Sha256::digest(h.env.id.as_bytes());
            for (a, b) in e.1.iter_mut().zip(d.iter()) {
                *a ^= b;
            }
        }
        DigestReply {
            digest: acc
                .into_iter()
                .map(|(k, (count, x))| {
                    (
                        k,
                        DayDigest {
                            count,
                            xor: hex::encode(x),
                        },
                    )
                })
                .collect(),
        }
    }
}

// ---------- legacy sources ----------

/// Tails one version 1 per-clone bus file. It reads complete lines only,
/// waits for a missing file, restarts at 0 when the file shrinks, and when
/// the file is renamed (version 1 rotation) it finishes the old file through
/// the open handle before opening the new one. It never writes to the file.
pub struct LegacySource {
    pub path: PathBuf,
    file: Option<File>,
    ino: u64,
    offset: u64,
}

#[cfg(unix)]
fn ino_of(m: &fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    m.ino()
}
#[cfg(not(unix))]
fn ino_of(_: &fs::Metadata) -> u64 {
    0
}

fn read_complete(f: &mut File, offset: &mut u64) -> Result<Vec<String>> {
    let size = f.metadata()?.len();
    if size < *offset {
        *offset = 0;
    }
    if size == *offset {
        return Ok(vec![]);
    }
    f.seek(SeekFrom::Start(*offset))?;
    let mut buf = Vec::with_capacity(usize::try_from(size - *offset).unwrap_or(0));
    f.take(size - *offset).read_to_end(&mut buf)?;
    let Some(end) = buf.iter().rposition(|&c| c == b'\n') else {
        return Ok(vec![]);
    };
    *offset += end as u64 + 1;
    Ok(buf[..end]
        .split(|&c| c == b'\n')
        .filter_map(|l| std::str::from_utf8(l).ok())
        .map(|l| l.trim_end_matches('\r').to_string())
        .filter(|l| !l.is_empty())
        .collect())
}

impl LegacySource {
    pub fn new(path: PathBuf) -> LegacySource {
        LegacySource {
            path,
            file: None,
            ino: 0,
            offset: 0,
        }
    }

    /// Returns the complete lines added since the last poll.
    pub fn poll(&mut self) -> Result<Vec<String>> {
        let mut out = vec![];
        let now = fs::metadata(&self.path).ok();
        if let Some(f) = self.file.as_mut()
            && now.as_ref().is_none_or(|m| ino_of(m) != self.ino)
        {
            // Rotated or removed: drain what the old file still holds.
            out.extend(read_complete(f, &mut self.offset)?);
            self.file = None;
        }
        if self.file.is_none() {
            let Some(m) = now else { return Ok(out) };
            match File::open(&self.path) {
                Ok(f) => {
                    self.file = Some(f);
                    self.ino = ino_of(&m);
                    self.offset = 0;
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
                Err(e) => return Err(e.into()),
            }
        }
        if let Some(f) = self.file.as_mut() {
            out.extend(read_complete(f, &mut self.offset)?);
        }
        Ok(out)
    }
}

// ---------- retention ----------

/// The files the retention period in force is read from (design 39.10):
/// `retention.days` in the person's foremAIn user config and in the team
/// directory this machine applied. Read at each catch-up, so a change
/// needs no restart.
#[derive(Debug, Clone, Default)]
pub struct RetentionFiles {
    /// `${XDG_CONFIG_HOME}/foremain/config.yaml`.
    pub user: PathBuf,
    /// The applied team directory, for a daemon with a team.
    pub team: Option<PathBuf>,
}

impl RetentionFiles {
    /// Beside the bus's own config directory (`${XDG_CONFIG_HOME}/agent-bus`).
    pub fn new(bus_config: &Path, team: Option<PathBuf>) -> Self {
        Self {
            user: bus_config
                .parent()
                .unwrap_or(bus_config)
                .join("foremain/config.yaml"),
            team,
        }
    }

    /// The oldest time (Unix seconds) a catch-up may ask for at `now`:
    /// `None` while no period is set. A user config that does not parse
    /// sets none here; `foremain retention` reports it.
    pub fn floor(&self, now: i64) -> Option<i64> {
        let user = fs::read_to_string(&self.user)
            .ok()
            .and_then(|t| foremain_core::retention::user_days(&t).ok().flatten());
        let team = self
            .team
            .as_ref()
            .and_then(|p| fs::read_to_string(p).ok())
            .and_then(|t| foremain_core::retention::team_days(&t));
        foremain_core::retention::in_force(user, team).map(|(d, _)| now - i64::from(d) * 86_400)
    }
}

/// `q` narrowed so it asks for nothing older than `floor`: a query for
/// everything, or since an earlier time, asks since `floor` instead.
pub fn not_before(q: LogQuery, floor: Option<i64>) -> LogQuery {
    let Some(f) = floor else { return q };
    match q {
        LogQuery::All => LogQuery::Since(format_ts(f)),
        LogQuery::Since(s) if parse_ts(&s).is_none_or(|t| t < f) => LogQuery::Since(format_ts(f)),
        LogQuery::Digest { since } if parse_ts(&since).is_none_or(|t| t < f) => LogQuery::Digest {
            since: format_ts(f),
        },
        q => q,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn catch_up_never_asks_for_events_older_than_the_retention_period() {
        let day = 86_400;
        let now = parse_ts("2026-12-05T12:00:00Z").unwrap();
        let floor = Some(now - 30 * day);
        let at_floor = LogQuery::Since(format_ts(now - 30 * day));
        // A first catch-up asks for everything: only the period instead.
        assert_eq!(not_before(LogQuery::All, floor), at_floor);
        // Since a time before the period: since the period's start.
        assert_eq!(
            not_before(LogQuery::Since(format_ts(now - 40 * day)), floor),
            at_floor
        );
        // Inside the period: unchanged.
        let recent = LogQuery::Since(format_ts(now - day));
        assert_eq!(not_before(recent.clone(), floor), recent);
        // The repair's day digests start at the period too.
        assert_eq!(
            not_before(
                LogQuery::Digest {
                    since: format_ts(now - 30 * day - 5)
                },
                Some(now - 10 * day)
            ),
            LogQuery::Digest {
                since: format_ts(now - 10 * day)
            }
        );
        // No period: nothing changes.
        assert_eq!(not_before(LogQuery::All, None), LogQuery::All);

        // The period is read from the user config and the applied team
        // directory, the shorter in force.
        let t = tempfile::tempdir().unwrap();
        let bus = t.path().join("agent-bus");
        fs::create_dir_all(t.path().join("foremain")).unwrap();
        let dir = t.path().join("directory.json");
        let files = RetentionFiles::new(&bus, Some(dir.clone()));
        assert_eq!(files.floor(now), None);
        fs::write(
            t.path().join("foremain/config.yaml"),
            "retention:\n  days: 30\n",
        )
        .unwrap();
        assert_eq!(files.floor(now), Some(now - 30 * day));
        fs::write(
            &dir,
            r#"{"schema_version":1,"team":"acme","admins":[],"people":[],"machines":[],"spaces":[],"retention":{"days":7}}"#,
        )
        .unwrap();
        assert_eq!(files.floor(now), Some(now - 7 * day));
    }
    use super::*;

    #[test]
    fn log_query_params() {
        for q in [
            LogQuery::All,
            LogQuery::Since("2026-11-11T00:00:00Z".into()),
            LogQuery::Digest {
                since: "2026-10-01T00:00:00Z".into(),
            },
            LogQuery::Day("2026-11-11".into()),
        ] {
            assert_eq!(LogQuery::parse(&q.params()), q);
        }
    }

    /// Regression: abusd read only `AGENT_BUS_PARTY` and `AGENT_BUS_LEGACY`,
    /// so with `FOREMAIN_BUS_PARTY` set the CLI wrote one party and the
    /// daemon signed as another; and without `machine:` a launchd agent on
    /// macOS was named `machine`. The daemon now reads the CLI's config.
    #[test]
    fn machine_config_matches_the_cli() {
        let d = tempfile::tempdir().unwrap();
        let cfg = d.path().join("config/agent-bus");
        fs::create_dir_all(&cfg).unwrap();
        fs::write(
            cfg.join("config.yaml"),
            "party: acme\nmachine: Work Horse\n",
        )
        .unwrap();
        let env = Env::from_pairs([
            ("HOME", d.path().to_string_lossy().into_owned()),
            (
                "XDG_CONFIG_HOME",
                d.path().join("config").to_string_lossy().into_owned(),
            ),
            ("FOREMAIN_BUS_PARTY", "other".into()),
            ("FOREMAIN_BUS_LEGACY", "1".into()),
        ]);
        let m = load_machine(&env).unwrap();
        assert_eq!(
            (m.party.as_str(), m.machine.as_str(), m.legacy),
            ("other", "work-horse", true)
        );
        let cli = location::load_config(&env).unwrap();
        assert_eq!((cli.party.as_str(), cli.legacy), ("other", true));

        // No machine: the host name from the system, never the literal
        // fallback when the system has one.
        fs::write(cfg.join("config.yaml"), "party: acme\n").unwrap();
        let m = load_machine(&env).unwrap();
        assert!(
            !m.machine.is_empty() && !m.machine.contains('.'),
            "{}",
            m.machine
        );
        let host = gethostname::gethostname().to_string_lossy().into_owned();
        if !host.is_empty() {
            assert_ne!(m.machine, "machine");
        }
    }

    /// Regression: a remote line appended to the file, with the daemon
    /// stopped before its envelope was stored, was appended a second time by
    /// the next start's catch-up, which ran before the file was indexed.
    /// The start-up scan now indexes the file first.
    #[test]
    fn a_line_in_the_file_is_not_appended_again() {
        let d = tempfile::tempdir().unwrap();
        let mut lane = test_lane(d.path());
        let text = format!(
            r#"{{"ts":"{}","level":"info","msg":"from another machine","owner":"o"}}"#,
            format_ts(now_secs())
        );
        // The crash window: the text is in the file, its envelope is not.
        fs::write(&lane.file, format!("{text}\n")).unwrap();
        let key = SigningKey::from_bytes(&[7u8; 32]);
        lane.scan_local(&key, "p").unwrap();
        let view = parse_line(&text).unwrap();
        let env = sign(&key, "p", INTERNAL, "b", &line_id(&text, &view), &text);
        assert!(!lane.accept(env).unwrap(), "appended again");
        assert_eq!(fs::read_to_string(&lane.file).unwrap().lines().count(), 1);
    }

    /// Regression: files abusd created took the umask's mode (0664 on a
    /// host with umask 002), and a group-writable trust.json was accepted.
    #[cfg(unix)]
    #[test]
    fn private_files_and_writable_config_refused() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let mut lane = test_lane(d.path());
        let text = format!(
            r#"{{"ts":"{}","level":"info","msg":"m","owner":"o"}}"#,
            format_ts(now_secs())
        );
        let key = SigningKey::from_bytes(&[7u8; 32]);
        let view = parse_line(&text).unwrap();
        assert!(
            lane.accept(sign(
                &key,
                "p",
                INTERNAL,
                "b",
                &line_id(&text, &view),
                &text
            ))
            .unwrap()
        );
        for p in [&lane.file, &lane.env_path] {
            let mode = fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "{}", p.display());
        }
        let t = d.path().join("trust.json");
        fs::write(&t, "{}").unwrap();
        fs::set_permissions(&t, fs::Permissions::from_mode(0o664)).unwrap();
        let err = check_not_writable_by_others(&t).unwrap_err().to_string();
        assert!(err.contains("chmod 600"), "{err}");
        fs::set_permissions(&t, fs::Permissions::from_mode(0o600)).unwrap();
        check_not_writable_by_others(&t).unwrap();
        check_not_writable_by_others(&d.path().join("absent.json")).unwrap();
    }

    fn test_lane(d: &Path) -> Lane {
        let env = Env::from_pairs([
            ("HOME", d.to_string_lossy().into_owned()),
            (
                "XDG_STATE_HOME",
                d.join("state").to_string_lossy().into_owned(),
            ),
        ]);
        Lane::open(&Layout::new(&env, "b", false).unwrap(), INTERNAL).unwrap()
    }

    fn held_env(id: &str, ts: &str) -> Envelope {
        Envelope {
            ev: 1,
            ns: INTERNAL.into(),
            bus: "b".into(),
            party: "p".into(),
            id: id.into(),
            line: serde_json::json!({ "ts": ts, "level": "info", "msg": "m", "owner": "o" })
                .to_string(),
            signer: "k_0".into(),
            sig: String::new(),
        }
    }

    /// Regression: a `ts` with a multi-byte character inside its first 10
    /// bytes panicked `digest` (`h.ts[..10]`) while the lane lock was held,
    /// which poisoned the lane for every later task.
    #[test]
    fn digest_survives_a_ts_that_is_not_ascii() {
        let d = tempfile::tempdir().unwrap();
        let mut lane = test_lane(d.path());
        assert!(lane.remember(held_env("bad", "aaaaaaaaa\u{e9}xyz")));
        assert!(lane.remember(held_env("short", "2026")));
        assert!(lane.remember(held_env("good", "2026-11-11T14:02:07Z")));
        let digest = lane.digest("");
        assert_eq!(digest.digest.len(), 1, "{digest:?}");
        assert_eq!(digest.digest["2026-11-11"].count, 1);
        // The queryable path that holds the lock answers too.
        assert_eq!(
            lane.answer(
                &LogQuery::Digest {
                    since: String::new()
                },
                &Page::default()
            )
            .len(),
            1
        );
        assert_eq!(
            lane.answer(&LogQuery::Day("2026-11-11".into()), &Page::default())
                .len(),
            1
        );
    }

    /// A log query is answered one page at a time, in (ts, id) order:
    /// chaining `after` returns each envelope exactly once, even when many
    /// share a ts across page edges, and a query without a limit still gets
    /// one bounded page (agent-bus #11).
    #[test]
    fn answers_are_paged() {
        let d = tempfile::tempdir().unwrap();
        let mut lane = test_lane(d.path());
        for i in 0..450 {
            // Three envelopes per second: equal ts values span page edges.
            let ts = format!("2026-11-11T14:{:02}:{:02}Z", (i / 3) / 60, (i / 3) % 60);
            assert!(lane.remember(held_env(&format!("id{i:04}"), &ts)));
        }
        assert_eq!(
            lane.answer(&LogQuery::All, &Page::parse("")).len(),
            MAX_PAGE
        );
        assert_eq!(Page::parse("limit=100000").limit, MAX_PAGE);
        let mut page = Page {
            limit: 64,
            after: None,
        };
        let mut seen = Vec::new();
        loop {
            let r = lane.answer(&LogQuery::Since("2026-11-11T00:00:00Z".into()), &page);
            let n = r.len();
            seen.extend(r.iter().map(|p| page_key(p).unwrap().1));
            if n < page.limit {
                break;
            }
            page = Page::parse(
                &Page {
                    limit: 64,
                    after: r.last().and_then(|p| page_key(p)),
                }
                .params(),
            );
        }
        assert_eq!(seen.len(), 450);
        let mut uniq = seen.clone();
        uniq.sort();
        uniq.dedup();
        assert_eq!(uniq.len(), 450, "an envelope was answered twice");
    }

    /// Regression: one panic while a lane was locked made every later
    /// `lock().unwrap()` on it panic too.
    #[test]
    fn lock_recovers_from_poisoning() {
        let m = std::sync::Arc::new(std::sync::Mutex::new(1));
        let m2 = m.clone();
        let _ = std::thread::spawn(move || {
            let _g = m2.lock().unwrap();
            panic!("poison it");
        })
        .join();
        assert!(m.is_poisoned());
        *lock(&m) += 1;
        assert_eq!(*lock(&m), 2);
    }

    /// Regression: a local line or a legacy-source line with a bad `ts`, an
    /// unknown level or an oversized body was signed and sent to every
    /// peer, and an imported one was appended to the bus.
    #[test]
    fn bad_lines_are_neither_published_nor_imported() {
        let d = tempfile::tempdir().unwrap();
        let mut lane = test_lane(d.path());
        let good = format!(
            r#"{{"ts":"{}","level":"info","msg":"ok","owner":"o"}}"#,
            format_ts(now_secs())
        );
        let bad_ts = r#"{"ts":"aaaaaaaaa\u00e9","level":"info","msg":"x","owner":"o"}"#;
        let bad_level = format!(
            r#"{{"ts":"{}","level":"critical","msg":"x","owner":"o"}}"#,
            format_ts(now_secs())
        );
        let future = format!(
            r#"{{"ts":"{}","level":"info","msg":"x","owner":"o"}}"#,
            format_ts(now_secs() + 3600)
        );
        fs::write(
            &lane.file,
            format!("{bad_ts}\n{bad_level}\n{future}\n{good}\n"),
        )
        .unwrap();
        let key = SigningKey::from_bytes(&[7u8; 32]);
        let out = lane.scan_local(&key, "p").unwrap();
        assert_eq!(out.len(), 1, "only the good line is published");
        assert_eq!(out[0].line, good);

        assert!(!lane.import(&bad_level).unwrap());
        assert!(!lane.import(bad_ts).unwrap());
        let other_good = good.replace("\"ok\"", "\"also ok\"");
        assert!(lane.import(&other_good).unwrap());
    }
}
