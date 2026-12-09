//! `foremain leaf` (docs/foreleaf.md 1): an agent makes a page, a person
//! answers it, the agent reads the typed answer.
//!
//! | Command | Exit |
//! |---|---|
//! | `foremain leaf build --data <json\|-> --template <name\|file> [-o page.html]`; `build <page.html> [--rebind]` | 0; 1 refused |
//! | `foremain leaf check <page.html>` | 0 clean; 1 refused |
//! | `foremain leaf get <page.html> [--data\|--manifest\|--digest]` | 0; 2 not a page |
//! | `foremain leaf open <page.html> [--phone] [--timeout 30m] [--port 4174]` | 0 answered; 4 timed out |
//! | `foremain leaf wait <page.html\|digest> [--timeout 30m] [--since n] [--any]` | 0 answered; 4 timed out |
//! | `foremain leaf events <page.html\|digest> [--since n] [--follow] [--state] [--match expr]` | 0 |
//! | `foremain leaf answer <page.html> <control>[=<value>]... \| -` | 0; 1 refused |
//! | `foremain leaf explain <code>` | 0; 2 unknown code |
//!
//! Every command reads stdin for `-`, writes results to stdout and messages
//! to stderr, takes `--json`, and prompts for nothing. The format, check,
//! inbox and listener are `foremain_leaf`'s.

use std::io::Write as _;
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_leaf::errors::Refusal;
use foremain_leaf::inbox::{Inbox, Incoming, read_arg};
use foremain_leaf::model::{Event, Kind};
use foremain_leaf::{build, page};
use serde_json::{Value, json};

/// The verbs that run.
pub const BUILT: &[&str] = &[
    "build", "check", "get", "open", "wait", "events", "answer", "explain",
];

/// `open`'s port unless `--port` says otherwise.
pub const PORT: u16 = 4174;

const EXIT_REFUSED: u8 = 1;
const EXIT_NOT_PAGE: u8 = 2;
const EXIT_TIMED_OUT: u8 = 4;

fn json_flag() -> Arg {
    Arg::new("json")
        .long("json")
        .action(ArgAction::SetTrue)
        .help("Print the result as JSON")
}

fn page_arg(help: &'static str) -> Arg {
    Arg::new("page")
        .required(true)
        .value_name("PAGE")
        .help(help)
}

fn timeout_arg() -> Arg {
    Arg::new("timeout")
        .long("timeout")
        .value_name("DURATION")
        .default_value("30m")
        .help("How long to wait: 90s, 30m, 2h")
}

fn since_arg() -> Arg {
    Arg::new("since")
        .long("since")
        .value_name("SEQ")
        .value_parser(clap::value_parser!(u64))
        .help("Only events after this seq")
}

/// The `leaf` command.
pub fn command() -> Command {
    Command::new("leaf")
        .about("Pages an agent makes and a person answers on any device; the answer returns as a typed event (docs/foreleaf.md)")
        .subcommand_required(true)
        .subcommand(
            Command::new("build")
                .about("Make a page from data and a template, or stamp a hand-written page with the runtime and its policy")
                .arg(Arg::new("page").value_name("PAGE").help("A hand-written page to stamp (- for stdin)"))
                .arg(Arg::new("data").long("data").value_name("JSON|-").help("The page's data: a JSON file, or - for stdin"))
                .arg(Arg::new("template").long("template").value_name("NAME|FILE").help("approve, choose, report, or a template file"))
                .arg(Arg::new("out").short('o').long("out").value_name("FILE").help("Write the page here (default stdout)"))
                .arg(Arg::new("rebind").long("rebind").action(ArgAction::SetTrue).help("Rewrite every bound text from the data block"))
                .arg(json_flag()),
        )
        .subcommand(
            Command::new("check")
                .about("Verify a page; every refusal prints a code, a line and its fix")
                .arg(page_arg("The page (- for stdin)"))
                .arg(json_flag()),
        )
        .subcommand(
            Command::new("get")
                .about("Read a page as data, without a browser")
                .arg(page_arg("The page (- for stdin)"))
                .arg(Arg::new("data").long("data").action(ArgAction::SetTrue).help("Only the data block"))
                .arg(Arg::new("manifest").long("manifest").action(ArgAction::SetTrue).help("Only the manifest"))
                .arg(Arg::new("digest").long("digest").action(ArgAction::SetTrue).help("Only the digest, sha256:<hex>"))
                .arg(json_flag()),
        )
        .subcommand(
            Command::new("open")
                .about("Serve the page on loopback, collect answers in its inbox, print the submitted answer and exit")
                .arg(page_arg("The page"))
                .arg(Arg::new("phone").long("phone").action(ArgAction::SetTrue).help("Print the address under serve.origin, with a QR code, for a phone on the private network"))
                .arg(timeout_arg())
                .arg(Arg::new("port").long("port").value_name("PORT").value_parser(clap::value_parser!(u16)).help("Loopback port (default 4174; 0 picks a free one)"))
                .arg(since_arg().help("Return a submit after this seq (default: the inbox's last, so only a new answer)"))
                .arg(json_flag()),
        )
        .subcommand(
            Command::new("wait")
                .about("Block until the page's inbox holds a submitted answer, and print it")
                .arg(page_arg("The page, or its digest"))
                .arg(timeout_arg())
                .arg(since_arg())
                .arg(Arg::new("any").long("any").action(ArgAction::SetTrue).help("Return on any event, not only a submit"))
                .arg(json_flag()),
        )
        .subcommand(
            Command::new("events")
                .about("Print the page's inbox")
                .arg(page_arg("The page, or its digest"))
                .arg(since_arg())
                .arg(Arg::new("follow").long("follow").action(ArgAction::SetTrue).help("Keep printing new events"))
                .arg(Arg::new("state").long("state").action(ArgAction::SetTrue).help("The latest value of each control, per viewer"))
                .arg(Arg::new("match").long("match").value_name("EXPR").help("Only events whose address <digest>/<control> matches; * one part, ** any"))
                .arg(json_flag()),
        )
        .subcommand(
            Command::new("answer")
                .about("Answer from the terminal (a bare control name presses a button or submit), or append answers copied out of a page (-)")
                .arg(page_arg("The page, or its digest"))
                .arg(Arg::new("answers").num_args(0..).value_name("CONTROL[=VALUE]").help("Answers in order; - reads copied answers on stdin"))
                .arg(json_flag()),
        )
        .subcommand(
            Command::new("explain")
                .about("What a LEAF- code means, its cause and its fix")
                .arg(Arg::new("code").required(true).value_name("CODE"))
                .arg(json_flag()),
        )
}

fn state_dir() -> Result<PathBuf, String> {
    foremain_sys::paths::Paths::from_process()
        .state()
        .map_err(|e| e.to_string())
}

fn say(m: &ArgMatches, text: &str, v: &Value) {
    let mut out = std::io::stdout().lock();
    let _ = if m.get_flag("json") {
        writeln!(out, "{v}")
    } else {
        writeln!(out, "{text}")
    };
}

fn refuse(file: &str, r: &Refusal, code: u8) -> ExitCode {
    eprint!("{}", r.render(file));
    ExitCode::from(code)
}

fn fail(e: &str) -> ExitCode {
    eprintln!("foremain leaf: {e}");
    ExitCode::from(EXIT_NOT_PAGE)
}

/// Run `foremain leaf`.
pub fn run(m: &ArgMatches) -> ExitCode {
    match m.subcommand() {
        Some(("build", sm)) => build_cmd(sm),
        Some(("check", sm)) => check_cmd(sm),
        Some(("get", sm)) => get_cmd(sm),
        Some(("open", sm)) => open_cmd(sm),
        Some(("wait", sm)) => wait_cmd(sm),
        Some(("events", sm)) => events_cmd(sm),
        Some(("answer", sm)) => answer_cmd(sm),
        Some(("explain", sm)) => explain_cmd(sm),
        _ => ExitCode::from(EXIT_NOT_PAGE),
    }
}

fn text_of(arg: &str) -> Result<String, String> {
    let b = read_arg(arg).map_err(|e| format!("{arg}: {e}"))?;
    String::from_utf8(b).map_err(|_| format!("{arg}: not UTF-8"))
}

fn kib(n: usize) -> String {
    #[allow(clippy::cast_precision_loss)]
    let k = n as f64 / 1024.0;
    format!("{k:.1} KiB")
}

fn build_cmd(m: &ArgMatches) -> ExitCode {
    let get = |k: &str| m.get_one::<String>(k).map(String::as_str);
    let built = match (get("page"), get("data"), get("template")) {
        (Some(p), None, None) => match text_of(p) {
            Ok(src) => build::hand_written(&src, m.get_flag("rebind")),
            Err(e) => return fail(&e),
        },
        (None, Some(d), Some(t)) => {
            let data: Value = match text_of(d)
                .and_then(|s| serde_json::from_str(&s).map_err(|e| format!("{d}: {e}")))
            {
                Ok(v) => v,
                Err(e) => return fail(&e),
            };
            let template = match build::template(t) {
                Some(s) => s.to_owned(),
                None => match text_of(t) {
                    Ok(s) => s,
                    Err(e) => {
                        return fail(&format!(
                            "{e}\nthe built-in templates are approve, choose and report"
                        ));
                    }
                },
            };
            build::from_template(&template, &data)
        }
        _ => return fail("build takes --data and --template, or one hand-written page"),
    };
    let out_name = get("out").unwrap_or("-");
    let page = match built {
        Ok(p) => p,
        Err(r) => return refuse(out_name, &r, EXIT_REFUSED),
    };
    let report = page::check(&page);
    if !report.ok {
        for r in &report.refusals {
            eprint!("{}", r.render(out_name));
        }
        eprintln!(
            "{} refusal{}",
            report.refusals.len(),
            if report.refusals.len() == 1 { "" } else { "s" }
        );
        return ExitCode::from(EXIT_REFUSED);
    }
    let line = format!(
        "{out_name}  {}  {}  {} controls",
        &report.digest[..19],
        kib(page.len()),
        report.controls
    );
    let v = json!({"schema": "leaf.build.v1", "file": out_name, "digest": report.digest, "bytes": page.len(), "controls": report.controls});
    match get("out") {
        Some(o) if o != "-" => {
            if let Err(e) = std::fs::write(o, &page) {
                return fail(&format!("{o}: {e}"));
            }
            say(m, &line, &v);
        }
        _ => {
            print!("{page}");
            eprintln!("{line}");
        }
    }
    ExitCode::SUCCESS
}

fn check_cmd(m: &ArgMatches) -> ExitCode {
    let file = m.get_one::<String>("page").map_or("-", String::as_str);
    let src = match text_of(file) {
        Ok(s) => s,
        Err(e) => return fail(&e),
    };
    let r = page::check(&src);
    if m.get_flag("json") {
        println!("{}", serde_json::to_string(&r).unwrap_or_default());
    } else if r.ok {
        println!(
            "ok  {}  {} of {} data values bound",
            &r.digest[..19],
            r.bound,
            r.values
        );
    } else {
        for x in &r.refusals {
            print!("{}", x.render(file));
        }
        println!(
            "{} refusal{}",
            r.refusals.len(),
            if r.refusals.len() == 1 { "" } else { "s" }
        );
    }
    ExitCode::from(if r.ok { 0 } else { EXIT_REFUSED })
}

fn get_cmd(m: &ArgMatches) -> ExitCode {
    let file = m.get_one::<String>("page").map_or("-", String::as_str);
    let bytes = match read_arg(file) {
        Ok(b) => b,
        Err(e) => return fail(&format!("{file}: {e}")),
    };
    let digest = foremain_leaf::digest(&bytes);
    let read = match std::str::from_utf8(&bytes)
        .map_err(|_| Refusal::new("LEAF-001", None, "not UTF-8"))
        .and_then(page::read)
    {
        Ok(r) => r,
        Err(r) => return refuse(file, &r, EXIT_NOT_PAGE),
    };
    let pretty = |v: &Value| serde_json::to_string_pretty(v).unwrap_or_default();
    if m.get_flag("digest") {
        say(m, &digest, &json!({"digest": digest}));
    } else if m.get_flag("data") {
        println!("{}", pretty(&read.data));
    } else if m.get_flag("manifest") {
        println!(
            "{}",
            pretty(&serde_json::to_value(&read.manifest).unwrap_or_default())
        );
    } else {
        let v = json!({"schema": "leaf.get.v1", "digest": digest, "manifest": read.manifest, "data": read.data});
        println!("{}", pretty(&v));
    }
    ExitCode::SUCCESS
}

/// The inbox of a page file, or of a digest this computer has seen.
fn inbox(arg: &str) -> Result<(Inbox, Vec<u8>), Refusal> {
    let state = state_dir().map_err(|e| Refusal::new("LEAF-060", None, e))?;
    if arg == "-" || std::path::Path::new(arg).is_file() {
        let bytes =
            read_arg(arg).map_err(|e| Refusal::new("LEAF-060", None, format!("{arg}: {e}")))?;
        return Inbox::for_page(&state, &bytes).map(|i| (i, bytes));
    }
    let i = Inbox::for_digest(&state, arg)?;
    let bytes = std::fs::read(i.dir.join("page.html")).unwrap_or_default();
    Ok((i, bytes))
}

fn timeout(m: &ArgMatches) -> Result<Duration, String> {
    let t = m.get_one::<String>("timeout").map_or("30m", String::as_str);
    foremain_leaf::duration(t).ok_or_else(|| format!("--timeout {t}: use 90s, 30m, 2h or 1d"))
}

fn print_event(e: &Event) {
    println!("{}", serde_json::to_string(e).unwrap_or_default());
}

fn wait_cmd(m: &ArgMatches) -> ExitCode {
    let arg = m.get_one::<String>("page").map_or("-", String::as_str);
    let limit = match timeout(m) {
        Ok(d) => d,
        Err(e) => return fail(&e),
    };
    let (ib, _) = match inbox(arg) {
        Ok(x) => x,
        Err(r) => return refuse(arg, &r, EXIT_NOT_PAGE),
    };
    let since = m.get_one::<u64>("since").copied().unwrap_or(0);
    if let Some(e) = ib.wait(since, m.get_flag("any"), limit) {
        print_event(&e);
        return ExitCode::SUCCESS;
    }
    eprintln!(
        "foremain leaf wait: no answer within {}; answers stay in the inbox",
        m.get_one::<String>("timeout").map_or("", String::as_str)
    );
    ExitCode::from(EXIT_TIMED_OUT)
}

/// `serve.origin` (or `serve.proxy`) from the user config.
fn phone_origin() -> Result<String, String> {
    let fix = "fix: put `serve:\n  origin: https://<this computer's tailnet name>` in config.yaml; its HTTPS front end forwards /leaf/ to this port";
    let dir = foremain_sys::paths::Paths::from_process()
        .config()
        .map_err(|e| e.to_string())?;
    let p = dir.join("config.yaml");
    let text = std::fs::read_to_string(&p).map_err(|_| format!("no serve.origin\n{fix}"))?;
    let v: serde_norway::Value =
        serde_norway::from_str(&text).map_err(|e| format!("{}: {e}", p.display()))?;
    let s = v.get("serve");
    let origin = s
        .and_then(|s| s.get("origin").or_else(|| s.get("proxy")))
        .and_then(|o| o.as_str())
        .ok_or_else(|| format!("no serve.origin\n{fix}"))?;
    let o = foremain_serve::listen::check_origin(origin)?;
    if !o.starts_with("https://") {
        return Err(format!(
            "serve.origin {o} is not HTTPS; plain HTTP is never offered to another device\n{fix}"
        ));
    }
    Ok(o)
}

fn open_cmd(m: &ArgMatches) -> ExitCode {
    let file = m.get_one::<String>("page").map_or("-", String::as_str);
    let limit = match timeout(m) {
        Ok(d) => d,
        Err(e) => return fail(&e),
    };
    let src = match text_of(file) {
        Ok(s) => s,
        Err(e) => return fail(&e),
    };
    let report = page::check(&src);
    if !report.ok {
        for r in &report.refusals {
            eprint!("{}", r.render(file));
        }
        return ExitCode::from(EXIT_REFUSED);
    }
    let phone = m.get_flag("phone");
    let origin = if phone {
        match phone_origin() {
            Ok(o) => Some(o),
            Err(e) => return fail(&e),
        }
    } else {
        None
    };
    let (ib, bytes) = match inbox(file) {
        Ok(x) => x,
        Err(r) => return refuse(file, &r, EXIT_NOT_PAGE),
    };
    let port = m.get_one::<u16>("port").copied().unwrap_or(PORT);
    let listener = match TcpListener::bind(("127.0.0.1", port)) {
        Ok(l) => l,
        Err(e) => {
            return fail(&format!(
                "127.0.0.1:{port}: {e}\nfix: pass --port <free port>, or --port 0 for any"
            ));
        }
    };
    let port = listener.local_addr().map_or(port, |a| a.port());
    let token = foremain_leaf::token();
    let since = m
        .get_one::<u64>("since")
        .copied()
        .unwrap_or_else(|| ib.last_seq());
    let url = match &origin {
        Some(o) => format!("{o}/leaf/{token}"),
        None => format!("http://127.0.0.1:{port}/leaf/{token}"),
    };
    let site = foremain_leaf::serve::Site {
        token,
        page: bytes,
        inbox: ib.clone(),
        origins: origin.clone().into_iter().collect(),
    };
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || foremain_leaf::serve::run(&listener, site, &tx));
    let wait_for = m.get_one::<String>("timeout").map_or("30m", String::as_str);
    if phone {
        if let Ok(q) = foremain_serve::qr(&url) {
            eprintln!("{q}");
        }
        eprintln!("open: {url}  (QR code above; waiting up to {wait_for})");
        eprintln!(
            "      the private network's HTTPS front end forwards /leaf/ to 127.0.0.1:{port}"
        );
    } else {
        eprintln!("open: {url}  (waiting up to {wait_for})");
    }
    let start = std::time::Instant::now();
    loop {
        if let Some(e) = ib.wait(since, false, Duration::ZERO) {
            // Let the listener finish answering the viewer that sent it.
            let _ = rx.recv_timeout(Duration::from_millis(200));
            print_event(&e);
            return ExitCode::SUCCESS;
        }
        if start.elapsed() >= limit {
            eprintln!("foremain leaf open: no answer within {wait_for}; answers stay in the inbox");
            return ExitCode::from(EXIT_TIMED_OUT);
        }
        let _ = rx.recv_timeout(Duration::from_millis(50));
    }
}

fn events_cmd(m: &ArgMatches) -> ExitCode {
    let arg = m.get_one::<String>("page").map_or("-", String::as_str);
    let (ib, _) = match inbox(arg) {
        Ok(x) => x,
        Err(r) => return refuse(arg, &r, EXIT_NOT_PAGE),
    };
    let expr = m.get_one::<String>("match");
    let keep = |e: &Event| {
        expr.is_none_or(|x| foremain_leaf::inbox::matches(x, &format!("{}/{}", e.page, e.control)))
    };
    let mut since = m.get_one::<u64>("since").copied().unwrap_or(0);
    if m.get_flag("state") {
        let evs: Vec<Event> = ib
            .events()
            .into_iter()
            .filter(|e| e.seq > since && keep(e))
            .collect();
        for s in foremain_leaf::inbox::state(&evs) {
            println!("{s}");
        }
        return ExitCode::SUCCESS;
    }
    loop {
        let from = since;
        for e in ib.events().into_iter().filter(|e| e.seq > from) {
            since = e.seq;
            if !keep(&e) {
                continue;
            }
            if m.get_flag("json") {
                print_event(&e);
            } else {
                println!(
                    "{}  {}  {}  {}  {}",
                    e.seq,
                    e.control,
                    e.kind.name(),
                    e.viewer,
                    e.value
                );
            }
        }
        let _ = std::io::stdout().flush();
        if !m.get_flag("follow") {
            return ExitCode::SUCCESS;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// The value a terminal answer `control=value` stands for.
fn parse_value(kind: Kind, raw: Option<&str>) -> Result<Value, String> {
    let Some(s) = raw else {
        return match kind {
            Kind::Button | Kind::Toggle => Ok(Value::Bool(true)),
            Kind::Submit => Ok(Value::Null),
            k => Err(format!("a {} needs =<value>", k.name())),
        };
    };
    Ok(match kind {
        Kind::Toggle | Kind::Button => Value::Bool(matches!(s, "true" | "yes" | "on" | "1")),
        Kind::Number | Kind::Range => serde_json::from_str::<serde_json::Number>(s)
            .map(Value::Number)
            .map_err(|_| format!("{s:?} is not a number"))?,
        Kind::Multi | Kind::Rank => match serde_json::from_str::<Value>(s) {
            Ok(v @ Value::Array(_)) => v,
            _ => Value::Array(
                s.split(',')
                    .map(|x| Value::String(x.trim().to_owned()))
                    .filter(|x| x != "")
                    .collect(),
            ),
        },
        Kind::Submit => serde_json::from_str(s)
            .map_err(|e| format!("a submit's value is a JSON object: {e}"))?,
        _ => Value::String(s.to_owned()),
    })
}

fn answer_cmd(m: &ArgMatches) -> ExitCode {
    let arg = m.get_one::<String>("page").map_or("-", String::as_str);
    let answers: Vec<&str> = m
        .get_many::<String>("answers")
        .map_or_else(Vec::new, |v| v.map(String::as_str).collect());
    let (ib, _) = match inbox(arg) {
        Ok(x) => x,
        Err(r) => return refuse(arg, &r, EXIT_NOT_PAGE),
    };
    let mut incoming = Vec::new();
    if answers == ["-"] {
        let text = match text_of("-") {
            Ok(t) => t,
            Err(e) => return fail(&e),
        };
        for l in text.lines().filter(|l| !l.trim().is_empty()) {
            match serde_json::from_str::<Incoming>(l) {
                Ok(i) => incoming.push(i),
                Err(e) => {
                    return refuse(
                        arg,
                        &Refusal::new("LEAF-050", None, format!("a copied answer: {e}")),
                        EXIT_REFUSED,
                    );
                }
            }
        }
    } else {
        if answers.is_empty() {
            return fail("answer takes <control>[=<value>]... or -");
        }
        let viewer = "v:terminal".to_owned();
        let mut values: serde_json::Map<String, Value> = serde_json::Map::new();
        for e in foremain_leaf::inbox::state(&ib.events()) {
            if e["viewer"] == viewer.as_str()
                && let Some(c) = e["control"].as_str()
            {
                values.insert(c.to_owned(), e["value"].clone());
            }
        }
        for a in answers {
            let (name, raw) = a.split_once('=').map_or((a, None), |(k, v)| (k, Some(v)));
            let Some(c) = ib.manifest.controls.iter().find(|c| c.id == name) else {
                return refuse(
                    arg,
                    &Refusal::new(
                        "LEAF-050",
                        None,
                        format!("the page declares no control {name:?}"),
                    ),
                    EXIT_REFUSED,
                );
            };
            let mut value = match parse_value(c.kind, raw) {
                Ok(v) => v,
                Err(e) => {
                    return refuse(
                        arg,
                        &Refusal::new("LEAF-050", None, format!("{name}: {e}")),
                        EXIT_REFUSED,
                    );
                }
            };
            if c.kind == Kind::Submit && value.is_null() {
                value = Value::Object(
                    c.controls
                        .iter()
                        .filter_map(|k| values.get(k).map(|v| (k.clone(), v.clone())))
                        .collect(),
                );
            }
            values.insert(c.id.clone(), value.clone());
            incoming.push(Incoming {
                control: c.id.clone(),
                kind: Some(c.kind),
                value,
                viewer: viewer.clone(),
                id: foremain_leaf::inbox::uuid(),
                at: foremain_leaf::inbox::now(),
            });
        }
    }
    for i in &incoming {
        match ib.append(i) {
            Ok(e) if m.get_flag("json") => print_event(&e),
            Ok(e) => println!("{}  {}  {}  {}", e.seq, e.control, e.kind.name(), e.value),
            Err(r) => return refuse(arg, &r, EXIT_REFUSED),
        }
    }
    ExitCode::SUCCESS
}

fn explain_cmd(m: &ArgMatches) -> ExitCode {
    let code = m.get_one::<String>("code").map_or("", String::as_str);
    let Some(e) = foremain_leaf::errors::explain(code) else {
        eprintln!(
            "foremain leaf explain: no code {code}; the codes are LEAF-001 to LEAF-060 (docs/leaf-errors.md)"
        );
        return ExitCode::from(EXIT_NOT_PAGE);
    };
    let text = format!(
        "{}  {}\n\ncause: {}\nfix:   {}",
        e.code, e.title, e.cause, e.fix
    );
    say(m, &text, &serde_json::to_value(&e).unwrap_or_default());
    ExitCode::SUCCESS
}
