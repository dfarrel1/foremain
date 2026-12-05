//! abusd: the agent-bus sync daemon. It makes each computer's namespace files
//! converge on the same set of events. See docs/design.md section 10.
//!
//!   abusd keygen          create machine.key if absent; print its trust.json entry
//!   abusd run             sync the buses and spaces named in abusd.json
//!   abusd check           validate abusd.json and the certificates; print each session
//!   abusd tls ...         the party authority and this computer's certificate

mod core;
mod health;
mod net;
mod repair;
mod stall;
mod tls;

use crate::core::{
    DaemonConfig, DigestReply, Envelope, FallbackSsh, INTERNAL, KEY_ROOT, Lane, LegacySource,
    LogQuery, Machine, Page, Policy, RetentionFiles, SHARED_PREFIX, Trust,
    check_not_writable_by_others, check_wire_line, config_dir, format_ts, line_topic,
    load_daemon_config, load_machine, load_or_create_key, load_team_directory, load_trust, lock,
    merged_trust, not_before, now_secs, page_key, parse_line, parse_ts, trust_entry, verify,
};
use crate::net::{Transport, ZenohTransport};
use anyhow::{Context, Result, bail};
use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use ed25519_dalek::SigningKey;
use foremain_bus::file::Layout;
use foremain_core::team::TeamView;
use std::future::Future;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;
use tokio::sync::mpsc;

/// The command line. It is parsed before any configuration is read, so a
/// usage mistake is reported as one (exit 2) rather than as a missing file.
fn cli() -> Command {
    let config = || {
        Arg::new("config")
            .long("config")
            .value_name("abusd.json")
            .value_parser(value_parser!(std::path::PathBuf))
            .help("The daemon configuration [default: abusd.json in the agent-bus configuration directory]")
    };
    let path = |id: &'static str, name: &'static str| {
        Arg::new(id)
            .value_name(name)
            .value_parser(value_parser!(std::path::PathBuf))
            .required(true)
    };
    let tls = Command::new("tls")
        .about("This party's certificate authority and this computer's certificate")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(Command::new("ca").about("Create this party's certificate authority"))
        .subcommand(
            Command::new("request")
                .about("Create this computer's TLS key if absent, and a certificate request"),
        )
        .subcommand(
            Command::new("sign")
                .about("Sign a certificate request with this party's authority")
                .arg(path("request", "request.csr").help("The request to sign"))
                .arg(
                    Arg::new("out")
                        .long("out")
                        .value_name("file")
                        .value_parser(value_parser!(std::path::PathBuf))
                        .help("Where to write the certificate [default: <party>.<machine>.crt]"),
                )
                .arg(
                    Arg::new("days")
                        .long("days")
                        .value_name("n")
                        .value_parser(value_parser!(i64))
                        .help(format!(
                            "Days the certificate is valid [default: {}]",
                            tls::MACHINE_DAYS
                        )),
                ),
        )
        .subcommand(
            Command::new("install")
                .about("Check and install this computer's signed certificate")
                .arg(path("certificate", "certificate").help("The signed certificate"))
                .arg(
                    Arg::new("ca")
                        .long("ca")
                        .value_name("ca.crt")
                        .value_parser(value_parser!(std::path::PathBuf))
                        .help("The authority that signed it, when this computer does not hold it"),
                ),
        )
        .subcommand(
            Command::new("add-party")
                .about("Install another party's authority certificate")
                .arg(
                    Arg::new("party")
                        .value_name("party")
                        .required(true)
                        .help("The other party's name"),
                )
                .arg(path("ca", "ca.crt").help("Its authority certificate")),
        );
    Command::new("abusd")
        .version(env!("CARGO_PKG_VERSION"))
        .about("The agent bus daemon: syncs bus files between computers over Zenoh with mutual TLS and signed events")
        .after_help("Exit status: 0 on success, 1 on an error, 2 on a usage error or when abusd check finds a problem.")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(
            Command::new("keygen")
                .about("Create machine.key if absent and print this computer's trust.json entry"),
        )
        .subcommand(
            Command::new("run")
                .about("Sync the buses and spaces named in abusd.json")
                .arg(config()),
        )
        .subcommand(
            Command::new("check")
                .about("Validate abusd.json and the certificates and print each session; exits 2 when it finds a problem")
                .arg(config())
                .arg(
                    Arg::new("zenoh")
                        .long("zenoh")
                        .action(ArgAction::SetTrue)
                        .help("Print the generated Zenoh configuration of every session as JSON instead"),
                ),
        )
        .subcommand(tls)
}

#[tokio::main]
async fn main() {
    let args = cli().get_matches();
    if let Err(e) = real_main(&args).await {
        eprintln!("abusd: {e:#}");
        std::process::exit(1);
    }
}

async fn real_main(args: &ArgMatches) -> Result<()> {
    let config = |a: &ArgMatches| -> Result<std::path::PathBuf> {
        match a.get_one::<std::path::PathBuf>("config") {
            Some(p) => Ok(p.clone()),
            None => Ok(config_dir()?.join("abusd.json")),
        }
    };
    match args.subcommand() {
        Some(("keygen", _)) => keygen(),
        Some(("run", a)) => run(&config(a)?).await,
        Some(("check", a)) => {
            let m = load_machine(&core::env())?;
            let trust = load_trust(&config_dir()?.join("trust.json"))?;
            let cfg = load_daemon_config(&config(a)?)?;
            let team = team_state(&cfg, &m)?;
            let trust = merged_trust(&trust, team.as_ref().and_then(|t| t.view.as_ref()));
            if a.get_flag("zenoh") {
                let mut plans = tls::plan(&cfg, &m, &trust)?;
                if let Some(t) = &team {
                    plans.extend(t.plan(&cfg)?);
                }
                println!(
                    "{}",
                    serde_json::to_string_pretty(&tls::zenoh_json(&plans))?
                );
                return Ok(());
            }
            let mut problems = tls::check(&cfg, &m, &trust)?;
            if let Some(t) = &team {
                problems += t.check(&cfg)?;
            }
            if problems > 0 {
                std::process::exit(2);
            }
            Ok(())
        }
        Some(("tls", t)) => {
            let path = |a: &ArgMatches, id: &str| a.get_one::<std::path::PathBuf>(id).cloned();
            let m = load_machine(&core::env())?;
            match t.subcommand() {
                Some(("ca", _)) => tls::cmd_ca(&m),
                Some(("request", _)) => tls::cmd_request(&m),
                Some(("sign", a)) => {
                    let csr = path(a, "request").context("request.csr is required")?;
                    let days = a
                        .get_one::<i64>("days")
                        .copied()
                        .unwrap_or(tls::MACHINE_DAYS);
                    tls::cmd_sign(&m, &csr, path(a, "out").as_deref(), days)
                }
                Some(("install", a)) => {
                    let cert = path(a, "certificate").context("certificate is required")?;
                    tls::cmd_install(&m, &cert, path(a, "ca").as_deref())
                }
                Some(("add-party", a)) => {
                    let party = a.get_one::<String>("party").context("party is required")?;
                    let ca = path(a, "ca").context("ca.crt is required")?;
                    tls::cmd_add_party(party, &ca)
                }
                _ => unreachable!("clap accepts only the tls subcommands defined in cli()"),
            }
        }
        _ => unreachable!("clap requires a subcommand"),
    }
}

fn keygen() -> Result<()> {
    let m = load_machine(&core::env())?;
    let key = load_or_create_key(&config_dir()?)?;
    let (kid, entry) = trust_entry(&key, &m);
    println!(
        "{}",
        serde_json::to_string(&serde_json::json!({ kid: entry }))?
    );
    Ok(())
}

/// One namespace of one bus, and the transports that carry it.
struct LaneCtx<T: Transport> {
    lane: Mutex<Lane>,
    /// Version 1 per-clone files imported into this lane (internal only).
    sources: Mutex<Vec<LegacySource>>,
    /// Key prefix up to and including the bus: agentbus/v1/<party>/internal/<bus>
    /// or agentbus/v1/shared/<space>/<bus>.
    base: String,
    ns: String,
    bus: String,
    /// Parties allowed to sign in this namespace. A team lane's parties
    /// change when the team directory does.
    parties: RwLock<Vec<String>>,
    carriers: Vec<T>,
    /// The team's link session, for a team lane: replaced when the
    /// directory changes who is linked, empty while there is nobody to link
    /// to. Its carrier index is `carriers.len()`.
    team: Option<TeamSlot<T>>,
    /// What arrived from each other computer, written to the health file.
    health: Mutex<health::Health>,
    /// When this lane last heard from every peer before this start, from
    /// the previous health file: where the first catch-up starts.
    resume_from: Option<i64>,
    /// Held while a catch-up runs, so the start-up catch-up and one for a
    /// peer that appeared do not ask the same peer for the same pages at
    /// once.
    catching: tokio::sync::Mutex<()>,
}

struct TeamSlot<T> {
    transport: RwLock<Option<T>>,
    tasks: Mutex<Vec<tokio::task::AbortHandle>>,
}

impl<T: Transport> LaneCtx<T> {
    /// Every carrier the lane has now, with its index.
    fn all_carriers(&self) -> Vec<(usize, T)> {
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

struct Shared {
    machine: Machine,
    key: SigningKey,
    /// Where relay hops are recorded (design 26.1); `None` without a state
    /// directory.
    hops: Option<std::path::PathBuf>,
    /// The person this computer's daemon runs for, on relay hops.
    owner: String,
    /// trust.json plus the team directory's keys; replaced when either
    /// changes, so a removed teammate's events are refused without a
    /// restart.
    trust: RwLock<Trust>,
    /// This computer's internal buses, sorted, as canaries report them.
    buses: Vec<String>,
    /// `state/agent-bus/health`: one file per lane.
    health_dir: std::path::PathBuf,
    /// Where the retention period is read: a catch-up asks for nothing
    /// older (design 39.10).
    retention: RetentionFiles,
}

impl Shared {
    fn trust(&self) -> std::sync::RwLockReadGuard<'_, Trust> {
        self.trust
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// A fresh health record for a lane, expecting the trusted machines of
    /// its parties.
    fn new_health(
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
    fn resume_from(&self, bus: &str, ns: &str) -> Option<i64> {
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
struct Limits {
    stale: i64,
    degraded: i64,
    dials: bool,
}

/// The team as this computer last applied it: the directory's view for
/// this party, the authority bundle, and the bytes they came from.
struct TeamState {
    name: String,
    directory: std::path::PathBuf,
    view: Option<TeamView>,
    bundle: tls::TeamBundle,
    bundle_path: std::path::PathBuf,
    /// The directory file's bytes, to notice a change.
    seen: Option<Vec<u8>>,
}

impl TeamState {
    fn plan(&self, cfg: &DaemonConfig) -> Result<Option<tls::SessionPlan>> {
        match &self.view {
            None => Ok(None),
            Some(v) => tls::team_plan(cfg, v, &self.bundle, &self.bundle_path),
        }
    }

    /// The parties of the team lanes: the directory's members, or only this
    /// party while it is not a member.
    fn parties(&self, own: &str) -> Vec<String> {
        match &self.view {
            Some(v) if v.member => v.parties.clone(),
            _ => vec![own.to_owned()],
        }
    }

    /// `abusd check`'s team section. Returns the number of problems.
    fn check(&self, cfg: &DaemonConfig) -> Result<usize> {
        let mut problems = 0;
        println!("team {}:", self.name);
        println!("  directory {}", self.directory.display());
        match &self.view {
            None => {
                println!("  not applied yet (no directory file); the team space carries nothing");
            }
            Some(v) if !v.member => {
                println!("  this party is not a member; the team space carries nothing");
            }
            Some(v) => {
                println!("  space   shared/{}", v.space);
                println!("  members {}", v.parties.join(" "));
                for p in &self.bundle.problems {
                    println!("  PROBLEM {p}");
                    problems += 1;
                }
            }
        }
        if let Some(plan) = self.plan(cfg)? {
            println!("session {}:", plan.label());
            println!("  listen  {}", dash(&plan.listen));
            println!("  connect {}", dash(&plan.connect));
            println!("  allow   common names: {}", dash(&plan.subjects));
        }
        Ok(problems)
    }
}

fn dash(v: &[String]) -> String {
    if v.is_empty() {
        "-".into()
    } else {
        v.join(" ")
    }
}

/// Reads the team directory named in abusd.json and works out this party's
/// view. A directory that cannot be applied is an error here; the running
/// daemon logs it and keeps what it applied before.
fn team_state(cfg: &DaemonConfig, m: &Machine) -> Result<Option<TeamState>> {
    let Some(t) = &cfg.team else { return Ok(None) };
    let directory = t.directory_path(&config_dir()?);
    let seen = std::fs::read(&directory).ok();
    let d = load_team_directory(&directory, &t.name)?;
    let view = d.map(|d| d.view(&m.party));
    // Without TLS the link trusts no authority, so there is no bundle.
    let bundle = match (&view, cfg.tls.config()) {
        (Some(v), Some(_)) => tls::team_bundle(v),
        _ => tls::TeamBundle {
            pem: String::new(),
            accepted: vec![],
            problems: vec![],
        },
    };
    Ok(Some(TeamState {
        name: t.name.clone(),
        directory,
        view,
        bundle,
        bundle_path: tls::team_bundle_path(&t.name)?,
        seen,
    }))
}

/// Reports the name of a long-running task when the task ends, however it
/// ends (its loop finished, its channel closed, or it panicked), so the
/// daemon exits instead of running on without it.
struct Watch {
    name: String,
    died: mpsc::UnboundedSender<String>,
}

impl Drop for Watch {
    fn drop(&mut self) {
        let _ = self.died.send(std::mem::take(&mut self.name));
    }
}

/// Spawns a task that must run for the daemon's whole life.
fn supervised<F>(died: &mpsc::UnboundedSender<String>, name: String, fut: F)
where
    F: Future<Output = ()> + Send + 'static,
{
    let watch = Watch {
        name,
        died: died.clone(),
    };
    tokio::spawn(async move {
        let _watch = watch;
        fut.await;
    });
}

/// Waits for Ctrl-C or, on Unix, SIGTERM (what launchd and systemd send).
async fn shutdown_signal() -> Result<()> {
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        let ctrl_c = tokio::signal::ctrl_c();
        tokio::select! {
            r = ctrl_c => r?,
            _ = term.recv() => (),
        };
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await?;
    Ok(())
}

#[allow(clippy::too_many_lines)] // the daemon's whole start-up, in order
async fn run(config_path: &std::path::Path) -> Result<()> {
    zenoh::init_log_from_env_or("error");
    let env = core::env();
    let machine = load_machine(&env)?;
    let cdir = config_dir()?;
    for f in [
        cdir.join("trust.json"),
        cdir.join("machine.key"),
        config_path.to_path_buf(),
    ] {
        check_not_writable_by_others(&f)?;
    }
    let key = load_or_create_key(&cdir)?;
    let trust_path = cdir.join("trust.json");
    let trust_bytes = std::fs::read(&trust_path).ok();
    let file_trust = load_trust(&trust_path)?;
    let cfg = load_daemon_config(config_path)?;
    for (name, sp) in &cfg.spaces {
        if !sp.parties.contains(&machine.party) {
            bail!(
                "space {name} does not list this computer's party {}",
                machine.party
            );
        }
    }
    // The team directory is applied before any carrier starts: a computer
    // that was offline through a removal refuses the removed party's events
    // from its first connection.
    let team = team_state(&cfg, &machine)?;
    let trust = merged_trust(&file_trust, team.as_ref().and_then(|t| t.view.as_ref()));
    if let Some(t) = &team {
        eprintln!("abusd: {}", team_summary(t, &[]));
    }

    // The plan refuses a tls section with any endpoint that is not tls/.
    let plans = tls::plan(&cfg, &machine, &trust)?;
    match cfg.tls {
        tls::TlsSetting::Unset => bail!("{}", tls::TLS_REQUIRED),
        tls::TlsSetting::Off if cfg.team.is_some() => bail!("{}", tls::TEAM_TLS_REQUIRED),
        tls::TlsSetting::Off => {
            eprintln!(
                "abusd: tls is false in abusd.json; links are not encrypted and access control is off"
            );
        }
        tls::TlsSetting::On(_) => {}
    }
    let own = ZenohTransport::open(&plans[0].listen, &plans[0].connect, &plans[0].zenoh).await?;
    let mut links = vec![];
    for (l, p) in cfg.links.iter().zip(&plans[1..]) {
        links.push((
            l.clone(),
            ZenohTransport::open(&p.listen, &p.connect, &p.zenoh).await?,
        ));
    }

    let mut buses = cfg.buses.clone();
    buses.sort();
    let shared = Arc::new(Shared {
        hops: foremain_bus::hops::path(&env),
        owner: foremain_bus::identity::owner(&env, &env.home().unwrap_or_default()),
        machine,
        key,
        trust: RwLock::new(trust),
        buses,
        health_dir: env.state_dir()?.join("health"),
        retention: RetentionFiles::new(
            &config_dir()?,
            cfg.team
                .as_ref()
                .map(|t| t.directory_path(&config_dir().unwrap_or_default())),
        ),
    });
    let machine = &shared.machine;
    let stale_after = Limits {
        stale: i64::try_from(cfg.stale_seconds).unwrap_or(i64::MAX),
        degraded: i64::try_from(cfg.degraded_seconds).unwrap_or(i64::MAX),
        dials: !cfg.connect.is_empty() || cfg.links.iter().any(|l| !l.connect.is_empty()),
    };

    let mut lanes: Vec<Arc<LaneCtx<ZenohTransport>>> = vec![];
    for bus in &cfg.buses {
        let lane = Lane::open(&Layout::new(&env, bus, machine.legacy)?, INTERNAL)?;
        let mut sources = vec![];
        for p in cfg.legacy_sources.get(bus).into_iter().flatten() {
            let p = std::path::PathBuf::from(p);
            if p == lane.file || fs_same(&p, &lane.file) {
                bail!(
                    "legacy source {} is bus {bus}'s own internal file",
                    p.display()
                );
            }
            eprintln!(
                "abusd: importing legacy source {} into bus {bus}",
                p.display()
            );
            sources.push(LegacySource::new(p));
        }
        lanes.push(Arc::new(LaneCtx {
            lane: Mutex::new(lane),
            sources: Mutex::new(sources),
            base: format!("{KEY_ROOT}/{}/internal/{bus}", machine.party),
            ns: INTERNAL.into(),
            bus: bus.clone(),
            parties: RwLock::new(vec![machine.party.clone()]),
            // Internal keys exist only in the own-party session.
            carriers: vec![own.clone()],
            team: None,
            health: shared.new_health(
                bus,
                INTERNAL,
                std::slice::from_ref(&machine.party),
                stale_after,
            ),
            resume_from: shared.resume_from(bus, INTERNAL),
            catching: tokio::sync::Mutex::new(()),
        }));
    }
    for (space, sp) in &cfg.spaces {
        let ns = format!("{SHARED_PREFIX}{space}");
        for bus in &sp.buses {
            let mut carriers = vec![own.clone()];
            carriers.extend(
                links
                    .iter()
                    .filter(|(l, _)| l.spaces.contains(space))
                    .map(|(_, t)| t.clone()),
            );
            lanes.push(Arc::new(LaneCtx {
                lane: Mutex::new(Lane::open(&Layout::new(&env, bus, machine.legacy)?, &ns)?),
                sources: Mutex::new(vec![]),
                base: format!("{KEY_ROOT}/shared/{space}/{bus}"),
                ns: ns.clone(),
                bus: bus.clone(),
                parties: RwLock::new(sp.parties.clone()),
                carriers,
                team: None,
                health: shared.new_health(bus, &ns, &sp.parties, stale_after),
                resume_from: shared.resume_from(bus, &ns),
                catching: tokio::sync::Mutex::new(()),
            }));
        }
    }
    let mut team_lanes: Vec<Arc<LaneCtx<ZenohTransport>>> = vec![];
    if let (Some(tc), Some(ts)) = (&cfg.team, &team) {
        let space = tc.space();
        let ns = format!("{SHARED_PREFIX}{space}");
        for bus in &tc.buses {
            let lc = Arc::new(LaneCtx {
                lane: Mutex::new(Lane::open(&Layout::new(&env, bus, machine.legacy)?, &ns)?),
                sources: Mutex::new(vec![]),
                base: format!("{KEY_ROOT}/shared/{space}/{bus}"),
                ns: ns.clone(),
                bus: bus.clone(),
                parties: RwLock::new(ts.parties(&machine.party)),
                carriers: vec![own.clone()],
                team: Some(TeamSlot {
                    transport: RwLock::new(None),
                    tasks: Mutex::new(vec![]),
                }),
                health: shared.new_health(bus, &ns, &ts.parties(&machine.party), stale_after),
                resume_from: shared.resume_from(bus, &ns),
                catching: tokio::sync::Mutex::new(()),
            });
            team_lanes.push(lc.clone());
            lanes.push(lc);
        }
    }
    // Index every lane's file before any carrier starts: catch-up then finds
    // every line already in the file held, including a remote line whose
    // envelope a crash kept from the store, and never appends it again.
    // What this first scan signs is published once the carriers run.
    let mut first: Vec<Vec<Envelope>> = Vec::with_capacity(lanes.len());
    for lc in &lanes {
        first.push(lock(&lc.lane).scan_local(&shared.key, &shared.machine.party)?);
    }

    let (died, mut deaths) = mpsc::unbounded_channel::<String>();
    for lc in &lanes {
        for (i, t) in lc.carriers.iter().enumerate() {
            start_carrier(lc.clone(), shared.clone(), i, t.clone(), Some(&died)).await?;
        }
    }
    let mut applied_link = None;
    if let Some(ts) = &team {
        let plan = ts.plan(&cfg)?;
        applied_link = Some(link_key(plan.as_ref(), &ts.bundle));
        relink(&team_lanes, &shared, plan, &ts.bundle, &ts.bundle_path).await?;
    }

    for (lc, envs) in lanes.iter().zip(first) {
        for env in envs {
            publish_all(lc, &env, None).await;
        }
    }

    // Publish local lines.
    {
        let lanes = lanes.clone();
        let shared = shared.clone();
        let poll = Duration::from_millis(cfg.poll_ms.max(20));
        supervised(&died, "publish".into(), async move {
            loop {
                for lc in &lanes {
                    let new = {
                        let mut lane = lock(&lc.lane);
                        match lane.scan_local(&shared.key, &shared.machine.party) {
                            Ok(v) => v,
                            Err(e) => {
                                eprintln!("abusd: scan {} {}: {e:#}", lc.bus, lc.ns);
                                vec![]
                            }
                        }
                    };
                    for env in new {
                        publish_all(lc, &env, None).await;
                    }
                    // Import after scanning, so every line already in the
                    // file is held before an imported copy is compared to it.
                    import_sources(lc);
                }
                tokio::time::sleep(poll).await;
            }
        });
    }

    // Reload trust.json and the team directory when they change.
    {
        let (lanes, shared, cfg) = (team_lanes.clone(), shared.clone(), cfg.clone());
        let mut r = Reloader {
            trust_path,
            trust_bytes,
            file_trust,
            team,
            applied_link,
            revoked: died.clone(),
        };
        let every = Duration::from_millis(cfg.team.as_ref().map_or(1000, |t| t.reload_ms).max(50));
        supervised(&died, "reload".into(), async move {
            loop {
                tokio::time::sleep(every).await;
                r.reload(&cfg, &lanes, &shared).await;
            }
        });
    }

    // Canary, watchdog and the repair ladder (crate::repair).
    {
        let lanes = lanes.clone();
        let shared = shared.clone();
        let died_w = died.clone();
        let every = Duration::from_secs(cfg.canary_seconds.max(1));
        let fallback = cfg.fallback_ssh.clone();
        if fallback.as_ref().is_some_and(|f| f.abus.is_some()) {
            eprintln!("abusd: fallback_ssh.abus is not used: abusd copies over ssh itself");
        }
        supervised(&died, "canary".into(), async move {
            let mut ladder = Ladder::default();
            loop {
                for lc in &lanes {
                    let stale = send_canary(lc, &shared).await;
                    if let Some(reason) = ladder.step(lc, &shared, fallback.as_ref(), stale).await {
                        let _ = died_w.send(reason);
                    }
                }
                tokio::time::sleep(every).await;
            }
        });
    }

    // The async runtime ticks for the stall detector, which runs on its own
    // thread (crate::stall).
    supervised(&died, "tick".into(), async move {
        loop {
            stall::tick();
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });
    {
        let mut endpoints = cfg.listen.clone();
        endpoints.extend(cfg.connect.iter().cloned());
        for l in &cfg.links {
            endpoints.extend(l.listen.iter().chain(&l.connect).cloned());
        }
        let files: Vec<(String, std::path::PathBuf)> = cfg
            .buses
            .iter()
            .filter_map(|b| {
                Layout::new(&env, b, shared.machine.legacy)
                    .and_then(|l| l.real_file(INTERNAL))
                    .ok()
                    .map(|f| (b.clone(), f))
            })
            .collect();
        let (party, machine) = (shared.machine.party.clone(), shared.machine.machine.clone());
        stall::spawn(
            Duration::from_secs(cfg.stall_seconds.max(1)),
            stall::endpoint_ports(&endpoints),
            move |why| {
                // No lane lock: a stalled daemon may hold one. The line is
                // appended raw and published by the next start's scan.
                for (bus, f) in &files {
                    let line = link_line(
                        &party,
                        &machine,
                        bus,
                        "warn",
                        &format!("abusd {machine}: {why}"),
                    );
                    if let Ok(mut fh) = std::fs::OpenOptions::new().append(true).open(f) {
                        let _ = std::io::Write::write_all(&mut fh, format!("{line}\n").as_bytes());
                    }
                }
            },
        );
    }

    // Repair.
    {
        let lanes = lanes.clone();
        let shared = shared.clone();
        let every = Duration::from_secs(cfg.repair_seconds.max(1));
        supervised(&died, "repair".into(), async move {
            loop {
                tokio::time::sleep(every).await;
                for lc in &lanes {
                    for (i, t) in lc.all_carriers() {
                        repair(lc, &shared, i, &t).await;
                    }
                }
            }
        });
    }

    eprintln!(
        "abusd: ready party={} machine={} lanes={}",
        shared.machine.party,
        shared.machine.machine,
        lanes
            .iter()
            .map(|l| format!("{}:{}", l.bus, l.ns))
            .collect::<Vec<_>>()
            .join(",")
    );
    tokio::select! {
        r = shutdown_signal() => r,
        Some(name) = deaths.recv() => {
            // The unit restarts the daemon (launchd KeepAlive, systemd
            // Restart=on-failure); running on without the task would sync
            // nothing while reporting ready.
            bail!("task {name} ended; exiting so the service manager restarts abusd")
        }
    }
}

/// One bus line from abusd about the link (topic `link`), as a version 2
/// event of this computer's party.
fn link_line(party: &str, machine: &str, bus: &str, level: &str, msg: &str) -> String {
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
struct Ladder {
    degraded: std::collections::HashSet<String>,
    fallback_at: std::collections::HashMap<String, i64>,
    reported_stale: std::collections::HashSet<String>,
}

impl Ladder {
    /// One round for a lane: post a direction going late or healing, run
    /// the ssh fallback while degraded, and return the reason to exit when
    /// a restart step is due.
    async fn step<T: Transport>(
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
async fn send_canary<T: Transport>(lc: &LaneCtx<T>, shared: &Shared) -> Option<String> {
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
    let local = match Layout::new(&core::env(), bus, shared.machine.legacy)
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
fn import_sources<T: Transport>(lc: &LaneCtx<T>) {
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
fn fs_same(a: &std::path::Path, b: &std::path::Path) -> bool {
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

async fn start_carrier<T: Transport>(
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

/// What decides whether the team link must be rebuilt: where it listens and
/// connects, whom it admits, and which authorities it trusts.
type LinkKey = Option<(Vec<String>, Vec<String>, Vec<String>, String)>;

fn link_key(plan: Option<&tls::SessionPlan>, bundle: &tls::TeamBundle) -> LinkKey {
    plan.map(|p| {
        (
            p.listen.clone(),
            p.connect.clone(),
            p.subjects.clone(),
            bundle.pem.clone(),
        )
    })
}

/// Replaces the team lanes' link session: stops the old one's tasks, closes
/// it (which drops every connection it held, a removed party's included),
/// then opens the new one, when there is one, and starts its carriers.
async fn relink(
    team_lanes: &[Arc<LaneCtx<ZenohTransport>>],
    shared: &Arc<Shared>,
    plan: Option<tls::SessionPlan>,
    bundle: &tls::TeamBundle,
    bundle_path: &std::path::Path,
) -> Result<()> {
    let mut old = None;
    for lc in team_lanes {
        let Some(slot) = &lc.team else { continue };
        for h in lock(&slot.tasks).drain(..) {
            h.abort();
        }
        let taken = slot
            .transport
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if taken.is_some() {
            old = taken;
        }
    }
    if let Some(t) = old {
        t.close().await;
    }
    let Some(p) = plan else { return Ok(()) };
    if p.root_ca.is_some() {
        tls::write_team_bundle(bundle_path, &bundle.pem)?;
    }
    // The old session's listener may take a moment to release its port.
    let start = std::time::Instant::now();
    let t = loop {
        match ZenohTransport::open(&p.listen, &p.connect, &p.zenoh).await {
            Ok(t) => break t,
            Err(e) if start.elapsed() < Duration::from_secs(15) => {
                eprintln!("abusd: team link: {e:#}; retrying");
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            Err(e) => return Err(e),
        }
    };
    for lc in team_lanes {
        let Some(slot) = &lc.team else { continue };
        *slot
            .transport
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(t.clone());
        let idx = lc.carriers.len();
        let handles = start_carrier(lc.clone(), shared.clone(), idx, t.clone(), None).await?;
        *lock(&slot.tasks) = handles;
    }
    Ok(())
}

/// One line saying what a team directory gave this computer, and which
/// parties left or joined since the last one applied.
fn team_summary(t: &TeamState, before: &[String]) -> String {
    let Some(v) = &t.view else {
        return format!(
            "team {}: no directory at {} yet; the team space carries nothing",
            t.name,
            t.directory.display()
        );
    };
    if !v.member {
        return format!(
            "team {}: applied directory; this party is not a member, so the team space carries nothing",
            t.name
        );
    }
    let mut line = format!(
        "team {}: applied directory; members {}; trusted keys {}",
        t.name,
        v.parties.join(","),
        v.trust.len()
    );
    let removed: Vec<&String> = before.iter().filter(|p| !v.parties.contains(p)).collect();
    let added: Vec<&String> = v
        .parties
        .iter()
        .filter(|p| !before.is_empty() && !before.contains(p))
        .collect();
    for (what, list) in [("removed", removed), ("added", added)] {
        if !list.is_empty() {
            line.push_str(&format!(
                "; {what} {}",
                list.iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(",")
            ));
        }
    }
    for p in &t.bundle.problems {
        line.push_str(&format!("\n  team link leaves out {p}"));
    }
    line
}

/// Watches trust.json and the team directory and applies a change to both
/// without a restart: the trust every incoming event is verified against,
/// the team lanes' member parties, and the team link.
struct Reloader {
    trust_path: std::path::PathBuf,
    trust_bytes: Option<Vec<u8>>,
    file_trust: Trust,
    team: Option<TeamState>,
    applied_link: Option<LinkKey>,
    /// Ends the daemon when a machine leaves trust.json (design 39.5 C9).
    revoked: mpsc::UnboundedSender<String>,
}

/// The certificate names (`<party>.<machine>`) a trust file admits.
fn trusted_names(t: &Trust) -> std::collections::BTreeSet<String> {
    t.keys
        .values()
        .map(|e| format!("{}.{}", e.party, e.machine))
        .collect()
}

impl Reloader {
    async fn reload(
        &mut self,
        cfg: &DaemonConfig,
        team_lanes: &[Arc<LaneCtx<ZenohTransport>>],
        shared: &Arc<Shared>,
    ) {
        let mut changed = false;
        // Said once the new trust and members are in force, not when the
        // file is read: a reader of the log may act on it at once.
        let mut applied = None;
        let bytes = std::fs::read(&self.trust_path).ok();
        if bytes != self.trust_bytes {
            self.trust_bytes = bytes;
            match check_not_writable_by_others(&self.trust_path)
                .and_then(|()| load_trust(&self.trust_path))
            {
                Ok(t) => {
                    eprintln!(
                        "abusd: reloaded {}: {} key(s)",
                        self.trust_path.display(),
                        t.keys.len()
                    );
                    let now = trusted_names(&t);
                    let gone: Vec<String> = trusted_names(&self.file_trust)
                        .into_iter()
                        .filter(|n| !now.contains(n))
                        .collect();
                    self.file_trust = t;
                    changed = true;
                    if !gone.is_empty() {
                        // Signatures from the removed keys are refused from
                        // the trust swap below. The access control of the
                        // sessions this daemon opened still admits their
                        // certificate names, so a removed machine would go
                        // on receiving over its open session; the daemon
                        // exits and its unit restarts it with access control
                        // generated from the new trust.
                        eprintln!(
                            "abusd: trust.json no longer trusts {}; exiting so the restarted daemon's access control refuses them",
                            gone.join(" ")
                        );
                        let _ = self
                            .revoked
                            .send("reload (a machine left trust.json)".into());
                    }
                }
                Err(e) => eprintln!(
                    "abusd: {} changed but is not applied: {e:#}; keeping the trust applied before",
                    self.trust_path.display()
                ),
            }
        }
        if let Some(old) = &self.team {
            let bytes = std::fs::read(&old.directory).ok();
            if bytes != old.seen {
                let before = old.parties(&shared.machine.party);
                match team_state(cfg, &shared.machine) {
                    Ok(Some(new)) => {
                        applied = Some(team_summary(&new, &before));
                        self.team = Some(new);
                        changed = true;
                    }
                    Ok(None) => {}
                    Err(e) => {
                        eprintln!(
                            "abusd: team directory changed but is not applied: {e:#}; keeping the directory applied before"
                        );
                        if let Some(t) = self.team.as_mut() {
                            t.seen = bytes;
                        }
                    }
                }
            }
        }
        if !changed {
            return;
        }
        let view = self.team.as_ref().and_then(|t| t.view.as_ref());
        *shared
            .trust
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            merged_trust(&self.file_trust, view);
        let Some(ts) = &self.team else { return };
        let parties = ts.parties(&shared.machine.party);
        for lc in team_lanes {
            lc.parties
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone_from(&parties);
        }
        if let Some(line) = applied {
            eprintln!("abusd: {line}");
        }
        let plan = match ts.plan(cfg) {
            Ok(p) => p,
            Err(e) => {
                eprintln!("abusd: team link not rebuilt: {e:#}");
                return;
            }
        };
        let key = link_key(plan.as_ref(), &ts.bundle);
        if self.applied_link.as_ref() == Some(&key) {
            return;
        }
        match relink(team_lanes, shared, plan, &ts.bundle, &ts.bundle_path).await {
            Ok(()) => {
                eprintln!("abusd: team {}: link rebuilt", ts.name);
                self.applied_link = Some(key);
            }
            Err(e) => eprintln!("abusd: team {}: link not rebuilt: {e:#}", ts.name),
        }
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

async fn publish_all<T: Transport>(lc: &LaneCtx<T>, env: &Envelope, except: Option<usize>) {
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

async fn repair<T: Transport>(lc: &LaneCtx<T>, shared: &Shared, idx: usize, t: &T) {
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
