//! Machine resources (design 30.8): CPU cores and load, memory and swap,
//! disk per mount, a disk forecast from a short history, and the headroom
//! line `foremain top` shows per computer. Peripheral awareness owns this
//! one model; `top`, capacity (31) and placement read it.
//!
//! Everything here is pure: the operating-system reads (`/proc`, `sysctl`,
//! `df`) live in `foremain::peripheral::resources` and hand their text to
//! the parsers below.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// A disk forecast reads the samples of the last hour.
pub const FORECAST_WINDOW_SECS: i64 = 3600;
/// It needs at least this much history.
pub const FORECAST_MIN_SPAN_SECS: i64 = 600;
/// Full within this is a warning in red.
pub const DISK_FULL_SOON_SECS: i64 = 2 * 3600;
/// Full within this is a warning in yellow.
pub const DISK_FULL_DAY_SECS: i64 = 24 * 3600;
/// A mount at or past this share used is yellow.
pub const DISK_WARN_PCT: u64 = 85;
/// A mount at or past this share used is red.
pub const DISK_CRIT_PCT: u64 = 95;

/// One machine's resources at one moment.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Resources {
    /// When it was read, Unix seconds.
    pub at: i64,
    /// Logical CPUs.
    pub cores: u32,
    /// Load average over 1, 5 and 15 minutes.
    pub load1: f64,
    /// Over 5 minutes.
    pub load5: f64,
    /// Over 15 minutes.
    pub load15: f64,
    /// Memory in bytes.
    pub mem_total: u64,
    /// Memory a new process can have without swapping, in bytes.
    pub mem_available: u64,
    /// Swap in bytes.
    #[serde(default)]
    pub swap_total: u64,
    /// Swap free, in bytes.
    #[serde(default)]
    pub swap_free: u64,
    /// Each real filesystem, by mount point.
    #[serde(default)]
    pub disks: Vec<Disk>,
}

/// One mounted filesystem.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Disk {
    /// Where it is mounted.
    pub mount: String,
    /// Size in bytes.
    pub total: u64,
    /// Free to an ordinary user, in bytes.
    pub available: u64,
    /// Seconds until it is full at the last hour's rate, when it is filling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_in_secs: Option<i64>,
}

impl Disk {
    /// Share used, in percent, as `df` rounds it (up).
    pub fn used_pct(&self) -> u64 {
        if self.total == 0 {
            return 0;
        }
        let used = self.total.saturating_sub(self.available);
        (used * 100).div_ceil(self.total)
    }
}

/// How much a reading needs a person.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Level {
    /// Room.
    Ok,
    /// Getting close: yellow.
    Warn,
    /// Out of room, or will be within two hours: red.
    Critical,
}

/// One part of a machine's headroom line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// What it measures: `load`, `mem` or `disk:<mount>`.
    pub key: String,
    /// `load 9/16`, `mem 41G free`, `/ 87%`, `/ full in 1h40m`.
    pub text: String,
    /// Its colour.
    pub level: Level,
}

/// One history sample: what a forecast needs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sample {
    /// Unix seconds.
    pub at: i64,
    /// Free bytes per mount.
    pub disks: Vec<(String, u64)>,
}

impl Resources {
    /// The sample to keep in the history.
    pub fn sample(&self) -> Sample {
        Sample {
            at: self.at,
            disks: self
                .disks
                .iter()
                .map(|d| (d.mount.clone(), d.available))
                .collect(),
        }
    }

    /// Fill each disk's forecast from the history (oldest first; this
    /// reading need not be in it).
    pub fn forecast(&mut self, history: &[Sample]) {
        for d in &mut self.disks {
            let mut pts: Vec<(i64, u64)> = history
                .iter()
                .filter(|s| s.at >= self.at - FORECAST_WINDOW_SECS && s.at < self.at)
                .filter_map(|s| {
                    s.disks
                        .iter()
                        .find(|(m, _)| *m == d.mount)
                        .map(|(_, a)| (s.at, *a))
                })
                .collect();
            pts.push((self.at, d.available));
            d.full_in_secs = full_in(&pts);
        }
    }

    /// The headroom line: load, memory, then the disk that most needs a
    /// person.
    pub fn headroom(&self) -> Vec<Item> {
        let mut v = Vec::new();
        if self.cores > 0 {
            let c = f64::from(self.cores);
            let level = if self.load5 > 2.0 * c {
                Level::Critical
            } else if self.load5 > c {
                Level::Warn
            } else {
                Level::Ok
            };
            v.push(Item {
                key: "load".into(),
                text: format!("load {:.0}/{}", self.load1, self.cores),
                level,
            });
        }
        if let Some(pct) = self
            .mem_available
            .saturating_mul(100)
            .checked_div(self.mem_total)
        {
            let level = if pct < 5 {
                Level::Critical
            } else if pct < 10 {
                Level::Warn
            } else {
                Level::Ok
            };
            let mut text = format!("mem {} free", bytes(self.mem_available));
            let swap_used = self.swap_total.saturating_sub(self.swap_free);
            if self.swap_total > 0 && swap_used * 4 >= self.swap_total {
                text.push_str(&format!(" swap {}%", swap_used * 100 / self.swap_total));
            }
            v.push(Item {
                key: "mem".into(),
                text,
                level,
            });
        }
        if let Some(d) = self.worst_disk() {
            v.push(disk_item(d));
        }
        v
    }

    /// The disk that most needs a person: filling soonest, else fullest.
    pub fn worst_disk(&self) -> Option<&Disk> {
        self.disks.iter().max_by_key(|d| {
            let item = disk_item(d);
            (
                item.level,
                std::cmp::Reverse(d.full_in_secs.unwrap_or(i64::MAX)),
                d.used_pct(),
            )
        })
    }

    /// Every reading past `Ok`: load, memory, and each disk on its own.
    pub fn warnings(&self) -> Vec<Item> {
        let mut v: Vec<Item> = self
            .headroom()
            .into_iter()
            .filter(|i| !i.key.starts_with("disk:"))
            .collect();
        v.extend(self.disks.iter().map(disk_item));
        v.retain(|i| i.level > Level::Ok);
        v
    }
}

/// The warnings whose level rose since the last pass (`last` holds each
/// key's level then), for the keeper's one bus line (30.8): a reading
/// that stays yellow is said once, and again only when it turns red.
pub fn rising<'a>(last: &BTreeMap<String, Level>, now: &'a [Item]) -> Vec<&'a Item> {
    now.iter()
        .filter(|i| last.get(&i.key).is_none_or(|l| i.level > *l))
        .collect()
}

/// Each key's level now, to keep for the next pass.
pub fn levels(now: &[Item]) -> BTreeMap<String, Level> {
    now.iter().map(|i| (i.key.clone(), i.level)).collect()
}

/// What a person does about it.
pub fn fix(key: &str) -> &'static str {
    match key {
        "load" => {
            "start no more builds or sessions here; `foremain top` shows the computer with room"
        }
        "mem" => "close idle sessions or move them to the computer with room in `foremain top`",
        _ => {
            "free space: `foremain scratch clean` lists the garbage, and with `--apply` removes it"
        }
    }
}

/// One bus line for the warnings that rose, with the fix for each kind.
pub fn warning_line(machine: &str, rose: &[&Item]) -> Option<String> {
    if rose.is_empty() {
        return None;
    }
    let what: Vec<String> = rose
        .iter()
        .map(|i| {
            let word = if i.level == Level::Critical {
                "red"
            } else {
                "yellow"
            };
            format!("{} ({word})", i.text)
        })
        .collect();
    let mut fixes: Vec<&str> = Vec::new();
    for i in rose {
        let kind = i.key.split(':').next().unwrap_or("");
        let f = fix(kind);
        if !fixes.contains(&f) {
            fixes.push(f);
        }
    }
    Some(format!(
        "resources on {machine}: {}. Fix: {}.",
        what.join(", "),
        fixes.join("; ")
    ))
}

fn disk_item(d: &Disk) -> Item {
    let pct = d.used_pct();
    match d.full_in_secs {
        Some(s) if s <= DISK_FULL_SOON_SECS => Item {
            key: format!("disk:{}", d.mount),
            text: format!("{} full in {}", d.mount, span(s)),
            level: Level::Critical,
        },
        Some(s) if s <= DISK_FULL_DAY_SECS => Item {
            key: format!("disk:{}", d.mount),
            text: format!("{} {pct}% full in {}", d.mount, span(s)),
            level: Level::Warn.max(pct_level(pct)),
        },
        _ => Item {
            key: format!("disk:{}", d.mount),
            text: format!("{} {pct}%", d.mount),
            level: pct_level(pct),
        },
    }
}

fn pct_level(pct: u64) -> Level {
    if pct >= DISK_CRIT_PCT {
        Level::Critical
    } else if pct >= DISK_WARN_PCT {
        Level::Warn
    } else {
        Level::Ok
    }
}

/// Seconds until zero free from a least-squares line through
/// `(time, free bytes)` points, when free space is falling and the points
/// span at least [`FORECAST_MIN_SPAN_SECS`].
#[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
pub fn full_in(pts: &[(i64, u64)]) -> Option<i64> {
    let (first, last) = (pts.first()?, pts.last()?);
    if pts.len() < 3 || last.0 - first.0 < FORECAST_MIN_SPAN_SECS {
        return None;
    }
    let n = pts.len() as f64;
    let t0 = first.0;
    let mx = pts.iter().map(|p| (p.0 - t0) as f64).sum::<f64>() / n;
    let my = pts.iter().map(|p| p.1 as f64).sum::<f64>() / n;
    let (mut sxy, mut sxx) = (0.0, 0.0);
    for p in pts {
        let dx = (p.0 - t0) as f64 - mx;
        sxy += dx * (p.1 as f64 - my);
        sxx += dx * dx;
    }
    let slope = sxy / sxx;
    if !slope.is_finite() || slope >= 0.0 {
        return None;
    }
    Some(((last.1 as f64) / -slope).round() as i64)
}

/// `41G`, `3.2G`, `512M`.
#[allow(clippy::cast_precision_loss)]
pub fn bytes(b: u64) -> String {
    const G: f64 = 1024.0 * 1024.0 * 1024.0;
    let g = b as f64 / G;
    if g >= 10.0 {
        format!("{g:.0}G")
    } else if g >= 1.0 {
        format!("{g:.1}G")
    } else {
        format!("{}M", b / (1024 * 1024))
    }
}

/// `1h40m`, `25m`, `3d`.
pub fn span(secs: i64) -> String {
    let m = secs.max(0) / 60;
    if m < 60 {
        format!("{m}m")
    } else if m < 48 * 60 {
        format!("{}h{:02}m", m / 60, m % 60)
    } else {
        format!("{}d", m / (24 * 60))
    }
}

/// `/proc/cpuinfo`: the number of logical CPUs.
pub fn parse_cpuinfo(text: &str) -> u32 {
    let n = text
        .lines()
        .filter(|l| l.split(':').next().is_some_and(|k| k.trim() == "processor"))
        .count();
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// `/proc/loadavg`, or `sysctl -n vm.loadavg` (`{ 1.20 1.10 1.00 }`).
pub fn parse_loadavg(text: &str) -> Option<(f64, f64, f64)> {
    let mut it = text
        .split_whitespace()
        .filter(|w| *w != "{" && *w != "}")
        .map(str::parse::<f64>);
    Some((it.next()?.ok()?, it.next()?.ok()?, it.next()?.ok()?))
}

/// `/proc/meminfo`: (total, available, swap total, swap free) in bytes.
pub fn parse_meminfo(text: &str) -> Option<(u64, u64, u64, u64)> {
    let kb = |key: &str| -> Option<u64> {
        text.lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix(':'))
            .and_then(|r| r.split_whitespace().next()?.parse::<u64>().ok())
            .map(|v| v * 1024)
    };
    Some((
        kb("MemTotal")?,
        kb("MemAvailable")?,
        kb("SwapTotal").unwrap_or(0),
        kb("SwapFree").unwrap_or(0),
    ))
}

/// macOS `vm_stat`: bytes a new process can have (free, inactive,
/// speculative and purgeable pages).
pub fn parse_vm_stat(text: &str) -> Option<u64> {
    let page = text
        .lines()
        .next()?
        .split("page size of ")
        .nth(1)?
        .split_whitespace()
        .next()?
        .parse::<u64>()
        .ok()?;
    let pages = |key: &str| -> u64 {
        text.lines()
            .find_map(|l| l.strip_prefix(key))
            .and_then(|r| r.trim().trim_end_matches('.').parse::<u64>().ok())
            .unwrap_or(0)
    };
    Some(
        (pages("Pages free:")
            + pages("Pages inactive:")
            + pages("Pages speculative:")
            + pages("Pages purgeable:"))
            * page,
    )
}

/// `df -kP`: real filesystems only (a memory disk at `/tmp`, or a device under `/dev`, not a loop or
/// snap mount, not boot or system scratch), one row per device. On macOS
/// `/` stands for its APFS container: its free space is the container's,
/// so the `/System/Volumes/*` rows add nothing.
pub fn parse_df(text: &str) -> Vec<Disk> {
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for l in text.lines().skip(1) {
        let f: Vec<&str> = l.split_whitespace().collect();
        if f.len() < 6 {
            continue;
        }
        let (dev, mount) = (f[0], f[5..].join(" "));
        // A temp folder kept in memory fills up like a disk.
        let memory = dev == "tmpfs" && mount == "/tmp";
        let real = memory || (dev.starts_with("/dev/") && !dev.starts_with("/dev/loop"));
        let skipped = mount.starts_with("/snap")
            || mount.starts_with("/boot")
            || mount.starts_with("/run")
            || mount.starts_with("/dev")
            || mount.starts_with("/sys")
            || mount.starts_with("/proc")
            || mount.starts_with("/System/Volumes/");
        if !real || skipped || !seen.insert(dev.to_owned()) {
            continue;
        }
        let (Ok(total), Ok(avail)) = (f[1].parse::<u64>(), f[3].parse::<u64>()) else {
            continue;
        };
        out.push(Disk {
            mount,
            total: total * 1024,
            available: avail * 1024,
            full_in_secs: None,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1024 * 1024 * 1024;

    fn buildbox() -> Resources {
        Resources {
            at: 10_000,
            cores: 16,
            load1: 9.4,
            load5: 9.5,
            load15: 9.6,
            mem_total: 64 * GB,
            mem_available: 41 * GB,
            swap_total: 0,
            swap_free: 0,
            disks: vec![Disk {
                mount: "/".into(),
                total: 1800 * GB,
                available: 243 * GB,
                full_in_secs: None,
            }],
        }
    }

    #[test]
    fn a_disk_at_87_percent_is_yellow() {
        let items = buildbox().headroom();
        let texts: Vec<&str> = items.iter().map(|i| i.text.as_str()).collect();
        assert_eq!(texts, ["load 9/16", "mem 41G free", "/ 87%"]);
        assert_eq!(items[0].level, Level::Ok);
        assert_eq!(items[2].level, Level::Warn);
        assert_eq!(buildbox().warnings().len(), 1);
    }

    #[test]
    fn load_over_cores_is_yellow_and_twice_is_red() {
        let mut r = buildbox();
        r.cores = 8;
        r.load1 = 12.0;
        r.load5 = 12.0;
        assert_eq!(r.headroom()[0].level, Level::Warn);
        r.load5 = 104.0;
        assert_eq!(r.headroom()[0].level, Level::Critical);
    }

    #[test]
    fn little_free_memory_is_red_and_heavy_swap_shows() {
        let mut r = buildbox();
        r.mem_total = 16 * GB;
        r.mem_available = 60 * 1024 * 1024;
        r.swap_total = 4 * GB;
        r.swap_free = GB;
        let m = &r.headroom()[1];
        assert_eq!(m.text, "mem 60M free swap 75%");
        assert_eq!(m.level, Level::Critical);
    }

    #[test]
    fn a_disk_falling_fast_forecasts_full_within_two_hours() {
        // 10 GB free, losing 1 GB every 6 minutes: full in an hour.
        let hist: Vec<Sample> = (0..10u32)
            .map(|i| Sample {
                at: 10_000 - 3600 + i64::from(i) * 360,
                disks: vec![("/data".into(), (20 - u64::from(i)) * GB)],
            })
            .collect();
        let mut r = buildbox();
        r.disks.push(Disk {
            mount: "/data".into(),
            total: 100 * GB,
            available: 10 * GB,
            full_in_secs: None,
        });
        r.forecast(&hist);
        let d = r.disks.iter().find(|d| d.mount == "/data").unwrap();
        assert_eq!(d.full_in_secs, Some(3600));
        assert_eq!(r.disks[0].full_in_secs, None);
        let worst = r.headroom().pop().unwrap();
        assert_eq!(worst.text, "/data full in 1h00m");
        assert_eq!(worst.level, Level::Critical);
    }

    #[test]
    fn no_forecast_from_too_little_history_or_a_steady_disk() {
        assert_eq!(full_in(&[(0, 10), (100, 9), (200, 8)]), None);
        assert_eq!(full_in(&[(0, 10), (600, 10), (1200, 10)]), None);
        assert_eq!(full_in(&[(0, 10), (600, 12), (1200, 14)]), None);
        assert_eq!(full_in(&[(0, 30), (600, 20), (1200, 10)]), Some(600));
    }

    #[test]
    fn a_memory_disk_at_tmp_counts_as_a_disk_and_others_do_not() {
        let d = parse_df(
            "Filesystem 1024-blocks Used Available Capacity Mounted on\n\
             tmpfs 1000 990 10 99% /tmp\n\
             tmpfs 1000 990 10 99% /run/user/1000\n\
             tmpfs 1000 990 10 99% /dev/shm\n\
             /dev/sda1 1000 100 900 10% /\n",
        );
        let mounts: Vec<&str> = d.iter().map(|d| d.mount.as_str()).collect();
        assert_eq!(mounts, ["/tmp", "/"]);
        let r = Resources {
            disks: d,
            ..Resources::default()
        };
        assert!(r.headroom().iter().any(|i| i.level == Level::Critical));
    }

    #[test]
    fn a_slow_fill_within_a_day_is_yellow() {
        let d = Disk {
            mount: "/".into(),
            total: 100 * GB,
            available: 50 * GB,
            full_in_secs: Some(10 * 3600),
        };
        let i = disk_item(&d);
        assert_eq!(i.text, "/ 50% full in 10h00m");
        assert_eq!(i.level, Level::Warn);
    }

    #[test]
    fn counts_the_machines_cpus() {
        let t = "processor\t: 0\nmodel name\t: x\n\nprocessor\t: 1\nmodel name\t: x\n";
        assert_eq!(parse_cpuinfo(t), 2);
        assert_eq!(parse_cpuinfo(""), 0);
    }

    #[test]
    fn parses_linux_and_macos_text() {
        assert_eq!(
            parse_loadavg("9.47 9.52 9.63 3/2101 12345\n"),
            Some((9.47, 9.52, 9.63))
        );
        assert_eq!(
            parse_loadavg("{ 12.01 10.50 8.20 }\n"),
            Some((12.01, 10.5, 8.2))
        );
        let mi = "MemTotal:       65536000 kB\nMemFree: 1 kB\nMemAvailable:   42991616 kB\nSwapTotal: 0 kB\nSwapFree: 0 kB\n";
        assert_eq!(
            parse_meminfo(mi),
            Some((65_536_000 * 1024, 42_991_616 * 1024, 0, 0))
        );
        let vm = "Mach Virtual Memory Statistics: (page size of 16384 bytes)\nPages free:                               1000.\nPages active:  5.\nPages inactive:                           2000.\nPages speculative:                         100.\n";
        assert_eq!(parse_vm_stat(vm), Some(3100 * 16384));
    }

    #[test]
    fn df_keeps_real_filesystems_once_each() {
        let df = "Filesystem 1024-blocks Used Available Capacity Mounted on\n\
/dev/mapper/ubuntu--vg-ubuntu--lv 1887436800 1632000000 254803968 87% /\n\
tmpfs 6553600 0 6553600 0% /run\n\
/dev/loop3 65536 65536 0 100% /snap/core/1\n\
/dev/nvme0n1p2 2000000 300000 1700000 15% /boot\n\
/dev/mapper/ubuntu--vg-ubuntu--lv 1887436800 1632000000 254803968 87% /var/lib/docker\n\
/dev/disk3s1s1 971350180 10000000 500000000 2% /\n\
/dev/disk3s5 971350180 400000000 500000000 45% /System/Volumes/Data\n\
/dev/disk3s6 971350180 1000000 500000000 1% /System/Volumes/VM\n\
/dev/sdb1 100 50 50 50% /mnt/my disk\n";
        let mounts: Vec<String> = parse_df(df).into_iter().map(|d| d.mount).collect();
        assert_eq!(mounts, ["/", "/", "/mnt/my disk"]);
        assert_eq!(parse_df(df)[0].used_pct(), 87);
    }

    #[test]
    fn a_warning_is_said_once_and_again_when_it_turns_red() {
        let mut r = buildbox();
        let first = r.warnings();
        let rose = rising(&BTreeMap::new(), &first);
        assert_eq!(
            warning_line("buildbox", &rose).unwrap(),
            "resources on buildbox: / 87% (yellow). Fix: free space: `foremain scratch clean` lists the garbage, and with `--apply` removes it."
        );
        let last = levels(&first);
        assert_eq!(rising(&last, &r.warnings()).len(), 0);
        r.disks[0].available = 50 * GB;
        r.cores = 4;
        r.load5 = 9.5;
        let now = r.warnings();
        let rose = rising(&last, &now);
        let keys: Vec<&str> = rose.iter().map(|i| i.key.as_str()).collect();
        assert_eq!(keys, ["load", "disk:/"]);
        let line = warning_line("buildbox", &rose).unwrap();
        assert!(
            line.contains("load 9/4 (red)") && line.contains("/ 98% (red)"),
            "{line}"
        );
        assert!(line.contains("computer with room"), "{line}");
        assert_eq!(warning_line("buildbox", &[]), None);
    }

    #[test]
    fn sizes_and_spans_read_plainly() {
        assert_eq!(bytes(41 * GB), "41G");
        assert_eq!(bytes(3 * GB + GB / 5), "3.2G");
        assert_eq!(bytes(512 * 1024 * 1024), "512M");
        assert_eq!(span(100 * 60), "1h40m");
        assert_eq!(span(25 * 60), "25m");
        assert_eq!(span(3 * 86_400), "3d");
    }
}
