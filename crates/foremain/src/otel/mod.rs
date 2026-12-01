//! `foremain otel`: OpenTelemetry export of what foremAIn records (design 26).
//!
//! `foremain otel export --backfill --since 30d` scans usage, then sends the
//! window's model calls, sessions, tool calls, usage-limit waits, hook events
//! and bus health to the OTLP endpoint as traces and gauges. Only numbers,
//! classes, identifiers and hashes are sent (26.2).

pub mod live;
pub mod report;
pub mod send;
pub mod sources;
pub mod span;

use std::fs;
use std::io::{BufRead as _, BufReader};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use clap::{Arg, ArgAction, ArgMatches, Command};
use serde_json::{Value, json};

use sources::{Notice, Transcript};
use span::{Gauge, Span, ns};

/// The `otel` command.
pub fn command() -> Command {
    Command::new("otel")
        .about("OpenTelemetry export of sessions, model calls, tool calls and hooks (design 26)")
        .subcommand_required(true)
        .subcommand(
            Command::new("export")
                .about("Send the records of a window to the OTLP endpoint")
                .arg(
                    Arg::new("backfill")
                        .long("backfill")
                        .action(ArgAction::SetTrue)
                        .required(true)
                        .help("Read what is on disk for the window (--since)"),
                )
                .arg(
                    Arg::new("since")
                        .long("since")
                        .value_name("AGE")
                        .default_value("30d")
                        .help("Window: <n>d, <n>h or <n>m"),
                )
                .arg(
                    Arg::new("out").long("out").value_name("FILE").help(
                        "Write the OTLP JSON requests to FILE, one per line, instead of sending",
                    ),
                )
                .arg(
                    Arg::new("json")
                        .long("json")
                        .action(ArgAction::SetTrue)
                        .help("Print the counts as JSON"),
                ),
        )
        .subcommand(
            Command::new("flush")
                .about("Send what is new since the last flush (started by the hook; fails open)"),
        )
        .subcommand(
            Command::new("report")
                .about("Run the saved queries against ClickHouse and print them as tables")
                .arg(
                    Arg::new("days")
                        .long("days")
                        .value_name("N")
                        .default_value("30")
                        .value_parser(clap::value_parser!(u32).range(1..))
                        .help("Window in days"),
                )
                .arg(
                    Arg::new("query")
                        .long("query")
                        .value_name("NAME")
                        .value_parser(report::QUERIES.iter().map(|q| q.0).collect::<Vec<_>>())
                        .help("Run only this query"),
                )
                .arg(
                    Arg::new("format")
                        .long("format")
                        .value_name("FORMAT")
                        .default_value("PrettyCompactMonoBlock")
                        .help("ClickHouse output format (TSVWithNames, JSON, ...)"),
                ),
        )
}

/// `30d`, `12h`, `90m` to seconds.
pub fn parse_age(s: &str) -> Option<i64> {
    let (n, unit) = s.split_at(s.len().checked_sub(1)?);
    let n: i64 = n.parse().ok()?;
    let mult = match unit {
        "d" => 86_400,
        "h" => 3_600,
        "m" => 60,
        _ => return None,
    };
    (n > 0).then_some(n * mult)
}

/// What a window's records produced.
#[derive(Debug, Default)]
pub struct Collected {
    /// Spans, sessions first.
    pub spans: Vec<Span>,
    /// Gauges.
    pub gauges: Vec<Gauge>,
}

impl Collected {
    /// Spans by name: `session`, `chat`, `execute_tool`, `hook`,
    /// `usage_limit.wait`.
    pub fn counts(&self) -> Value {
        let mut c = std::collections::BTreeMap::<&str, u64>::new();
        for s in &self.spans {
            let k = s.name.split(' ').next().unwrap_or("");
            *c.entry(k).or_default() += 1;
        }
        json!({"spans": c, "gauges": self.gauges.len()})
    }
}

/// The inputs of one export, read from disk by [`gather`].
#[derive(Debug, Default)]
pub struct Inputs {
    /// Ledger lines of the window.
    pub calls: Vec<crate::usage::Call>,
    /// Session registry entries.
    pub registry: Vec<foremain_core::session::SessionRecord>,
    /// Tool-call spans from transcripts.
    pub tools: Vec<Span>,
    /// Limit notices with their machine.
    pub notices: Vec<(String, Notice)>,
    /// Hook spans.
    pub hooks: Vec<Span>,
    /// Gauges.
    pub gauges: Vec<Gauge>,
}

/// Assemble the spans of a window from its inputs.
pub fn assemble(inp: Inputs, machine: &str, since_ns: u64, now_ns: u64) -> Collected {
    let reg = sources::registry(&inp.registry);
    let mut spans = sources::session_spans(&inp.calls, &reg, machine, since_ns);
    spans.extend(inp.calls.iter().map(sources::call_span));
    spans.extend(inp.tools.into_iter().filter(|s| s.start_ns >= since_ns));
    spans.extend(sources::limit_spans(&inp.notices, &inp.calls, now_ns));
    spans.extend(inp.hooks);
    Collected {
        spans,
        gauges: inp.gauges,
    }
}

/// Read one transcript, line by line, into a [`Transcript`].
pub fn read_transcript(path: &Path, machine: &str, subagent: Option<String>) -> Transcript {
    let mut t = Transcript::new(machine, subagent);
    let Ok(f) = fs::File::open(path) else {
        return t;
    };
    let mut r = BufReader::new(f);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match r.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if buf.last() != Some(&b'\n') {
                    // A line still being written.
                    break;
                }
                let line = String::from_utf8_lossy(&buf[..n - 1]);
                t.line(&line, n);
            }
        }
    }
    t
}

fn mtime(p: &Path) -> i64 {
    fs::metadata(p)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

fn files_in(dir: &Path, suffix: &str) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut v: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.to_string_lossy().ends_with(suffix))
        .collect();
    v.sort();
    v
}

/// Read every source of a window from this computer's disk.
pub fn gather(since: i64, now: i64) -> Result<Inputs, String> {
    let udir = crate::usage::dir()?;
    let scanned = crate::usage::scan(&udir);
    for e in &scanned.errors {
        eprintln!("foremain otel: usage scan: {e}");
    }
    let machine = crate::usage::machine();
    let since_ns = ns(since);
    let mut inp = Inputs {
        calls: crate::usage::load(&udir, since),
        ..Inputs::default()
    };
    let paths = foremain_sys::paths::Paths::from_process();
    if let Ok(state) = paths.state() {
        let sdir = state.join("sessions");
        for p in files_in(&sdir, ".json") {
            if let Some(r) = fs::read(&p).ok().and_then(|b| {
                serde_json::from_slice::<foremain_core::session::SessionRecord>(&b).ok()
            }) {
                inp.registry.push(r);
            }
        }
        for p in files_in(&sdir, ".events.jsonl") {
            if mtime(&p) < since {
                continue;
            }
            if let Ok(text) = fs::read_to_string(&p) {
                inp.hooks
                    .extend(sources::lens_spans(&text, &machine, since_ns));
            }
        }
    }
    if let Ok(bus) = paths.app(foremain_sys::paths::Base::State, "agent-bus") {
        for p in files_in(&bus.join("health"), ".json") {
            if let Some(v) = fs::read(&p)
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            {
                inp.gauges.extend(sources::bus_gauges(&v, &machine, now));
            }
        }
    }
    for t in crate::usage::claude_dir().map_or_default(|c| crate::usage::claude_transcripts(&c)) {
        if mtime(&t) < since {
            continue;
        }
        let r = read_transcript(&t, &machine, crate::usage::subagent_name(&t));
        inp.tools.extend(r.tools);
        inp.notices
            .extend(r.notices.into_iter().map(|n| (machine.clone(), n)));
    }
    Ok(inp)
}

/// The encoded requests of a collection, traces in batches, then metrics.
pub fn requests(c: &Collected, party: &str) -> Vec<(&'static str, Value)> {
    let mut out: Vec<(&'static str, Value)> = c
        .spans
        .chunks(send::BATCH)
        .map(|b| ("/v1/traces", span::encode_traces(b, party)))
        .collect();
    if !c.gauges.is_empty() {
        out.push(("/v1/metrics", span::encode_metrics(&c.gauges, party)));
    }
    out
}

fn party() -> String {
    foremain_bus::location::load_config(&foremain_bus::Env::from_process())
        .map_or_else(|_| String::new(), |c| c.party)
}

/// Run `foremain otel ...`.
pub fn run(m: &ArgMatches) -> ExitCode {
    match m.subcommand() {
        Some(("export", em)) => export(em),
        Some(("report", rm)) => report_cmd(rm),
        Some(("flush", _)) => flush_cmd(),
        _ => ExitCode::from(2),
    }
}

fn flush_cmd() -> ExitCode {
    let paths = foremain_sys::paths::Paths::from_process();
    let Some(base) = send::endpoint(|k| std::env::var(k).ok(), paths.config().ok().as_deref())
    else {
        return ExitCode::SUCCESS;
    };
    let Ok(state) = paths.state() else {
        return ExitCode::SUCCESS;
    };
    let now = crate::sessions::ctx::unix_now();
    match live::flush(&state, &base, &party(), now) {
        Ok(m) => {
            println!("{m}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("foremain otel flush: {e}");
            ExitCode::from(1)
        }
    }
}

fn report_cmd(m: &ArgMatches) -> ExitCode {
    let days = m.get_one::<u32>("days").copied().unwrap_or(30);
    let only = m.get_one::<String>("query");
    let format = m
        .get_one::<String>("format")
        .map_or("PrettyCompactMonoBlock", String::as_str);
    let base = report::url(|k| std::env::var(k).ok());
    let mut failed = false;
    for (name, about, sql) in report::QUERIES {
        if only.is_some_and(|o| o != name) {
            continue;
        }
        println!("## {name}: {about} (last {days} days)");
        match report::run_query(&base, sql, days, format) {
            Ok(text) if text.trim().is_empty() => println!("(no rows)\n"),
            Ok(text) => println!("{text}"),
            Err(e) => {
                failed = true;
                eprintln!(
                    "foremain otel report: {name}: {e}\nwhy: the queries read ClickHouse over HTTP at {base}\nfix: set FOREMAIN_CLICKHOUSE_URL to the store's HTTP address"
                );
            }
        }
    }
    if failed {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

fn export(m: &ArgMatches) -> ExitCode {
    let since_arg = m.get_one::<String>("since").map_or("30d", String::as_str);
    let Some(age) = parse_age(since_arg) else {
        eprintln!(
            "foremain otel export: --since {since_arg} is not an age\nfix: pass <n>d, <n>h or <n>m, for example --since 30d"
        );
        return ExitCode::from(2);
    };
    let out = m.get_one::<String>("out");
    let paths = foremain_sys::paths::Paths::from_process();
    let base = send::endpoint(|k| std::env::var(k).ok(), paths.config().ok().as_deref());
    if out.is_none() && base.is_none() {
        eprintln!(
            "foremain otel export: no endpoint\nwhy: export sends to OTEL_EXPORTER_OTLP_ENDPOINT, else `endpoint` in $XDG_CONFIG_HOME/foremain/otel.json\nfix: set one of them, or pass --out <file>"
        );
        return ExitCode::from(1);
    }
    let now = crate::sessions::ctx::unix_now();
    let since = now - age;
    let inputs = match gather(since, now) {
        Ok(i) => i,
        Err(e) => {
            eprintln!("foremain otel export: {e}");
            return ExitCode::from(1);
        }
    };
    let c = assemble(inputs, &crate::usage::machine(), ns(since), ns(now));
    let reqs = requests(&c, &party());
    let (mut sent, mut errors) = (0usize, Vec::new());
    if let Some(path) = out {
        let mut text = String::new();
        for (_, body) in &reqs {
            text.push_str(&body.to_string());
            text.push('\n');
        }
        if let Err(e) = foremain_sys::fsx::write_atomic(
            Path::new(path),
            text.as_bytes(),
            foremain_sys::fsx::Mode::Private,
            foremain_sys::fsx::Durability::Atomic,
        ) {
            eprintln!("foremain otel export: {path}: {e}");
            return ExitCode::from(1);
        }
        sent = reqs.len();
    } else if let Some(base) = base {
        let s = send::Sender::new(&base, Duration::from_secs(30));
        for (p, body) in &reqs {
            match s.post(p, body) {
                Ok(()) => sent += 1,
                Err(e) => errors.push(e),
            }
        }
    }
    let mut summary = c.counts();
    summary["requests"] = json!(reqs.len());
    summary["accepted"] = json!(sent);
    summary["errors"] = json!(errors);
    if m.get_flag("json") {
        println!("{summary}");
    } else {
        println!(
            "exported {} span(s) and {} gauge(s) in {}/{} request(s): {}",
            c.spans.len(),
            c.gauges.len(),
            sent,
            reqs.len(),
            summary["spans"]
        );
        for e in errors.iter().take(5) {
            eprintln!("  {e}");
        }
    }
    if errors.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ages_parse() {
        assert_eq!(parse_age("30d"), Some(30 * 86_400));
        assert_eq!(parse_age("2h"), Some(7_200));
        assert_eq!(parse_age("0d"), None);
        assert_eq!(parse_age("d"), None);
        assert_eq!(parse_age("5y"), None);
    }
}
