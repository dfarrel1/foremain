//! The stalled-receive detector: the last step of the repair ladder, for a
//! daemon that runs but no longer receives (4 Dec 2026: a receive thread
//! blocked, 820 KB unread in the socket, the process up for hours).
//!
//! It runs on its own operating-system thread, outside the async runtime
//! and the lane locks, and reads only atomics, so it fires even when those
//! are wedged. A stall is any of:
//! - the async runtime has not ticked for `RUNTIME_LIMIT`;
//! - bytes have waited unread in one of the daemon's link sockets for
//!   `PENDING_LIMIT` with no sample received meanwhile (Linux, read from
//!   `/proc/net/tcp*`);
//! - a peer is on the link, so canaries are due, and nothing was received
//!   for `limit` (abusd.json `stall_seconds`).
//!
//! On a stall it appends one line to the bus file (published after the
//! restart) and exits with status 3, so launchd (`KeepAlive`
//! `SuccessfulExit` false) or systemd (`Restart=on-failure`) restarts it.
//!
//! Times are monotonic (`Instant`): a laptop asleep does not age them.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// The exit status of a stall.
pub const EXIT_STALL: i32 = 3;
/// The runtime must tick at least this often.
pub const RUNTIME_LIMIT: Duration = Duration::from_secs(60);
/// Bytes may wait unread in a link socket this long with nothing received.
pub const PENDING_LIMIT: Duration = Duration::from_secs(60);

static START: OnceLock<Instant> = OnceLock::new();
static TICK_MS: AtomicU64 = AtomicU64::new(0);
static RX_MS: AtomicU64 = AtomicU64::new(0);
static PEERS_UP: AtomicI64 = AtomicI64::new(0);

fn ms() -> u64 {
    let start = START.get_or_init(Instant::now);
    u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// The async runtime is alive: called every second from a task.
pub fn tick() {
    TICK_MS.store(ms(), Ordering::Relaxed);
}

/// A sample arrived from the link: called from the transport's receive
/// callbacks.
pub fn received() {
    RX_MS.store(ms(), Ordering::Relaxed);
}

/// A peer's daemon appeared on (`true`) or left (`false`) a lane.
pub fn peer(up: bool) {
    if up {
        PEERS_UP.fetch_add(1, Ordering::Relaxed);
    } else {
        // Never below zero: a leave seen without its appearance.
        let _ = PEERS_UP.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
            Some((n - 1).max(0))
        });
    }
}

/// What the detector sees at one moment, in milliseconds since start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sample {
    pub now: u64,
    pub tick: u64,
    pub rx: u64,
    pub peers_up: i64,
    /// Since when bytes have waited unread in a link socket, if they do.
    pub pending_since: Option<u64>,
}

/// Why the daemon is stalled, if it is.
pub fn stalled(s: Sample, limit: Duration) -> Option<String> {
    let limit_ms = u64::try_from(limit.as_millis()).unwrap_or(u64::MAX);
    let age = |t: u64| s.now.saturating_sub(t);
    if age(s.tick) > as_ms(RUNTIME_LIMIT) {
        return Some(format!(
            "the async runtime has not run for {}s",
            age(s.tick) / 1000
        ));
    }
    if let Some(p) = s.pending_since
        && age(p) > as_ms(PENDING_LIMIT)
        && s.rx < p
    {
        return Some(format!(
            "bytes have waited unread in a link socket for {}s and nothing was received",
            age(p) / 1000
        ));
    }
    if s.peers_up > 0 && age(s.rx) > limit_ms {
        return Some(format!(
            "a peer is on the link but nothing was received for {}s (limit {}s)",
            age(s.rx) / 1000,
            limit.as_secs()
        ));
    }
    None
}

fn as_ms(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// Bytes waiting unread in TCP sockets whose local or remote port is one of
/// `ports`, from the text of `/proc/net/tcp` or `/proc/net/tcp6`.
pub fn pending_bytes(proc_net_tcp: &str, ports: &[u16]) -> u64 {
    let mut total = 0;
    for line in proc_net_tcp.lines().skip(1) {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 5 {
            continue;
        }
        let port = |addr: &str| {
            addr.rsplit_once(':')
                .and_then(|(_, p)| u16::from_str_radix(p, 16).ok())
        };
        let ours = [f[1], f[2]]
            .iter()
            .filter_map(|a| port(a))
            .any(|p| ports.contains(&p));
        // State 01 is ESTABLISHED.
        if !ours || f[3] != "01" {
            continue;
        }
        if let Some((_, rx)) = f[4].split_once(':') {
            total += u64::from_str_radix(rx, 16).unwrap_or(0);
        }
    }
    total
}

/// The TCP ports of endpoints such as `tls/100.114.108.122:7451`.
pub fn endpoint_ports(endpoints: &[String]) -> Vec<u16> {
    endpoints
        .iter()
        .filter_map(|e| e.rsplit_once(':').and_then(|(_, p)| p.parse().ok()))
        .collect()
}

fn read_pending(ports: &[u16]) -> u64 {
    ["/proc/net/tcp", "/proc/net/tcp6"]
        .iter()
        .filter_map(|p| std::fs::read_to_string(p).ok())
        .map(|t| pending_bytes(&t, ports))
        .sum()
}

/// Starts the detector thread. `on_stall` runs once, on the detector's
/// thread, before the process exits with [`EXIT_STALL`].
pub fn spawn(limit: Duration, ports: Vec<u16>, on_stall: impl FnOnce(&str) + Send + 'static) {
    let now = ms();
    TICK_MS.store(now, Ordering::Relaxed);
    RX_MS.store(now, Ordering::Relaxed);
    let _ = std::thread::Builder::new()
        .name("abusd-stall".into())
        .spawn(move || {
            let mut pending_since = None;
            loop {
                std::thread::sleep(Duration::from_secs(5));
                let now = ms();
                pending_since = match (read_pending(&ports), pending_since) {
                    (0, _) => None,
                    (_, Some(t)) if RX_MS.load(Ordering::Relaxed) < t => Some(t),
                    _ => Some(now),
                };
                let s = Sample {
                    now,
                    tick: TICK_MS.load(Ordering::Relaxed),
                    rx: RX_MS.load(Ordering::Relaxed),
                    peers_up: PEERS_UP.load(Ordering::Relaxed),
                    pending_since,
                };
                if let Some(why) = stalled(s, limit) {
                    let line =
                        format!("stalled: {why}; exiting so the service manager restarts abusd");
                    eprintln!("abusd: {line}");
                    on_stall(&line);
                    std::process::exit(EXIT_STALL);
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: Duration = Duration::from_secs(600);

    fn at(now: u64) -> Sample {
        Sample {
            now,
            tick: now,
            rx: now,
            peers_up: 1,
            pending_since: None,
        }
    }

    #[test]
    fn a_receiving_daemon_is_not_stalled() {
        assert_eq!(stalled(at(1_000_000), LIMIT), None);
        // No peer on the link: silence is expected.
        let quiet = Sample {
            rx: 0,
            peers_up: 0,
            ..at(10_000_000)
        };
        assert_eq!(stalled(quiet, LIMIT), None);
    }

    /// The 4 Dec shape: the peer is on the link, its bytes wait in the
    /// socket, and nothing is received.
    #[test]
    fn unread_bytes_with_no_receive_is_a_stall() {
        let s = Sample {
            rx: 1_000,
            pending_since: Some(2_000),
            ..at(2_000 + 61_000)
        };
        assert!(stalled(s, LIMIT).unwrap().contains("unread"));
        // Bytes waiting while samples still arrive: a busy link, not a stall.
        let busy = Sample {
            rx: 50_000,
            pending_since: Some(2_000),
            ..at(63_000)
        };
        assert_eq!(stalled(busy, LIMIT), None);
    }

    #[test]
    fn canaries_due_but_nothing_received_is_a_stall() {
        let s = Sample {
            rx: 0,
            ..at(601_000)
        };
        assert!(stalled(s, LIMIT).unwrap().contains("nothing was received"));
    }

    #[test]
    fn a_runtime_that_stopped_ticking_is_a_stall() {
        let s = Sample {
            tick: 0,
            ..at(61_000)
        };
        assert!(stalled(s, LIMIT).unwrap().contains("runtime"));
    }

    #[test]
    fn pending_bytes_count_only_established_link_sockets() {
        // Port 7451 is 1D1B; 22 is 0016.
        let t = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 7A6C7264:1D1B 7D005364:E925 01 00000000:000C8000 00:00000000 00000000  1000        0 1
   1: 7A6C7264:0016 7D005364:E926 01 00000000:00000100 00:00000000 00000000  1000        0 2
   2: 00000000:1D1B 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 3
";
        assert_eq!(pending_bytes(t, &[7451]), 0xC8000);
        assert_eq!(pending_bytes(t, &[9999]), 0);
        assert_eq!(
            endpoint_ports(&["tls/100.114.108.122:7451".into(), "tcp/[::1]:80".into()]),
            vec![7451, 80]
        );
    }
}
