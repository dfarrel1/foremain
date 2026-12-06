//! abusd: the agent-bus sync daemon. It makes each computer's namespace files
//! converge on the same set of events. See docs/design.md section 10.
//!
//!   abusd keygen          create machine.key if absent; print its trust.json entry
//!   abusd run             sync the buses and spaces named in abusd.json
//!   abusd check           validate abusd.json and the certificates; print each session
//!   abusd tls ...         the party authority and this computer's certificate

mod core;
mod health;
mod lane;
mod net;
mod reload;
mod repair;
mod stall;
mod tls;

use crate::core::{
    Envelope, INTERNAL, KEY_ROOT, Lane, LegacySource, RetentionFiles, SHARED_PREFIX,
    check_not_writable_by_others, config_dir, load_daemon_config, load_machine, load_or_create_key,
    load_trust, lock, merged_trust, trust_entry,
};
use crate::lane::{
    Ladder, LaneCtx, Limits, Shared, TeamSlot, fs_same, import_sources, link_line, publish_all,
    send_canary, start_carrier,
};
use crate::net::ZenohTransport;
use crate::reload::{Reloader, link_key, relink, team_state, team_summary};
use anyhow::{Context, Result, bail};
use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use foremain_bus::file::Layout;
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
                        lane::repair(lc, &shared, i, &t).await;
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
