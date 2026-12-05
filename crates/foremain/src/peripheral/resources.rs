//! Reading this machine's resources (design 30.8) and keeping the short
//! history its disk forecasts come from. The model, the parsers and the
//! forecast are in `foremain_core::peripheral_resources`.
//!
//! Linux reads `/proc/loadavg` and `/proc/meminfo`; macOS reads
//! `sysctl -n vm.loadavg hw.memsize vm.swapusage` and `vm_stat`; both read
//! `df -kP`. The history is `${XDG_STATE_HOME}/foremain/peripheral/resources.jsonl`:
//! one sample a minute at most, a day kept.

use std::path::{Path, PathBuf};
use std::time::Duration;

use std::collections::BTreeMap;

use foremain_core::peripheral_resources::{self as model, Level, Resources, Sample};

use crate::otel::span::{Attrs, Gauge};
use crate::sessions::ctx::Ctx;

/// Keep this much history.
const KEEP_SECS: i64 = 24 * 3600;
/// At most one sample this often.
const EVERY_SECS: i64 = 60;
/// A day of samples a minute apart is about 150 KB; past this the older
/// half goes.
const CAP_BYTES: u64 = 512 * 1024;

/// The history file.
pub fn history_path(state: &Path) -> PathBuf {
    state.join("peripheral/resources.jsonl")
}

fn sh(program: &str, args: &[&str]) -> Option<String> {
    foremain_git::run(program, args, None, Duration::from_secs(5)).stdout()
}

/// This machine's resources now, with no forecast.
pub fn read(now: i64) -> Resources {
    // The machine's CPUs, not this process's share of them: a build or a
    // session can run under a CPU quota that hides the rest.
    let cores = std::fs::read_to_string("/proc/cpuinfo")
        .ok()
        .map(|t| model::parse_cpuinfo(&t))
        .filter(|n| *n > 0)
        .or_else(|| sh("sysctl", &["-n", "hw.logicalcpu"]).and_then(|t| t.trim().parse().ok()))
        .or_else(|| {
            std::thread::available_parallelism()
                .ok()
                .and_then(|n| u32::try_from(n.get()).ok())
        })
        .unwrap_or(0);
    let mut r = Resources {
        at: now,
        cores,
        disks: sh("df", &["-kP"]).map_or_default(|t| model::parse_df(&t)),
        ..Resources::default()
    };
    if let Ok(t) = std::fs::read_to_string("/proc/loadavg") {
        if let Some((a, b, c)) = model::parse_loadavg(&t) {
            (r.load1, r.load5, r.load15) = (a, b, c);
        }
        if let Some((t, a, st, sf)) = std::fs::read_to_string("/proc/meminfo")
            .ok()
            .and_then(|t| model::parse_meminfo(&t))
        {
            (r.mem_total, r.mem_available, r.swap_total, r.swap_free) = (t, a, st, sf);
        }
    } else {
        if let Some((a, b, c)) =
            sh("sysctl", &["-n", "vm.loadavg"]).and_then(|t| model::parse_loadavg(&t))
        {
            (r.load1, r.load5, r.load15) = (a, b, c);
        }
        r.mem_total = sh("sysctl", &["-n", "hw.memsize"])
            .and_then(|t| t.trim().parse().ok())
            .unwrap_or(0);
        r.mem_available = sh("vm_stat", &[])
            .and_then(|t| model::parse_vm_stat(&t))
            .unwrap_or(0);
    }
    r
}

/// The history, oldest first; unreadable lines skipped.
pub fn history(state: &Path) -> Vec<Sample> {
    std::fs::read_to_string(history_path(state))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}

/// Read this machine, forecast each disk from the history, and add this
/// reading to the history when the last sample is a minute old.
pub fn sample(state: &Path, now: i64) -> Resources {
    let mut r = read(now);
    let hist = history(state);
    r.forecast(&hist);
    if hist.last().is_none_or(|s| now - s.at >= EVERY_SECS) {
        record(state, &hist, &r.sample());
    }
    r
}

fn record(state: &Path, hist: &[Sample], s: &Sample) {
    let path = history_path(state);
    let Ok(line) = serde_json::to_string(s) else {
        return;
    };
    // Drop samples older than a day once they make up a tenth of the file.
    let old = hist.iter().filter(|h| h.at < s.at - KEEP_SECS).count();
    if old > 0 && old * 10 >= hist.len() {
        let kept: String = hist
            .iter()
            .filter(|h| h.at >= s.at - KEEP_SECS)
            .filter_map(|h| serde_json::to_string(h).ok())
            .map(|l| l + "\n")
            .collect();
        let _ = foremain_sys::fsx::write_atomic(
            &path,
            kept.as_bytes(),
            foremain_sys::fsx::Mode::Private,
            foremain_sys::fsx::Durability::Atomic,
        );
    }
    let _ = foremain_sys::fsx::append_line(&path, &line, CAP_BYTES);
}

/// The levels the last keeper pass saw, per reading.
fn levels_path(state: &Path) -> PathBuf {
    state.join("peripheral/resource-levels.json")
}

/// The OTLP gauges of one reading (26.1): load (5-minute average), cores,
/// memory available, and per mount the free bytes and, when it is filling,
/// the seconds until full.
#[allow(clippy::cast_precision_loss)]
pub fn gauges(machine: &str, r: &Resources) -> Vec<Gauge> {
    let ts_ns = u64::try_from(r.at).unwrap_or(0) * 1_000_000_000;
    let g = |name, unit, value, attrs| Gauge {
        machine: machine.to_owned(),
        name,
        unit,
        ts_ns,
        value,
        attrs,
    };
    let mut out = vec![
        g("foremain.resource.load", "1", r.load5, Attrs::default()),
        g(
            "foremain.resource.cores",
            "1",
            f64::from(r.cores),
            Attrs::default(),
        ),
        g(
            "foremain.resource.mem.available",
            "By",
            r.mem_available as f64,
            Attrs::default(),
        ),
    ];
    for d in &r.disks {
        let mut a = Attrs::default();
        a.s("foremain.mount", d.mount.as_str());
        if let Some(s) = d.full_in_secs {
            out.push(g(
                "foremain.resource.disk.full_in",
                "s",
                s as f64,
                a.clone(),
            ));
        }
        out.push(g(
            "foremain.resource.disk.available",
            "By",
            d.available as f64,
            a,
        ));
    }
    out
}

/// The keeper's resource pass (30.8): read this computer, send its gauges
/// when an OTLP endpoint is set, and when a reading has turned yellow or
/// red since the last pass post one bus line with the fix; a red one is
/// also an ask to the computer's owner. Returns the bus line.
pub fn keeper_pass(ctx: &Ctx) -> Option<String> {
    let r = sample(&ctx.state, ctx.now);
    send_gauges(ctx, &gauges(&ctx.machine, &r));
    let last: BTreeMap<String, Level> = std::fs::read(levels_path(&ctx.state))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let now = r.warnings();
    let rose = model::rising(&last, &now);
    let line = model::warning_line(&ctx.machine, &rose);
    let red = rose.iter().any(|i| i.level == Level::Critical);
    if let Ok(b) = serde_json::to_vec(&model::levels(&now)) {
        let _ = foremain_sys::fsx::write_atomic(
            &levels_path(&ctx.state),
            &b,
            foremain_sys::fsx::Mode::Private,
            foremain_sys::fsx::Durability::Atomic,
        );
    }
    let line = line?;
    let kinds: Vec<&str> = rose
        .iter()
        .map(|i| i.key.split(':').next().unwrap_or(""))
        .collect();
    let line = match users_of(&kinds, &ctx.home) {
        u if u.is_empty() => line,
        u => format!("{line} Using it: {u}."),
    };
    // To the sessions running on this machine: they are the ones using it,
    // and the ones that can stop.
    post_to_sessions(ctx, &line);
    if red {
        let a = foremain_core::ask::Raise {
            harness: "foremain".into(),
            session_id: format!("resources-{}", ctx.machine),
            session: "resources".into(),
            machine: ctx.machine.clone(),
            repo: None,
            title: format!("{} is out of room", ctx.machine),
            why: line.clone(),
            options: vec!["fixed".into(), "leave it".into()],
            if_silent: "it stays red in foremain top".into(),
            attribution: foremain_core::team::Attribution::default(),
            route: "self".into(),
        };
        if let Err(e) = crate::sessions::asks::raise(&ctx.asks(), &a, ctx.now * 1000) {
            eprintln!("keeper: resources ask: {e}");
        }
    }
    Some(line)
}

fn send_gauges(ctx: &Ctx, gauges: &[Gauge]) {
    let config_dir = ctx
        .env
        .get("XDG_CONFIG_HOME")
        .filter(|s| s.starts_with('/'))
        .map_or_else(|| ctx.home.join(".config"), PathBuf::from);
    let Some(base) = crate::otel::send::endpoint(
        |k| ctx.env.get(k).map(str::to_owned),
        Some(&config_dir.join("foremain")),
    ) else {
        return;
    };
    let party = foremain_bus::location::load_config(&foremain_bus::Env::from_process())
        .map_or_else(|_| String::new(), |c| c.party);
    let sender = crate::otel::send::Sender::new(&base, Duration::from_secs(10));
    if let Err(e) = sender.post(
        "/v1/metrics",
        &crate::otel::span::encode_metrics(gauges, &party),
    ) {
        eprintln!("keeper: resource gauges: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_gauge_per_reading_and_mount() {
        let r = Resources {
            at: 100,
            cores: 8,
            load5: 3.5,
            mem_total: 10,
            mem_available: 4,
            disks: vec![
                model::Disk {
                    mount: "/".into(),
                    total: 100,
                    available: 13,
                    full_in_secs: Some(600),
                },
                model::Disk {
                    mount: "/data".into(),
                    total: 100,
                    available: 90,
                    full_in_secs: None,
                },
            ],
            ..Resources::default()
        };
        let g = gauges("m", &r);
        let names: Vec<&str> = g.iter().map(|x| x.name).collect();
        assert_eq!(
            names,
            [
                "foremain.resource.load",
                "foremain.resource.cores",
                "foremain.resource.mem.available",
                "foremain.resource.disk.full_in",
                "foremain.resource.disk.available",
                "foremain.resource.disk.available",
            ]
        );
        assert!((g[0].value - 3.5).abs() < f64::EPSILON);
        assert_eq!(g[0].ts_ns, 100_000_000_000);
        assert!((g[3].value - 600.0).abs() < f64::EPSILON);
        assert_eq!(
            g[5].attrs.get("foremain.mount"),
            Some(&crate::otel::span::Attr::Str("/data".into()))
        );
    }

    #[test]
    fn reads_this_machine() {
        let r = read(1);
        assert!(r.cores > 0);
        assert!(r.mem_total >= r.mem_available);
        assert!(r.disks.iter().all(|d| d.total >= d.available));
    }

    #[test]
    fn samples_once_a_minute_and_drops_a_day_old() {
        let d = tempfile::tempdir().unwrap();
        let s = |at| Sample {
            at,
            disks: vec![("/".into(), 5)],
        };
        record(d.path(), &[], &s(100));
        let _ = sample(d.path(), 130);
        assert_eq!(history(d.path()).len(), 1, "under a minute: not kept");
        let _ = sample(d.path(), 200);
        assert_eq!(history(d.path()).len(), 2);
        let hist = history(d.path());
        record(d.path(), &hist, &s(150 + KEEP_SECS));
        let ats: Vec<i64> = history(d.path()).iter().map(|h| h.at).collect();
        assert_eq!(ats, [200, 150 + KEEP_SECS]);
    }
}

/// The top three processes by CPU, or by memory, from `ps -Ao pcpu=,rss=,comm=`:
/// `cargo 380% CPU`, `rustc 2.1G`.
pub fn parse_ps(text: &str, by_mem: bool) -> Vec<String> {
    let mut v: Vec<(f64, u64, String)> = text
        .lines()
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            let cpu = w.next()?.parse::<f64>().ok()?;
            let rss = w.next()?.parse::<u64>().ok()?;
            let comm = w.collect::<Vec<_>>().join(" ");
            let name = comm.rsplit('/').next().unwrap_or(&comm).to_owned();
            (!name.is_empty()).then_some((cpu, rss, name))
        })
        .collect();
    if by_mem {
        v.sort_by_key(|x| std::cmp::Reverse(x.1));
    } else {
        v.sort_by(|a, b| b.0.total_cmp(&a.0));
    }
    v.into_iter()
        .take(3)
        .map(|(cpu, rss, name)| {
            if by_mem {
                format!(
                    "{name} {}.{}G",
                    rss / 1_048_576,
                    rss % 1_048_576 * 10 / 1_048_576
                )
            } else {
                format!("{name} {cpu:.0}% CPU")
            }
        })
        .collect()
}

/// The three biggest folders from `du -xk -d1 <dir>` (the total line, the
/// folder itself, left out): `target 120G`.
pub fn parse_du(text: &str, dir: &str) -> Vec<String> {
    let mut v: Vec<(u64, String)> = text
        .lines()
        .filter_map(|l| {
            let (k, p) = l.split_once(char::is_whitespace)?;
            let p = p.trim();
            (p.trim_end_matches('/') != dir.trim_end_matches('/'))
                .then(|| Some((k.parse::<u64>().ok()?, p.rsplit('/').next()?.to_owned())))?
        })
        .collect();
    v.sort_by_key(|x| std::cmp::Reverse(x.0));
    v.into_iter()
        .take(3)
        .map(|(k, n)| format!("{n} {}G", k / 1_048_576))
        .collect()
}

/// What is using the resources that crossed a line (`load`, `mem`, `disk`):
/// the busiest processes, the largest processes, the biggest folders in the
/// home folder. Empty when nothing could be read.
pub fn users_of(kinds: &[&str], home: &Path) -> String {
    let mut parts = Vec::new();
    let run = |cmd: &str, args: &[&str], secs: u64| match foremain_git::run(
        cmd,
        args,
        None,
        Duration::from_secs(secs),
    ) {
        foremain_git::Outcome::Success(o) => o.stdout,
        _ => String::new(),
    };
    let ps = if kinds.iter().any(|k| *k == "load" || *k == "mem") {
        run("ps", &["-Ao", "pcpu=,rss=,comm="], 10)
    } else {
        String::new()
    };
    if kinds.contains(&"load") {
        let p = parse_ps(&ps, false);
        if !p.is_empty() {
            parts.push(format!("CPU {}", p.join(", ")));
        }
    }
    if kinds.contains(&"mem") {
        let p = parse_ps(&ps, true);
        if !p.is_empty() {
            parts.push(format!("memory {}", p.join(", ")));
        }
    }
    if kinds.contains(&"disk") {
        let h = home.display().to_string();
        let p = parse_du(&run("du", &["-xk", "-d1", &h], 30), &h);
        if !p.is_empty() {
            parts.push(format!("disk {}", p.join(", ")));
        }
    }
    parts.join("; ")
}

/// A machine's reading for the build-placement cache.
pub fn reading(r: &Resources) -> crate::hook::placement::Reading {
    crate::hook::placement::Reading {
        at: r.at,
        load_per_core: r.load5 / f64::from(r.cores.max(1)),
        disk_free: r.disks.iter().map(|d| d.available).min().unwrap_or(0),
    }
}

/// On a machine marked interactive, read each build machine's headroom
/// (its `top --json`, over SSH as `top` does) into the cache
/// `guard.build-placement` ranks them by. Returns a line for the log.
pub fn refresh_cache(ctx: &Ctx) -> Option<String> {
    let dir = ctx
        .env
        .get("XDG_CONFIG_HOME")
        .filter(|s| s.starts_with('/'))
        .map_or_else(|| ctx.home.join(".config"), PathBuf::from);
    let text = std::fs::read_to_string(dir.join("foremain/config.yaml")).ok()?;
    let (c, _) = crate::hook::placement::config(&text);
    if !c
        .roles
        .iter()
        .any(|(m, r)| *m == ctx.machine && r == "interactive")
    {
        return None;
    }
    let path = crate::hook::placement::cache_path(&ctx.state);
    let mut cache: BTreeMap<String, crate::hook::placement::Reading> = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let mut read = Vec::new();
    for (m, _) in c.roles.iter().filter(|(_, r)| r == "build") {
        let mut good = None;
        let doc = crate::sessions::remote::rows_of(&ctx.config, m, &mut good)
            .and_then(|t| crate::sessions::top::read_remote(m, &t, ctx.now));
        if let Ok(Some(r)) = doc.map(|d| d.resources) {
            cache.insert(m.clone(), reading(&r));
            read.push(m.as_str());
        }
    }
    let b = serde_json::to_vec(&cache).ok()?;
    foremain_sys::fsx::write_atomic(
        &path,
        &b,
        foremain_sys::fsx::Mode::Private,
        foremain_sys::fsx::Durability::Atomic,
    )
    .ok()?;
    Some(format!("build machines read: {}", read.join(", ")))
}

/// How often the watch runs its pass (seconds).
pub const WATCH_EVERY_SECS: u64 = 300;

/// One pass of the watch: this machine's warning (posted to its sessions
/// when a reading crossed a line) and, on an interactive machine, the build
/// machines' readings. Returns lines for the log.
pub fn watch_pass(ctx: &Ctx) -> Vec<String> {
    keeper_pass(ctx)
        .into_iter()
        .chain(new_home_pass(ctx))
        .chain(refresh_cache(ctx))
        .collect()
}

/// The names of `entries` (name, birth time) made in the last day that are
/// not in `told`, sorted.
pub fn new_today(entries: &[(String, i64)], told: &[String], now: i64) -> Vec<String> {
    let mut v: Vec<String> = entries
        .iter()
        .filter(|(n, at)| now - at < 24 * 3600 && !told.contains(n))
        .map(|(n, _)| n.clone())
        .collect();
    v.sort();
    v
}

/// Entries of the home folder made in the last day that no pass has named
/// yet: one bus warning to this machine's sessions (guard.home-root keeps
/// new ones from being made by commands it reads). Where the filesystem
/// keeps no birth time, nothing is listed.
pub fn new_home_pass(ctx: &Ctx) -> Option<String> {
    let entries: Vec<(String, i64)> = std::fs::read_dir(&ctx.home)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let born = e.metadata().ok()?.created().ok()?;
            let at = born.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
            Some((e.file_name().to_str()?.to_owned(), i64::try_from(at).ok()?))
        })
        .collect();
    let path = ctx.state.join("peripheral/home-told.json");
    let told: Vec<String> = std::fs::read(&path)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    let fresh = new_today(&entries, &told, ctx.now);
    if fresh.is_empty() {
        return None;
    }
    // Remember only names still there and made in the last day.
    let mut keep: Vec<String> = told
        .into_iter()
        .filter(|n| {
            entries
                .iter()
                .any(|(e, at)| e == n && ctx.now - at < 24 * 3600)
        })
        .collect();
    keep.extend(fresh.iter().cloned());
    if let Ok(b) = serde_json::to_vec(&keep) {
        let _ = foremain_sys::fsx::write_atomic(
            &path,
            &b,
            foremain_sys::fsx::Mode::Private,
            foremain_sys::fsx::Durability::Atomic,
        );
    }
    let line = format!(
        "new in the home folder on {} today: {}. Move each into the project, scratch folder or ~/.cache it belongs to, or remove it.",
        ctx.machine,
        fresh
            .iter()
            .map(|n| format!("~/{n}"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    post_to_sessions(ctx, &line);
    Some(line)
}

/// Post a warning to the sessions running on this machine.
fn post_to_sessions(ctx: &Ctx, line: &str) {
    let Some(bus) = ctx.config.bus.as_deref() else {
        return;
    };
    let Ok(opened) = foremain_bus::ops::open(&ctx.env, &ctx.home, Some(bus)) else {
        return;
    };
    let to: Vec<String> = crate::sessions::collect::snapshot(ctx)
        .iter()
        .filter(|r| r.pid.is_some())
        .map(|r| format!("session:{}", r.session_id))
        .collect();
    let o = foremain_bus::ops::PostOpts {
        level: "warn".into(),
        topic: "peripheral".into(),
        msg: line.to_owned(),
        to,
        ..Default::default()
    };
    if let Err(e) = foremain_bus::ops::post(&opened.bus, &opened.identity, &o) {
        eprintln!("resources: bus: {e}");
    }
}

#[cfg(test)]
mod users_tests {
    use super::*;

    #[test]
    fn home_entries_made_today_are_named_once() {
        let now = 100_000;
        let e = vec![
            ("c1-target".to_owned(), now - 600),
            ("c1-j14".to_owned(), now - 60),
            ("src".to_owned(), now - 90 * 24 * 3600),
        ];
        assert_eq!(new_today(&e, &[], now), ["c1-j14", "c1-target"]);
        assert_eq!(new_today(&e, &["c1-target".to_owned()], now), ["c1-j14"]);
    }

    #[test]
    fn the_busiest_and_largest_processes_and_folders_are_named() {
        let ps = " 380.0 2097152 /usr/bin/cargo
 95.5 4194304 rustc
 1.0 100 zsh
 50.0 1048576 /Applications/Code Helper
";
        assert_eq!(
            parse_ps(ps, false),
            ["cargo 380% CPU", "rustc 96% CPU", "Code Helper 50% CPU"]
        );
        assert_eq!(
            parse_ps(ps, true),
            ["rustc 4.0G", "cargo 2.0G", "Code Helper 1.0G"]
        );
        let du = "125829120\t/home/p/src\n2097152\t/home/p/.cache\n230686720\t/home/p\n";
        assert_eq!(parse_du(du, "/home/p"), ["src 120G", ".cache 2G"]);
    }
}
