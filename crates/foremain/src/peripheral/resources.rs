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
    if let Some(bus) = ctx.config.bus.as_deref()
        && let Ok(opened) = foremain_bus::ops::open(&ctx.env, &ctx.home, Some(bus))
    {
        let o = foremain_bus::ops::PostOpts {
            level: "warn".into(),
            topic: "peripheral".into(),
            msg: line.clone(),
            ..Default::default()
        };
        if let Err(e) = foremain_bus::ops::post(&opened.bus, &opened.identity, &o) {
            eprintln!("keeper: bus: {e}");
        }
    }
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
