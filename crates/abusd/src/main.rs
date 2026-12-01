//! abusd: the agent-bus sync daemon. It makes each computer's namespace files
//! converge on the same set of events. See docs/design.md section 10.
//!
//!   abusd keygen          create machine.key if absent; print its trust.json entry
//!   abusd run             sync the buses and spaces named in abusd.json
//!   abusd check           validate abusd.json and the certificates; print each session
//!   abusd tls ...         the party authority and this computer's certificate

mod core;
mod net;
mod tls;

use crate::core::{
    DigestReply, Envelope, INTERNAL, KEY_ROOT, Lane, LegacySource, LogQuery, Machine, Policy,
    SHARED_PREFIX, Trust, check_not_writable_by_others, check_wire_line, config_dir, format_ts,
    line_topic, load_daemon_config, load_machine, load_or_create_key, load_trust, lock, now_secs,
    parse_line, parse_ts, trust_entry, verify,
};
use crate::net::{Transport, ZenohTransport};
use anyhow::{Context, Result, bail};
use ed25519_dalek::SigningKey;
use foremain_bus::file::Layout;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;

const USAGE: &str = "usage:
  abusd keygen
  abusd run   [--config <abusd.json>]
  abusd check [--config <abusd.json>] [--zenoh]
  abusd tls ca
  abusd tls request
  abusd tls sign <request.csr> [--out <file>] [--days <n>]
  abusd tls install <certificate> [--ca <ca.crt>]
  abusd tls add-party <party> <ca.crt>";

#[tokio::main]
async fn main() {
    if let Err(e) = real_main().await {
        eprintln!("abusd: {e:#}");
        std::process::exit(1);
    }
}

async fn real_main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |name: &str| -> Option<&String> {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
    };
    let config = || -> Result<std::path::PathBuf> {
        match flag("--config") {
            Some(p) => Ok(p.into()),
            None if args.iter().any(|a| a == "--config") => bail!(USAGE),
            None => Ok(config_dir()?.join("abusd.json")),
        }
    };
    match args.first().map(String::as_str) {
        Some("keygen") => keygen(),
        Some("run") => {
            if args.len() > 1 && args.get(1).map(String::as_str) != Some("--config") {
                bail!(USAGE);
            }
            run(&config()?).await
        }
        Some("check") => {
            let m = load_machine(&core::env())?;
            let trust = load_trust(&config_dir()?.join("trust.json"))?;
            let cfg = load_daemon_config(&config()?)?;
            if args.iter().any(|a| a == "--zenoh") {
                let plans = tls::plan(&cfg, &m, &trust)?;
                println!(
                    "{}",
                    serde_json::to_string_pretty(&tls::zenoh_json(&plans))?
                );
                return Ok(());
            }
            if tls::check(&cfg, &m, &trust)? > 0 {
                std::process::exit(2);
            }
            Ok(())
        }
        Some("tls") => {
            let m = load_machine(&core::env())?;
            let pos: Vec<&String> = {
                let mut v = vec![];
                let mut i = 2;
                while i < args.len() {
                    if args[i].starts_with("--") {
                        i += 2;
                    } else {
                        v.push(&args[i]);
                        i += 1;
                    }
                }
                v
            };
            match args.get(1).map(String::as_str) {
                Some("ca") => tls::cmd_ca(&m),
                Some("request") => tls::cmd_request(&m),
                Some("sign") => {
                    let csr = pos.first().context(USAGE)?;
                    let days = match flag("--days") {
                        Some(d) => d.parse().context("--days takes a number")?,
                        None => tls::MACHINE_DAYS,
                    };
                    tls::cmd_sign(
                        &m,
                        std::path::Path::new(csr),
                        flag("--out").map(std::path::Path::new),
                        days,
                    )
                }
                Some("install") => {
                    let c = pos.first().context(USAGE)?;
                    tls::cmd_install(
                        &m,
                        std::path::Path::new(c),
                        flag("--ca").map(std::path::Path::new),
                    )
                }
                Some("add-party") => {
                    let (p, c) = (pos.first().context(USAGE)?, pos.get(1).context(USAGE)?);
                    tls::cmd_add_party(p, std::path::Path::new(c))
                }
                _ => bail!(USAGE),
            }
        }
        _ => bail!(USAGE),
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
    parties: Vec<String>,
    carriers: Vec<T>,
}

struct Shared {
    machine: Machine,
    key: SigningKey,
    trust: Trust,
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
    let trust = load_trust(&cdir.join("trust.json"))?;
    let cfg = load_daemon_config(config_path)?;
    for (name, sp) in &cfg.spaces {
        if !sp.parties.contains(&machine.party) {
            bail!(
                "space {name} does not list this computer's party {}",
                machine.party
            );
        }
    }

    // The plan refuses a tls section with any endpoint that is not tls/.
    let plans = tls::plan(&cfg, &machine, &trust)?;
    match cfg.tls {
        tls::TlsSetting::Unset => bail!("{}", tls::TLS_REQUIRED),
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
            parties: vec![machine.party.clone()],
            // Internal keys exist only in the own-party session.
            carriers: vec![own.clone()],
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
                parties: sp.parties.clone(),
                carriers,
            }));
        }
    }
    let shared = Arc::new(Shared {
        machine,
        key,
        trust,
    });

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
            start_carrier(lc.clone(), shared.clone(), i, t.clone(), &died).await?;
        }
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

    // Repair.
    {
        let lanes = lanes.clone();
        let shared = shared.clone();
        let every = Duration::from_secs(cfg.repair_seconds.max(1));
        supervised(&died, "repair".into(), async move {
            loop {
                tokio::time::sleep(every).await;
                for lc in &lanes {
                    for (i, t) in lc.carriers.iter().enumerate() {
                        repair(lc, &shared, i, t).await;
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

async fn start_carrier<T: Transport>(
    lc: Arc<LaneCtx<T>>,
    shared: Arc<Shared>,
    idx: usize,
    t: T,
    died: &mpsc::UnboundedSender<String>,
) -> Result<()> {
    let label = |what: &str| format!("{what} {} {} carrier {idx}", lc.bus, lc.ns);
    // Receive published events.
    let mut rx = t.subscribe(format!("{}/*", lc.base)).await?;
    {
        let (lc, shared) = (lc.clone(), shared.clone());
        supervised(died, label("subscriber"), async move {
            while let Some(m) = rx.recv().await {
                let topic = m.key.rsplit('/').next().unwrap_or("").to_string();
                ingest(&lc, &shared, idx, &m.payload, Some(&topic)).await;
            }
        });
    }
    // Answer log queries.
    let mut qrx = t.serve_log(format!("{}/@log", lc.base)).await?;
    {
        let lc = lc.clone();
        supervised(died, label("log queryable"), async move {
            while let Some(req) = qrx.recv().await {
                let q = LogQuery::parse(&req.params);
                let payloads = lock(&lc.lane).answer(&q);
                let _ = req.reply.send(payloads);
            }
        });
    }
    // Announce, and catch up whenever another computer appears.
    let me = format!("{}.{}", shared.machine.party, shared.machine.machine);
    t.announce(format!("{}/@peer/{me}", lc.base)).await?;
    let mut prx = t.peers(format!("{}/@peer/*", lc.base)).await?;
    {
        let (lc, shared, t) = (lc.clone(), shared.clone(), t.clone());
        supervised(died, label("peer watch"), async move {
            while let Some(k) = prx.recv().await {
                if k.ends_with(&format!("/{me}")) {
                    continue;
                }
                catch_up(&lc, &shared, idx, &t).await;
            }
        });
    }
    {
        let (lc, shared, t) = (lc.clone(), shared.clone(), t.clone());
        tokio::spawn(async move { catch_up(&lc, &shared, idx, &t).await });
    }
    Ok(())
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
    let policy = Policy {
        own_party: &shared.machine.party,
        ns: &lc.ns,
        bus: &lc.bus,
        parties: &lc.parties,
    };
    if let Err(e) = verify(&env, &shared.trust, &policy, topic) {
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
        publish_all(lc, &env, Some(from)).await;
    }
}

async fn publish_all<T: Transport>(lc: &LaneCtx<T>, env: &Envelope, except: Option<usize>) {
    let topic = parse_line(&env.line).map_or_else(|| "update".into(), |v| line_topic(&v));
    let Ok(payload) = serde_json::to_vec(env) else {
        return;
    };
    for (i, t) in lc.carriers.iter().enumerate() {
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

async fn catch_up<T: Transport>(lc: &LaneCtx<T>, shared: &Shared, idx: usize, t: &T) {
    let q = match lock(&lc.lane).newest_ts().and_then(parse_ts) {
        Some(s) => LogQuery::Since(format_ts(s - 86400)),
        None => LogQuery::All,
    };
    match t.query_log(format!("{}/@log", lc.base), q.params()).await {
        Ok(replies) => {
            for p in replies {
                ingest(lc, shared, idx, &p, None).await;
            }
        }
        Err(e) => eprintln!("abusd: catch-up {} {}: {e:#}", lc.bus, lc.ns),
    }
}

async fn repair<T: Transport>(lc: &LaneCtx<T>, shared: &Shared, idx: usize, t: &T) {
    let since = format_ts(now_secs() - 30 * 86400);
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
        Ok(r) => r,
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
        if let Ok(replies) = t.query_log(key.clone(), LogQuery::Day(day).params()).await {
            for p in replies {
                ingest(lc, shared, idx, &p, None).await;
            }
        }
    }
}
