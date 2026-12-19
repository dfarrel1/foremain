//! `foremain serve` (design 11): the phone page.
//!
//! | Command | Does |
//! |---|---|
//! | `foremain serve [run]` | Serve the app on the declared listener until Ctrl-C |
//! | `foremain serve pair --name <device>` | Print a one-time pairing link and its QR code (valid 5 minutes) |
//! | `foremain serve revoke <device>` | Revoke a device at once |
//! | `foremain serve status [--json]` | Listener, origin and paired devices |
//!
//! Settings come from the `serve:` section of
//! `${XDG_CONFIG_HOME}/foremain/config.yaml` (`listen`, `origin`, `tls`,
//! `push`), and the command line overrides them. New-ask notifications are
//! off until `serve.push.web: true` (Web Push to paired phones) or
//! `serve.push.ntfy.url` is set. The HTTP side, pairing and request
//! checks are in `foremain-serve`; this module supplies the data (session
//! registry, asks, bus) and the actions, as its `Backend`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_serve::devices::Store;
use foremain_serve::server::{self, Backend, DriveStart, Settings};
use foremain_serve::{listen, unix_now};
use serde_json::{Value, json};

use crate::sessions::{asks, asks_remote, collect, ctx::Ctx, keeper};
use foremain_core::ask_bus::Kind;
use foremain_core::effort_ask::Answer;
use foremain_core::effort_board::Board;
use foremain_core::effort_links::Services;

/// Recent bus lines shown on the page.
const BUS_LINES: usize = 20;

fn run_args(c: Command) -> Command {
    c.arg(
        Arg::new("listen")
            .long("listen")
            .value_name("IP:PORT")
            .help("Listen address (loopback only; default serve.listen or 127.0.0.1:8737)"),
    )
    .arg(
        Arg::new("origin")
            .long("origin")
            .value_name("URL")
            .help("The address the phone opens, https://<host> (default serve.origin)"),
    )
    .arg(
        Arg::new("bus")
            .long("bus")
            .value_name("NAME")
            .help("The bus to show and post to (default: the current directory's)"),
    )
}

/// The `serve` command.
pub fn command() -> Command {
    run_args(
        Command::new("serve")
            .about("Serve the phone page on a private listener")
            .args_conflicts_with_subcommands(true),
    )
    .subcommand(run_args(
        Command::new("run").about("Serve until Ctrl-C (the default)"),
    ))
    .subcommand(
        Command::new("pair")
            .about("Print a one-time pairing link and QR code, valid 5 minutes")
            .arg(
                Arg::new("name")
                    .long("name")
                    .required(true)
                    .value_name("DEVICE")
                    .help("A name for the phone"),
            )
            .arg(
                Arg::new("origin")
                    .long("origin")
                    .value_name("URL")
                    .help("The address the phone opens (default serve.origin)"),
            ),
    )
    .subcommand(
        Command::new("revoke")
            .about("Revoke a paired device at once")
            .arg(Arg::new("device").required(true).value_name("DEVICE")),
    )
    .subcommand(
        Command::new("service")
            .about("Run serve as a launchd agent or systemd user unit; dry run by default")
            .subcommand_required(true)
            .subcommand(
                Command::new("install")
                    .arg(Arg::new("apply").long("apply").action(ArgAction::SetTrue)),
            )
            .subcommand(
                Command::new("uninstall")
                    .arg(Arg::new("apply").long("apply").action(ArgAction::SetTrue)),
            )
            .subcommand(Command::new("status")),
    )
    .subcommand(
        Command::new("status")
            .about("Listener, origin and paired devices")
            .arg(crate::output::json_flag()),
    )
}

/// The `serve:` section of the user config.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Conf {
    listen: Option<String>,
    origin: Option<String>,
    tls: bool,
    /// `serve.push.ntfy.url`.
    ntfy: Option<String>,
    /// `serve.push.web: true`, or `serve.push.web.hosts: [...]`.
    web: bool,
    /// `serve.push.web.hosts`: self-hosted push services' hosts.
    web_hosts: Vec<String>,
    /// `serve.push.include_text` (or `notify.include_text`).
    include_text: bool,
}

pub(crate) fn conf(user_config: &crate::user_config::Loaded) -> Result<Conf, String> {
    Ok(conf_of(&user_config.required()?))
}

#[cfg(test)]
fn parse_conf(text: &str) -> Result<Conf, String> {
    foremain_core::user_config::UserConfig::parse(text).map(|c| conf_of(&c))
}

fn conf_of(user: &foremain_core::user_config::UserConfig) -> Conf {
    let v = user.doc();
    let Some(s) = v.get("serve") else {
        return Conf::default();
    };
    let get = |k: &str| s.get(k).and_then(|x| x.as_str()).map(str::to_owned);
    let push = s.get("push");
    let include = |o: Option<&serde_norway::Value>| {
        o.and_then(|p| p.get("include_text"))
            .and_then(serde_norway::Value::as_bool)
    };
    Conf {
        listen: get("listen"),
        origin: get("origin"),
        tls: s.get("tls").is_some_and(|t| !t.is_null()),
        ntfy: push
            .and_then(|p| p.get("ntfy"))
            .and_then(|n| n.get("url"))
            .and_then(|u| u.as_str())
            .map(str::to_owned),
        include_text: include(push)
            .or_else(|| include(v.get("notify")))
            .unwrap_or(false),
        web: push
            .and_then(|p| p.get("web"))
            .is_some_and(|w| w.as_bool().unwrap_or(false) || w.as_mapping().is_some()),
        web_hosts: push
            .and_then(|p| p.get("web"))
            .and_then(|w| w.get("hosts"))
            .and_then(|h| h.as_sequence())
            .map_or_default(|h| {
                h.iter()
                    .filter_map(|x| x.as_str().map(str::to_owned))
                    .collect()
            }),
    }
}

fn fail(err: &mut dyn std::io::Write, cmd: &str, e: &str) -> u8 {
    crate::say!(err, "foremain serve{cmd}: {e}");
    1
}

fn store(paths: &foremain_sys::paths::Paths) -> Result<Store, String> {
    paths
        .state()
        .map(|s| Store::new(s.join("serve")))
        .map_err(|e| e.to_string())
}

fn origin(m: &ArgMatches, c: &Conf) -> Result<String, String> {
    let o = m
        .try_get_one::<String>("origin")
        .ok()
        .flatten()
        .cloned()
        .or_else(|| c.origin.clone())
        .ok_or_else(|| {
            "no origin\nwhy: the phone opens the app at an HTTPS address, and serve accepts requests only from it (design 11.3)\nfix: put `serve:\n  origin: https://<this computer's tailnet name>` in config.yaml, or pass --origin".to_owned()
        })?;
    listen::check_origin(&o)
}

/// Run `foremain serve ...`.
pub fn run(m: &ArgMatches, ctx: &crate::repo::Ctx, io: &mut crate::repo::Io<'_>) -> u8 {
    let paths = ctx.vars.paths();
    let c = match conf(ctx.user_config()) {
        Ok(c) => c,
        Err(e) => return fail(io.err, "", &e),
    };
    match m.subcommand() {
        Some(("pair", pm)) => pair(pm, &paths, &c, io),
        Some(("revoke", rm)) => revoke(rm, &paths, io),
        Some(("status", sm)) => status(sm, &paths, &c, io),
        Some(("service", sm)) => service(sm, &paths, io),
        Some(("run", rm)) => serve(rm, &paths, &c, &ctx.cwd, &ctx.vars, io),
        _ => serve(m, &paths, &c, &ctx.cwd, &ctx.vars, io),
    }
}

fn serve(
    m: &ArgMatches,
    paths: &foremain_sys::paths::Paths,
    c: &Conf,
    cwd: &Path,
    vars: &foremain_sys::ctx::Vars,
    io: &mut crate::repo::Io<'_>,
) -> u8 {
    if let Some(why) = crate::doctor::isolation_refusal("foremain serve", vars) {
        return fail(io.err, "", &why);
    }
    let addr = m
        .get_one::<String>("listen")
        .cloned()
        .or_else(|| c.listen.clone())
        .unwrap_or_else(|| listen::DEFAULT.to_owned());
    let listen = match listen::check(&addr, c.tls) {
        Ok(a) => a,
        Err(e) => return fail(io.err, "", e.trim_start_matches("serve: ")),
    };
    let origin = match origin(m, c) {
        Ok(o) => o,
        Err(e) => return fail(io.err, "", e.trim_start_matches("serve: ")),
    };
    let dir = match store(paths) {
        Ok(s) => s.dir().to_path_buf(),
        Err(e) => return fail(io.err, "", &e),
    };
    let push = match push_settings(c, &dir) {
        Ok(p) => p,
        Err(e) => return fail(io.err, "", &e),
    };
    let backend = Local {
        bus: m.get_one::<String>("bus").cloned(),
        cwd: cwd.to_path_buf(),
        push: push_text(c),
        asks_skipped: std::sync::Mutex::default(),
        services: std::sync::Mutex::new(None),
    };
    crate::say!(
        io.err,
        "foremain serve: listening on http://{listen} for {origin}\n  publish it to your private network with its HTTPS front end (for example `tailscale serve --bg {}`), then pair a phone: foremain serve pair --name <device>",
        listen.port()
    );
    match server::run(
        Settings {
            listen,
            origin,
            dir,
            push,
        },
        Arc::new(backend),
    ) {
        Ok(()) => 0,
        Err(e) => fail(io.err, "", e.trim_start_matches("serve: ")),
    }
}

/// The notification channels the config turns on; the VAPID key is made
/// in `dir` on first use.
fn push_settings(c: &Conf, dir: &Path) -> Result<Option<foremain_serve::push::Push>, String> {
    let ntfy = c
        .ntfy
        .as_deref()
        .map(foremain_serve::push::check_url)
        .transpose()?;
    let web = if c.web {
        Some(foremain_serve::push::Web {
            vapid: foremain_serve::webpush::Vapid::load_or_create(dir)?,
            hosts: c.web_hosts.clone(),
        })
    } else {
        None
    };
    Ok(
        (ntfy.is_some() || web.is_some()).then_some(foremain_serve::push::Push {
            ntfy,
            web,
            include_text: c.include_text,
        }),
    )
}

fn push_text(c: &Conf) -> String {
    let mut on = Vec::new();
    if c.web {
        on.push("Web Push to paired phones that turned notifications on".to_owned());
    }
    if let Some(u) = &c.ntfy {
        on.push(format!("ntfy {u}"));
    }
    if on.is_empty() {
        return "off (set serve.push.web: true, or serve.push.ntfy.url)".to_owned();
    }
    if c.include_text {
        on.push("with ask text".to_owned());
    }
    on.join(", ")
}

fn service(m: &ArgMatches, paths: &foremain_sys::paths::Paths, io: &mut crate::repo::Io<'_>) -> u8 {
    let Some((verb, vm)) = m.subcommand() else {
        return 2;
    };
    let macos = cfg!(target_os = "macos");
    if !macos && !cfg!(target_os = "linux") {
        return fail(
            io.err,
            " service",
            "a service needs launchd (macOS) or systemd (Linux)",
        );
    }
    let ctx = match Ctx::from_process() {
        Ok(c) => c,
        Err(e) => return fail(io.err, " service", &e),
    };
    let bin = match crate::sessions::current_exe() {
        Ok(b) => b,
        Err(e) => return fail(io.err, " service", &e),
    };
    let log = paths.state().map_or_else(
        |_| ctx.state.join("serve/serve.log"),
        |s| s.join("serve/serve.log"),
    );
    let unit = match ctx.service_unit(
        &foremain_sys::service::SERVE,
        macos,
        &bin,
        crate::sessions::uid(),
        log,
    ) {
        Ok(u) => u,
        Err(e) => return fail(io.err, " service", &e),
    };
    let apply = vm
        .try_get_one::<bool>("apply")
        .ok()
        .flatten()
        .copied()
        .unwrap_or(false);
    crate::sessions::unit_verb_to(
        io,
        ctx.env.vars(),
        "serve service",
        "serve",
        &unit,
        verb,
        apply,
        "serve reads serve.listen and serve.origin from config.yaml; set them first.",
    )
}

fn pair(
    m: &ArgMatches,
    paths: &foremain_sys::paths::Paths,
    c: &Conf,
    io: &mut crate::repo::Io<'_>,
) -> u8 {
    let name = m.get_one::<String>("name").map_or("", String::as_str);
    let origin = match origin(m, c) {
        Ok(o) => o,
        Err(e) => return fail(io.err, " pair", e.trim_start_matches("serve: ")),
    };
    let s = match store(paths) {
        Ok(s) => s,
        Err(e) => return fail(io.err, " pair", &e),
    };
    let code = match s.new_pairing(name, unix_now()) {
        Ok(c) => c,
        Err(e) => return fail(io.err, " pair", &e),
    };
    let url = format!("{origin}/#pair={code}");
    match foremain_serve::qr(&url) {
        Ok(q) => crate::say!(io.out, "{q}"),
        Err(e) => crate::say!(io.err, "({e}; use the link)"),
    }
    crate::say!(io.out, "{url}");
    crate::say!(
        io.out,
        "Open this on the phone within 5 minutes; it works once. Then add the page to the home screen."
    );
    0
}

fn revoke(m: &ArgMatches, paths: &foremain_sys::paths::Paths, io: &mut crate::repo::Io<'_>) -> u8 {
    let device = m.get_one::<String>("device").map_or("", String::as_str);
    let s = match store(paths) {
        Ok(s) => s,
        Err(e) => return fail(io.err, " revoke", &e),
    };
    match s.revoke(device, unix_now()) {
        Ok(0) => fail(
            io.err,
            " revoke",
            &format!("no active device named {device:?}\nfix: foremain serve status lists them"),
        ),
        Ok(n) => {
            crate::say!(
                io.out,
                "revoked {n} device(s) named {device:?}; their keys stop working now"
            );
            0
        }
        Err(e) => fail(io.err, " revoke", &e),
    }
}

fn status(
    m: &ArgMatches,
    paths: &foremain_sys::paths::Paths,
    c: &Conf,
    io: &mut crate::repo::Io<'_>,
) -> u8 {
    let s = match store(paths) {
        Ok(s) => s,
        Err(e) => return fail(io.err, " status", &e),
    };
    let file = match s.load() {
        Ok(f) => f,
        Err(e) => return fail(io.err, " status", &e),
    };
    let listen = c
        .listen
        .clone()
        .unwrap_or_else(|| listen::DEFAULT.to_owned());
    let devices: Vec<Value> = file
        .devices
        .iter()
        .map(|d| {
            json!({
                "id": d.id, "name": d.name, "created": d.created,
                "last_use": d.last_use, "revoked": d.revoked,
            })
        })
        .collect();
    if m.get_flag("json") {
        crate::say!(
            io.out,
            "{}",
            crate::output::stamped(
                foremain_core::schema::Output::ServeStatus,
                &json!({"listen": listen, "origin": c.origin, "devices": devices, "push": push_text(c)})
            )
        );
        return 0;
    }
    crate::say!(io.out, "listen: {listen}");
    crate::say!(
        io.out,
        "origin: {}",
        c.origin.as_deref().unwrap_or("(not set: serve.origin)")
    );
    crate::say!(io.out, "push: {}", push_text(c));
    if file.devices.is_empty() {
        crate::say!(
            io.out,
            "devices: none paired (foremain serve pair --name <device>)"
        );
    }
    let now = unix_now();
    for d in &file.devices {
        let state = d.revoked.map_or_else(
            || {
                d.last_use.map_or("never used".to_owned(), |t| {
                    format!("last used {}s ago", now - t)
                })
            },
            |_| "revoked".to_owned(),
        );
        crate::say!(io.out, "device {} ({}): {state}", d.name, d.id);
    }
    0
}

/// The data and actions behind the page, from this computer's registry,
/// asks and bus.
struct Local {
    bus: Option<String>,
    cwd: PathBuf,
    /// The push line of the Status screen.
    push: String,
    /// What the asks screen last said it could not read, so the log says
    /// each change once and not on every page refresh.
    asks_skipped: std::sync::Mutex<Vec<String>>,
    /// The services the effort board links to, and when they were read.
    services: std::sync::Mutex<Option<(std::time::Instant, Arc<Services>)>>,
}

/// How long the status page uses one read of the linked services: a hunt and
/// a hunger pass take seconds, and the board is read every 10.
const SERVICES_FOR: std::time::Duration = std::time::Duration::from_secs(60);

impl Local {
    fn ctx() -> Result<Ctx, String> {
        Ctx::for_service(|l| eprintln!("foremain serve: {l}"))
    }

    /// The linked services, read at most once every [`SERVICES_FOR`].
    fn services(&self, ctx: &Ctx) -> Arc<Services> {
        let mut held = self
            .services
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((at, s)) = held.as_ref()
            && at.elapsed() < SERVICES_FOR
        {
            return s.clone();
        }
        let s = Arc::new(crate::status_links::services(ctx));
        *held = Some((std::time::Instant::now(), s.clone()));
        s
    }

    fn bus_lines(ctx: &Ctx, dir: &Path, bus: Option<&str>) -> Value {
        let opened = match foremain_bus::ops::open(&ctx.env, dir, bus) {
            Ok(o) => o,
            Err(e) => return json!({ "lines": [], "error": format!("no bus: {e}") }),
        };
        let ns = foremain_core::bus::INTERNAL;
        let size = opened.bus.size(ns).unwrap_or(0);
        let recs = opened
            .bus
            .read(ns, size.saturating_sub(256 * 1024))
            .map_or_default(|(r, _)| r);
        let lines: Vec<Value> = recs
            .iter()
            .rev()
            .filter(|r| r.event.topic != "session")
            .take(BUS_LINES)
            .map(|r| {
                json!({
                    "ts": r.event.ts,
                    "level": r.event.level,
                    "from": if r.event.agent.is_empty() { &r.event.session_id } else { &r.event.agent },
                    "msg": r.event.msg,
                })
            })
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        json!({ "name": opened.bus.layout.bus, "lines": lines })
    }

    fn post_as(
        &self,
        level: &str,
        topic: &str,
        msg: &str,
        to: Option<&str>,
        by: &str,
    ) -> Result<String, String> {
        let ctx = Self::ctx()?;
        let o = foremain_bus::ops::open(&ctx.env, &self.cwd, self.bus.as_deref())
            .map_err(|e| format!("{e:#}"))?;
        let mut id = o.identity.clone();
        id.provider = "phone".into();
        by.clone_into(&mut id.agent);
        let ev = foremain_bus::ops::post(
            &o.bus,
            &id,
            &foremain_bus::ops::PostOpts {
                level: level.into(),
                topic: topic.into(),
                ns: String::new(),
                reference: String::new(),
                track: String::new(),
                msg: msg.into(),
                to: to.map_or_default(|t| vec![t.to_owned()]),
                force: false,
                ..foremain_bus::ops::PostOpts::default()
            },
        )
        .map_err(|e| format!("{e:#}"))?;
        Ok(ev.id)
    }

    /// This computer's asks, every status.
    fn local_asks(ctx: &Ctx, skipped: &mut Vec<String>) -> Vec<foremain_core::ask::Ask> {
        asks::load_all(&ctx.asks(), &crate::sessions::lens_asks(ctx), skipped)
            .into_iter()
            .map(|l| l.ask)
            .collect()
    }

    /// The team directory this computer applied: `None` when there is
    /// none, an error naming the file when it is there but unusable.
    fn directory() -> Result<Option<foremain_core::team::TeamDirectory>, String> {
        let config = foremain_sys::paths::Paths::from_process()
            .config()
            .map_err(|e| format!("config directory: {e}"))?;
        asks_remote::directory(&config)
    }

    /// Every ask the asks screen shows, and what it could not read. Without
    /// a usable team directory file the bus's asks are not folded at all.
    fn asks_queue(&self, ctx: &Ctx) -> (Vec<Value>, Vec<String>) {
        let mut skipped = Vec::new();
        let local = Self::local_asks(ctx, &mut skipped);
        let remote = match Self::directory() {
            Ok(d) => asks_remote::fold_all(&ctx.env, d.as_ref(), &mut skipped),
            Err(e) => {
                skipped.push(format!(
                    "{e}; asks from other computers are not shown until it is fixed"
                ));
                std::collections::BTreeMap::new()
            }
        };
        let mut last = self
            .asks_skipped
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *last != skipped {
            for line in &skipped {
                eprintln!("foremain serve: asks: {line}");
            }
            last.clone_from(&skipped);
        }
        (asks_remote::queue(&local, &remote), skipped)
    }

    /// `None` when `id` names an ask this computer holds a file for (it is
    /// resolved here); otherwise the bus's ask of that id, from another
    /// computer.
    #[allow(clippy::type_complexity)] // used once, right here
    fn remote(
        id: &str,
    ) -> Result<
        Option<(
            Ctx,
            asks_remote::Remote,
            Option<foremain_core::team::TeamDirectory>,
        )>,
        String,
    > {
        let ctx = Self::ctx()?;
        if Self::local_asks(&ctx, &mut Vec::new())
            .iter()
            .any(|a| a.id == id || a.id.starts_with(id))
        {
            return Ok(None);
        }
        let d = Self::directory()?;
        let mut all = asks_remote::fold_all(&ctx.env, d.as_ref(), &mut Vec::new());
        match all.remove(id) {
            Some(r) => Ok(Some((ctx, r, d))),
            None => Err(format!(
                "no ask {id:?} here or on any bus of this computer\nfix: refresh the page; it may have been answered and pruned"
            )),
        }
    }

    fn with_ask(
        id: &str,
        f: impl FnOnce(&mut foremain_core::ask::Ask, i64) -> Result<(), String>,
    ) -> Result<String, String> {
        let ctx = Self::ctx()?;
        let mut skipped = Vec::new();
        let mut all = asks::load_all(&ctx.asks(), &crate::sessions::lens_asks(&ctx), &mut skipped);
        let l = asks::find(&mut all, id)?;
        f(&mut l.ask, ctx.now)?;
        asks::save(l, ctx.now)?;
        Ok(format!(
            "{}: {}",
            l.ask.id,
            l.ask.answer.as_deref().unwrap_or("")
        ))
    }
}

/// A failure as the phone is shown it: an error can name a path.
fn phone_error(e: &str) -> Value {
    json!({ "error": foremain_core::redact::text(e) })
}

/// The board as the status page gets it, redacted before its digest and its
/// HTML are made (design 14.3).
fn board_payload(b: &Board) -> Value {
    match foremain_core::redact::value(b) {
        Ok(b) => json!({
            "digest": foremain_core::effort_html::digest(&b),
            "html": foremain_core::effort_html::html(&b),
            "at": b.at,
        }),
        Err(e) => phone_error(&e),
    }
}

/// An answer as the ask box gets it, redacted before its HTML is made.
fn answer_payload(a: &Answer) -> Value {
    match foremain_core::redact::value(a) {
        Ok(a) => json!({ "html": foremain_core::effort_ask::html(&a) }),
        Err(e) => phone_error(&e),
    }
}

impl Backend for Local {
    fn efforts(&self) -> Value {
        let board = Self::ctx().and_then(|ctx| {
            let cfg = crate::status_efforts::load_config(&ctx)?;
            crate::status_efforts::read_linked(&ctx, &cfg, Some(&self.services(&ctx)))
        });
        board.map_or_else(|e| phone_error(&e), |b| board_payload(&b))
    }

    fn ask(&self, question: &str) -> Value {
        Self::ctx()
            .and_then(|ctx| crate::ask_cmd::ask(&ctx, question, &self.services(&ctx)))
            .map_or_else(|e| phone_error(&e), |a| answer_payload(&a))
    }

    fn state(&self) -> Value {
        let ctx = match Self::ctx() {
            Ok(c) => c,
            Err(e) => return json!({ "error": e }),
        };
        // This computer's sessions read directly, then every other
        // computer's from the summaries they publish on the bus (design
        // 11.1), as `foremain top` merges them.
        let mut sessions = collect::snapshot(&ctx);
        let bus = ctx.config.bus.clone().or_else(|| self.bus.clone());
        let mut computers = vec![ctx.machine.clone()];
        if let Some(b) = &bus {
            let published = crate::sessions::recover::published_rows(&ctx, b);
            computers.extend(
                crate::sessions::recover::add_published(&mut sessions, published)
                    .into_iter()
                    .map(|m| format!("{m} (via bus {b})")),
            );
        }
        foremain_core::session_view::list_order(&mut sessions);
        asks::prune(&ctx.asks(), ctx.now);
        // Every computer's asks, as the bus carries them; this computer's
        // own are shown from their files.
        let (open, asks_skipped) = self.asks_queue(&ctx);
        let ow = keeper::overwatch_state(&ctx);
        let coldstart = crate::tools::coldstart::pending_for(&self.cwd)
            .map_or_else(|| "none".to_owned(), |p| p.display().to_string());
        let mut v = json!({
            "sessions": sessions,
            "asks": open,
            "asks_skipped": asks_skipped,
            "bus": Self::bus_lines(&ctx, &self.cwd, self.bus.as_deref()),
            "status": {
                "computer": ctx.machine,
                "computers": computers.join(", "),
                "overwatch": if ow.enabled { format!("on ({})", ow.harness) } else { "off".to_owned() },
                "cold start pending": coldstart,
                "push": self.push.clone(),
            },
            "loops": { "built": false },
            "drive": {
                "briefs": crate::drive_cmd::briefs(&foremain_bus::env::Env::from_process()),
                "phones": crate::drive_cmd::phone_grants(&foremain_bus::env::Env::from_process()),
                "sessions": crate::drive_cmd::phone_sessions(&foremain_bus::env::Env::from_process()),
            },
        });
        // Everything the phone is shown, and every push made from it, is
        // free of credentials and personal data (design 14.3, 39.4).
        foremain_core::redact::json_strings(&mut v, &foremain_core::redact::text);
        v
    }

    fn answer(&self, id: &str, text: &str, by: &str) -> Result<String, String> {
        match Self::remote(id)? {
            None => Self::with_ask(id, |a, now| foremain_core::ask::answer(a, text, by, now)),
            Some((ctx, r, d)) => {
                asks_remote::resolve(&ctx.env, &self.cwd, &r, Kind::Answer, text, by, d.as_ref())
                    .map(|_| {
                        format!(
                            "{id}: answer posted to {} for {}",
                            r.bus, r.folded.ask.machine
                        )
                    })
            }
        }
    }

    fn dismiss(&self, id: &str, reason: &str, by: &str) -> Result<String, String> {
        match Self::remote(id)? {
            None => Self::with_ask(id, |a, now| foremain_core::ask::dismiss(a, reason, by, now)),
            Some((ctx, r, d)) => asks_remote::resolve(
                &ctx.env,
                &self.cwd,
                &r,
                Kind::Dismiss,
                reason,
                by,
                d.as_ref(),
            )
            .map(|_| {
                format!(
                    "{id}: dismissal posted to {} for {}",
                    r.bus, r.folded.ask.machine
                )
            }),
        }
    }

    fn post(&self, level: &str, msg: &str, to: Option<&str>, by: &str) -> Result<String, String> {
        self.post_as(level, "", msg, to, by)
    }

    fn notify(&self, url: &str, title: &str, body: &str, click: &str) -> Result<(), String> {
        // ntfy's JSON publishing: POST to the server root with the topic in
        // the body (https://docs.ntfy.sh/publish/#publish-as-json).
        use foremain_forge::http::{Http, Method, Request, Ureq};
        let (base, topic) = url
            .rsplit_once('/')
            .ok_or_else(|| format!("push: {url:?} has no topic"))?;
        let msg = serde_json::json!({
            "topic": topic,
            "title": title,
            "message": body,
            "click": click,
            "tags": ["bell"],
        });
        let r = Ureq::new()
            .send(&Request {
                method: Method::Post,
                url: format!("{base}/"),
                auth: None,
                body: Some(msg.to_string()),
            })
            .map_err(|e| format!("push: {e}"))?;
        if (200..300).contains(&r.status) {
            Ok(())
        } else {
            Err(format!("push: ntfy answered {}", r.status))
        }
    }

    fn drive_start(&self, device: &str, start: &DriveStart) -> Result<String, String> {
        let p = crate::drive_cmd::PhoneStart {
            brief: start.brief.clone(),
            repo: start.repo.clone(),
            harness: start.harness.clone(),
            account: start.account.clone(),
        };
        let env = foremain_bus::env::Env::from_process();
        crate::drive_cmd::phone_start(&env, &self.cwd, self.bus.as_deref(), device, &p)
    }

    fn drive_steer(
        &self,
        device: &str,
        session: &str,
        text: Option<&str>,
    ) -> Result<String, String> {
        let env = foremain_bus::env::Env::from_process();
        crate::drive_cmd::phone_steer(&env, &self.cwd, self.bus.as_deref(), device, session, text)
    }

    fn send_push(&self, req: &foremain_serve::webpush::PushRequest) -> Result<u16, String> {
        let agent = ureq::Agent::config_builder()
            .timeout_global(Some(std::time::Duration::from_secs(30)))
            .http_status_as_error(false)
            .tls_config(
                ureq::tls::TlsConfig::builder()
                    .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                    .build(),
            )
            .user_agent(concat!("foremain/", env!("CARGO_PKG_VERSION")))
            .build()
            .new_agent();
        let mut r = agent.post(&req.endpoint);
        for (k, v) in &req.headers {
            r = r.header(k, v);
        }
        let resp = r.send(&req.body[..]).map_err(|e| {
            format!(
                "push: {}: {e}",
                foremain_serve::webpush::audience(&req.endpoint).unwrap_or_default()
            )
        })?;
        Ok(resp.status().as_u16())
    }

    fn announce(&self, text: &str, by: &str) {
        if let Err(e) = self.post_as("info", "phone", text, None, by) {
            eprintln!("foremain serve: could not post to the bus: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every phone payload is redacted (design 14.3): the board and an
    /// answer carry bus posts, findings and links.
    #[test]
    fn the_page_and_an_answer_withhold_tokens_and_home_directory_names() {
        use foremain_core::effort_ask::{self, Sources};
        use foremain_core::effort_board::{self, Evidence, Post};
        use foremain_core::effort_links::{self, Index, Zombie};

        let token = format!("ghp_{}", "a1B2c3D4e5F6".repeat(3));
        let home = format!("/home/{}/work", "jdoe");
        let (rows, _) = effort_board::parse("PUMP\tpump-lane\topen\tReplace the pump\t\n");
        let ev = Evidence {
            posts: vec![Post {
                id: "m1".into(),
                bus: "b".into(),
                at: 90,
                track: "pump-lane".into(),
                session: String::new(),
                text: format!("PUMP uses {token} now"),
            }],
            ..Evidence::default()
        };
        let services = Services {
            zombies: vec![Zombie {
                kind: "empty-window".into(),
                subject: format!("{home}/w.lock"),
                machine: "m1".into(),
                source: "pump-lane".into(),
                evidence: vec![format!("runs bash in {home}")],
            }],
            unread: vec![format!("{home}/plant.yaml: gone")],
            ..Services::default()
        };
        let mut b = effort_board::board(&rows, Vec::new(), &[], &ev, 100);
        effort_links::attach(&mut b, &Index::new(&rows, &ev, &services.nodes), &services);
        let mut a = effort_ask::answer(
            &Sources {
                rows: &rows,
                focus: &[],
                ev: &ev,
                services: &services,
                now: 100,
            },
            "PUMP",
            &|t| format!("{t}"),
        );
        a.unread.clone_from(&services.unread);
        let raw = foremain_core::effort_html::html(&b) + &effort_ask::html(&a);
        assert_eq!(raw.matches(&token).count(), 2, "both hold it unredacted");
        for v in [
            board_payload(&b),
            answer_payload(&a),
            phone_error(&format!("{home}/efforts.tsv: gone")),
        ] {
            let t = v.to_string();
            assert!(!t.contains(&token) && !t.contains("jdoe"), "{t}");
            assert!(t.contains("~/work") || t.contains("~/efforts"), "{t}");
        }
        let v = board_payload(&b);
        assert!(v["html"].as_str().unwrap().contains("runs bash in ~/work"));
        assert_eq!(v["at"], 100);
    }

    #[test]
    fn serve_section_parses() {
        assert_eq!(parse_conf("sessions: {}\n").unwrap(), Conf::default());
        let c =
            parse_conf("serve:\n  listen: 127.0.0.1:9000\n  origin: https://host-a.example.com\n")
                .unwrap();
        assert_eq!(c.listen.as_deref(), Some("127.0.0.1:9000"));
        assert_eq!(c.origin.as_deref(), Some("https://host-a.example.com"));
        assert!(!c.tls);
        assert!(
            parse_conf("serve:\n  tls:\n    cert: /c\n    key: /k\n")
                .unwrap()
                .tls
        );
        assert!(parse_conf("serve: [").is_err());
    }

    #[test]
    fn push_section_turns_on_web_push_and_ntfy() {
        let c = parse_conf("serve:\n  push:\n    web: true\n").unwrap();
        assert!(c.web && c.ntfy.is_none() && !c.include_text);
        let c = parse_conf(
            "serve:\n  push:\n    web:\n      hosts: [push.example.com]\n    ntfy:\n      url: https://ntfy.example.com/t\nnotify:\n  include_text: true\n",
        )
        .unwrap();
        assert!(c.web && c.include_text);
        assert_eq!(c.web_hosts, vec!["push.example.com".to_owned()]);
        assert_eq!(c.ntfy.as_deref(), Some("https://ntfy.example.com/t"));
        assert!(!parse_conf("serve:\n  push:\n    web: false\n").unwrap().web);
        let t = tempfile::tempdir().unwrap();
        assert!(push_settings(&Conf::default(), t.path()).unwrap().is_none());
        let p = push_settings(&c, t.path()).unwrap().unwrap();
        assert!(p.web.is_some() && p.ntfy.is_some());
        assert!(t.path().join("vapid.json").is_file());
        assert!(push_text(&c).starts_with("Web Push"));
    }
}
