//! `foremain fun`: a card in a dotted frame, for any terminal (design 8.1,
//! 12; phase 7). It replaces today's `fun` script and keeps its files:
//! `${XDG_CONFIG_HOME}/fun/{off,weights.json,packs/}` and
//! `${XDG_STATE_HOME}/fun/{deal.json,last.json}`, so lens and this command
//! share one switch, one set of odds and one deal. The draw rules live in
//! `foremain_core::fun` and the card faces in `foremain_core::cards`.
//!
//! Packs come from `$FUN_PACKS` (colon-separated directories),
//! `${XDG_CONFIG_HOME}/fun/packs`, and the packs built into the binary
//! (`packs/*.json` in the repository). `mind` cards above `fun.max_tier` in
//! `${XDG_CONFIG_HOME}/foremain/config.yaml` (default `unusual`) are left out.

use std::collections::BTreeMap;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_core::cards::{self, CardState, Deal};
use foremain_core::fun::{self, Pack, PyRandom};
use foremain_core::js::{self, Json};
use foremain_git::Outcome;
use foremain_sys::paths::Base;

use crate::ascii_art;
use unicode_width::UnicodeWidthStr;

/// The packs built into the binary.
const BUILT_IN: &[(&str, &str)] = &[
    (
        "sample-minds.json",
        include_str!("../../../packs/sample-minds.json"),
    ),
    ("minds.json", include_str!("../../../packs/minds.json")),
];

/// How long `git rev-parse` may take for one flashcard.
const GIT_TIMEOUT: Duration = Duration::from_secs(5);

const DECK_HELP: &str = "Draw from this deck only (mind, custom or card)";

fn draw_args(c: Command) -> Command {
    c.arg(
        Arg::new("deck")
            .value_parser(["mind", "custom", "card"])
            .help(DECK_HELP),
    )
    .arg(
        Arg::new("at-most")
            .long("at-most")
            .value_name("WINDOW")
            .help("Draw only when fun is on and no card was shown within WINDOW (30m, 2h, 1d): for shell start-up"),
    )
    .arg(
        Arg::new("seed")
            .long("seed")
            .value_name("N")
            .value_parser(clap::value_parser!(u64))
            .help("Seed the draw, so the same state and seed give the same card"),
    )
}

/// The `fun` command tree.
pub fn command() -> Command {
    draw_args(
        Command::new("fun")
            .about("Draw a card; check flashcards against their source docs")
            .args_conflicts_with_subcommands(true),
    )
    .subcommand(draw_args(Command::new("deal").about("Draw one card, by the decks' odds")))
    .subcommand(Command::new("check").about(
        "Check every card's art (one column per character, strokes aligned, words clear of strokes) and each flashcard against the doc it was checked on; write the withheld list; exit 1 when any art fails",
    ))
    .subcommand(
        Command::new("weights")
            .about("Show or set the decks' odds (mind=4 custom=1 card=1)")
            .arg(Arg::new("odds").action(ArgAction::Append).value_name("DECK=N")),
    )
    .subcommand(Command::new("off").about("Turn cards off, here and in lens"))
    .subcommand(Command::new("on").about("Turn cards back on"))
    .subcommand(Command::new("stats").about("Deck sizes and how many cards are left before a repeat"))
}

/// Run `foremain fun`.
pub fn run(m: &ArgMatches, sys: &crate::repo::Ctx, io: &mut crate::repo::Io<'_>) -> u8 {
    let env = match Env::from_ctx(&sys.sys(), sys.user_config()) {
        Ok(e) => e,
        Err(msg) => {
            crate::say!(io.err, "foremain fun: {msg}");
            return if sys.user_config().broken().is_some() {
                1
            } else {
                2
            };
        }
    };
    let result = match m.subcommand() {
        Some(("deal", dm)) => deal(&env, dm, io),
        Some(("check", _)) => check(&env, io),
        Some(("weights", wm)) => weights_cmd(&env, wm, io),
        Some(("off", _)) => off(&env, io),
        Some(("on", _)) => on(&env, io),
        Some(("stats", _)) => stats(&env, io),
        _ => deal(&env, m, io),
    };
    match result {
        Ok(()) => 0,
        Err(Fail::Usage(msg)) => {
            crate::say!(io.err, "foremain fun: {msg}");
            2
        }
        Err(Fail::Io(msg)) => {
            crate::say!(io.err, "foremain fun: {msg}");
            1
        }
        Err(Fail::Found) => 1,
    }
}

enum Fail {
    /// A bad argument or setting: exit 2.
    Usage(String),
    /// A file could not be read or written: exit 1.
    Io(String),
    /// A check found cards that break a rule, already printed: exit 1.
    Found,
}

struct Env {
    conf: PathBuf,
    state: PathBuf,
    pack_dirs: Vec<PathBuf>,
    src: PathBuf,
    color: bool,
    max_tier: usize,
}

impl Env {
    fn from_ctx(
        ctx: &foremain_sys::ctx::Ctx,
        user: &crate::user_config::Loaded,
    ) -> Result<Env, String> {
        let paths = ctx.paths();
        let config = paths.base(Base::Config).map_err(|e| e.to_string())?;
        let state = paths.base(Base::State).map_err(|e| e.to_string())?;
        let conf = config.join("fun");
        let mut pack_dirs: Vec<PathBuf> = ctx
            .vars
            .raw("FUN_PACKS")
            .unwrap_or_default()
            .split(':')
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
            .collect();
        pack_dirs.push(conf.join("packs"));
        let src = match ctx.var("FUN_SRC") {
            Some(s) => PathBuf::from(s),
            None => paths
                .home()
                .ok_or("HOME is not an absolute path")?
                .join("src/github.com"),
        };
        let max_tier = max_tier(user)?;
        Ok(Env {
            state: state.join("fun"),
            pack_dirs: pack_dirs.into_iter().filter(|d| d.is_dir()).collect(),
            conf,
            src,
            color: std::io::stdout().is_terminal() && ctx.vars.raw("NO_COLOR").is_none(),
            max_tier,
        })
    }
}

/// `fun.max_tier` from `config.yaml`, as a rank in [`fun::TIERS`].
pub(crate) fn max_tier(l: &crate::user_config::Loaded) -> Result<usize, String> {
    let c = l.required()?;
    let tier = c
        .section("fun")
        .and_then(|f| f.get("max_tier"))
        .and_then(serde_norway::Value::as_str)
        .unwrap_or(fun::DEFAULT_MAX_TIER);
    fun::tier_rank(tier).ok_or_else(|| {
        format!(
            "{}: fun.max_tier {tier:?} is not a tier; use one of {}",
            l.path
                .as_deref()
                .map_or_else(|| "config.yaml".into(), Path::to_string_lossy),
            fun::TIERS.join(", ")
        )
    })
}

/// One card as read from a pack, with where it came from.
struct Entry {
    /// The pack file (or built-in pack name).
    pack: String,
    /// Its index in the pack's items.
    index: usize,
    deck: &'static str,
    item: Json,
}

/// Every card of every pack, in pack order, tiers not applied.
fn load_all(env: &Env, err: &mut dyn std::io::Write) -> Vec<Entry> {
    let mut out = Vec::new();
    let mut add = |err: &mut dyn std::io::Write, name: &str, text: &str| match serde_json::from_str::<
        Pack,
    >(text)
    {
        Ok(p) => {
            if let Some(deck) = p.deck() {
                out.extend(p.items.into_iter().enumerate().map(|(index, item)| Entry {
                    pack: name.to_owned(),
                    index,
                    deck,
                    item,
                }));
            }
        }
        Err(e) => crate::say!(err, "foremain fun: {name}: not a card pack ({e}); skipped"),
    };
    for (name, text) in BUILT_IN {
        add(err, name, text);
    }
    for dir in &env.pack_dirs {
        let rd = match std::fs::read_dir(dir) {
            Ok(rd) => rd,
            Err(e) => {
                crate::say!(err, "foremain fun: {}: {e}; skipped", dir.display());
                continue;
            }
        };
        let mut files: Vec<PathBuf> = rd
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .collect();
        files.sort();
        for f in files {
            match std::fs::read_to_string(&f) {
                Ok(t) => add(err, &f.display().to_string(), &t),
                Err(e) => crate::say!(err, "foremain fun: {}: {e}; skipped", f.display()),
            }
        }
    }
    out
}

/// A card's art as its lines, as written in the pack (an array of lines or
/// one newline-separated string), or `None` when it has none.
fn art_lines(item: &Json) -> Option<Vec<String>> {
    let lines: Vec<String> = match item.get("art") {
        Some(Json::Arr(xs)) => xs.iter().map(|l| js::string(Some(l))).collect(),
        Some(Json::Str(s)) => s.split('\n').map(str::to_owned).collect(),
        _ => return None,
    };
    (!lines.is_empty()).then_some(lines)
}

/// What names a card in `withheld.json` and in `fun check`'s output: a mind
/// card's `who: quote`, a custom card's `name`, a flashcard's `title`. lens
/// builds the same string.
fn card_name(deck: &str, item: &Json) -> String {
    match deck {
        "mind" => format!(
            "{}: {}",
            js::string_or(item.get("who"), ""),
            js::string_or(item.get("quote"), "")
        ),
        "custom" => js::string_or(item.get("name"), ""),
        _ => js::string_or(item.get("title"), ""),
    }
}

/// The art findings of a card; empty when it has no art or the art passes.
fn art_findings(item: &Json) -> Vec<ascii_art::Finding> {
    art_lines(item).map_or_else(Vec::new, |l| {
        ascii_art::check_art(&l, ascii_art::CARD_WIDTH)
    })
}

/// Each deck's cards, from every pack, in pack order: `mind` cards within
/// `fun.max_tier`, and no card whose art breaks a rule of `fun check`.
fn load(env: &Env, err: &mut dyn std::io::Write) -> BTreeMap<&'static str, Vec<Json>> {
    let mut decks: BTreeMap<&'static str, Vec<Json>> =
        fun::fun_decks().map(|d| (d, Vec::new())).collect();
    for e in load_all(env, err) {
        if e.deck == "mind" && !fun::within_tier(&e.item, env.max_tier) {
            continue;
        }
        if !art_findings(&e.item).is_empty() {
            continue;
        }
        decks.entry(e.deck).or_default().push(e.item);
    }
    decks
}

fn read_json(path: &Path) -> Result<Option<Json>, Fail> {
    match std::fs::read_to_string(path) {
        Ok(t) => Json::parse(&t)
            .map(Some)
            .ok_or_else(|| Fail::Io(format!("{}: not JSON", path.display()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Fail::Io(format!("{}: {e}", path.display()))),
    }
}

fn write_text(path: &Path, text: &str) -> Result<(), Fail> {
    let io = |e: std::io::Error| Fail::Io(format!("{}: {e}", path.display()));
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(io)?;
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text).map_err(io)?;
    std::fs::rename(&tmp, path).map_err(io)
}

/// The decks' odds: the defaults, then `weights.json`.
fn weights(env: &Env) -> Result<BTreeMap<String, f64>, Fail> {
    let mut w: BTreeMap<String, f64> = fun::fun_decks()
        .map(|d| (d.to_owned(), fun::default_weight(d)))
        .collect();
    if let Some(Json::Obj(es)) = read_json(&env.conf.join("weights.json"))? {
        for (k, v) in es {
            if let Json::Num(n) = v {
                w.insert(k, n);
            }
        }
    }
    Ok(w)
}

fn deals(env: &Env) -> Result<BTreeMap<String, Deal>, Fail> {
    let mut out = BTreeMap::new();
    if let Some(Json::Obj(es)) = read_json(&env.state.join("deal.json"))? {
        for (k, v) in es {
            if let Some(d) = Deal::from_json(Some(&v)) {
                out.insert(k, d);
            }
        }
    }
    Ok(out)
}

/// A flashcard's state against its doc at `origin/main`.
fn card_state(env: &Env, card: &Json) -> CardState {
    let Some((repo, source)) = cards::card_doc(card) else {
        return CardState::Unchecked;
    };
    let dir = env.src.join(&repo);
    if !dir.join(".git").exists() {
        return cards::card_state(card, false, None);
    }
    let spec = format!("origin/main:{source}");
    match foremain_git::git(["rev-parse", spec.as_str()], Some(&dir), GIT_TIMEOUT) {
        Outcome::Success(o) => cards::card_state(card, true, Some(o.stdout.trim())),
        Outcome::Failed(_) => cards::card_state(card, true, None),
        Outcome::NotFound | Outcome::TimedOut(_) | Outcome::Error(_) => CardState::NotHere,
    }
}

fn parse_window(s: &str) -> Result<u64, Fail> {
    let (num, unit) = s.split_at(s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len()));
    let scale = match unit {
        "" | "m" => 60,
        "s" => 1,
        "h" => 3600,
        "d" => 86_400,
        _ => 0,
    };
    match num.parse::<u64>() {
        Ok(n) if scale > 0 => Ok(n * scale),
        _ => Err(Fail::Usage(format!("bad window {s:?}; use e.g. 30m, 2h"))),
    }
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

fn fresh_seed() -> u64 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    #[allow(clippy::cast_possible_truncation)]
    let low = nanos as u64;
    low ^ (u64::from(std::process::id()) << 32)
}

fn deal(env: &Env, m: &ArgMatches, io: &mut crate::repo::Io<'_>) -> Result<(), Fail> {
    if let Some(w) = m.get_one::<String>("at-most") {
        let window = parse_window(w)?;
        if env.conf.join("off").exists() {
            return Ok(());
        }
        let last = read_json(&env.state.join("last.json"))?
            .and_then(|v| v.get("at").cloned())
            .map_or(0.0, |v| js::number(Some(&v)));
        #[allow(clippy::cast_precision_loss)]
        if now_secs() - last < window as f64 {
            return Ok(());
        }
    }
    let decks = load(env, io.err);
    let sizes: BTreeMap<String, usize> = decks
        .iter()
        .map(|(d, v)| ((*d).to_owned(), v.len()))
        .collect();
    let w = weights(env)?;
    let mut ds = deals(env)?;
    let only = m.get_one::<String>("deck").map(String::as_str);
    let mut rng = PyRandom::new(m.get_one::<u64>("seed").copied().unwrap_or_else(fresh_seed));
    let shown = |d: &str, i: usize| card_state(env, &decks[d][i]).shown();
    let drawn = fun::draw(&sizes, &w, only, &mut ds, &shown, &mut rng);
    if !ds.is_empty() {
        let all = Json::object(ds.iter().map(|(k, d)| (k.clone(), d.json())).collect());
        write_text(&env.state.join("deal.json"), &all.stringify())?;
    }
    let Some((deck, i)) = drawn else {
        if !sizes
            .iter()
            .any(|(d, n)| *n > 0 && only.is_none_or(|o| o == d))
        {
            crate::say!(
                io.err,
                "foremain fun: no cards found. Packs go in {} (see `foremain fun --help`).",
                env.conf.join("packs").display()
            );
        }
        return Ok(());
    };
    let Some(face) = cards::face(&deck, &decks[deck.as_str()][i]) else {
        return Ok(());
    };
    crate::say!(
        io.out,
        "{}",
        frame(
            &rows(&deck, &face),
            &js::string(face.get("caption")),
            env.color
        )
    );
    write_text(
        &env.state.join("last.json"),
        &Json::object(vec![("at".into(), Json::Num(now_secs()))]).stringify(),
    )
}

fn lines(v: Option<&Json>) -> Vec<String> {
    v.and_then(Json::as_array).map_or_else(Vec::new, |xs| {
        xs.iter().map(|l| js::string(Some(l))).collect()
    })
}

/// A face's rows as (text, ANSI style), laid out as today's `fun` lays them.
fn rows(deck: &str, face: &Json) -> Vec<(String, &'static str)> {
    let art: Vec<(String, &'static str)> = match face.get("art").and_then(Json::as_str) {
        Some(a) if !a.is_empty() => a.split('\n').map(|l| (l.to_owned(), "36")).collect(),
        _ => vec![],
    };
    let blank = || (String::new(), "");
    let text = lines(face.get("text")).into_iter().map(|l| (l, ""));
    let foot = lines(face.get("foot")).into_iter().map(|l| (l, "2;3"));
    let mut out = Vec::new();
    match deck {
        "mind" => {
            out.extend(art);
            out.push(blank());
        }
        "custom" => {
            out.push((js::string(face.get("title")), "1;33"));
            out.push((js::string(face.get("sub")), "2"));
            out.push(blank());
            out.extend(art);
            let stats = face.get("stats").and_then(Json::as_array).unwrap_or(&[]);
            if !stats.is_empty() {
                out.push(blank());
            }
            for s in stats {
                let pair = s.as_array().unwrap_or(&[]);
                let k = js::string(pair.first());
                let v = js::number(pair.get(1));
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let full = v.trunc() as usize;
                let bar = format!("{}{}", "▰".repeat(full), "▱".repeat(10 - full));
                out.push((format!("{k:<9} {bar} {}", js::number_to_string(v)), "35"));
            }
            out.push(blank());
        }
        _ => {
            out.push((js::string(face.get("title")), "1;34"));
            out.push(blank());
            out.extend(art);
            out.push(blank());
        }
    }
    out.extend(text);
    out.extend(foot);
    out
}

fn paint(color: bool, code: &str, s: &str) -> String {
    if color && !code.is_empty() && !s.is_empty() {
        format!("\x1b[{code}m{s}\x1b[0m")
    } else {
        s.to_owned()
    }
}

/// Rows in a dotted frame, the caption under it.
fn frame(rows: &[(String, &str)], caption: &str, color: bool) -> String {
    let inner = rows
        .iter()
        .map(|(t, _)| t.width())
        .max()
        .unwrap_or(0)
        .max(20);
    let edge = paint(color, "2", &format!("·{}·", "┈".repeat(inner + 2)));
    let mut out = vec![edge.clone()];
    for (t, code) in rows {
        out.push(format!(
            "{}{}{}{}",
            paint(color, "2", "┊ "),
            paint(color, code, t),
            " ".repeat(inner - t.width()),
            paint(color, "2", " ┊")
        ));
    }
    out.push(edge);
    out.push(paint(color, "2;3", &format!("  {caption}")));
    out.join("\n")
}

fn check(env: &Env, io: &mut crate::repo::Io<'_>) -> Result<(), Fail> {
    let decks = load(env, io.err);
    let mut tally: BTreeMap<&str, usize> = BTreeMap::new();
    let mut withheld = Vec::new();
    for c in &decks["card"] {
        let st = card_state(env, c);
        *tally.entry(st.name()).or_default() += 1;
        if matches!(st, CardState::Ok | CardState::Unchecked) {
            continue;
        }
        crate::say!(
            io.out,
            "{:<9} {}  ({} {})",
            st.name(),
            js::string_or(c.get("title"), "?"),
            js::string_or(c.get("repo"), ""),
            js::string_or(c.get("source"), "")
        );
        if !st.shown() {
            withheld.push(serde_json::json!({
                "repo": js::string(c.get("repo")),
                "source": js::string(c.get("source")),
                "blob": js::string(c.get("blob")),
                "state": st.name(),
            }));
        }
    }
    if tally.is_empty() {
        crate::say!(io.out, "no flashcards");
    } else {
        let parts: Vec<String> = tally.iter().map(|(k, v)| format!("{k}={v}")).collect();
        crate::say!(io.out, "{}", parts.join(" "));
    }
    let (art, pictures) = art_check(env, io);
    let failed = art.len();
    let doc = serde_json::json!({"schema_version": 1, "checked_at": now_secs(), "cards": withheld, "art": art});
    write_text(&env.state.join("withheld.json"), &doc.to_string())?;
    if failed == 0 {
        crate::say!(io.out, "art: {pictures} pictures, all pass");
        Ok(())
    } else {
        crate::say!(
            io.out,
            "art: FAILED, {failed} of {pictures} pictures break a rule; they are withheld until fixed"
        );
        Err(Fail::Found)
    }
}

/// Check every card's art; print each failing card and its findings; return
/// the withheld entries (deck, name, art) and how many cards have art.
fn art_check(env: &Env, io: &mut crate::repo::Io<'_>) -> (Vec<serde_json::Value>, usize) {
    let mut held = Vec::new();
    let mut pictures = 0;
    for e in load_all(env, io.err) {
        let Some(lines) = art_lines(&e.item) else {
            continue;
        };
        pictures += 1;
        let fs = ascii_art::check_art(&lines, ascii_art::CARD_WIDTH);
        if fs.is_empty() {
            continue;
        }
        let name = card_name(e.deck, &e.item);
        let short: String = name.chars().take(60).collect();
        crate::say!(
            io.out,
            "art FAILED  {}#{}  {} {short:?}",
            e.pack,
            e.index,
            e.deck
        );
        for f in &fs {
            crate::say!(io.out, "    {f}");
        }
        held.push(serde_json::json!({
            "deck": e.deck,
            "card": name,
            "art": lines.join("\n"),
            "findings": fs.iter().map(ToString::to_string).collect::<Vec<_>>(),
        }));
    }
    (held, pictures)
}

fn weights_cmd(env: &Env, m: &ArgMatches, io: &mut crate::repo::Io<'_>) -> Result<(), Fail> {
    let mut odds = weights(env)?;
    let given: Vec<&String> = m
        .get_many::<String>("odds")
        .map_or_else(Vec::new, Iterator::collect);
    for kv in &given {
        let (deck, n) = kv.split_once('=').unwrap_or((kv, ""));
        match (fun::fun_decks().find(|d| *d == deck), n.parse::<u32>()) {
            (Some(d), Ok(weight)) => {
                odds.insert(d.to_owned(), f64::from(weight));
            }
            _ => {
                return Err(Fail::Usage(format!(
                    "{kv:?}: give DECK=N, DECK one of mind, custom, card and N a whole number"
                )));
            }
        }
    }
    let shown: Vec<String> = fun::fun_decks()
        .map(|d| {
            format!(
                "{d}={}",
                js::number_to_string(odds.get(d).copied().unwrap_or(0.0))
            )
        })
        .collect();
    if !given.is_empty() {
        let o = Json::object(
            fun::fun_decks()
                .map(|d| (d.to_owned(), Json::Num(odds.get(d).copied().unwrap_or(0.0))))
                .collect(),
        );
        write_text(&env.conf.join("weights.json"), &o.stringify())?;
    }
    crate::say!(io.out, "{}", shown.join(" "));
    Ok(())
}

fn off(env: &Env, io: &mut crate::repo::Io<'_>) -> Result<(), Fail> {
    write_text(&env.conf.join("off"), "")?;
    crate::say!(
        io.out,
        "fun is off here and in lens. `foremain fun on` turns it back on."
    );
    Ok(())
}

fn on(env: &Env, io: &mut crate::repo::Io<'_>) -> Result<(), Fail> {
    let p = env.conf.join("off");
    match std::fs::remove_file(&p) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(Fail::Io(format!("{}: {e}", p.display()))),
    }
    crate::say!(io.out, "fun is on, here and in lens.");
    Ok(())
}

fn stats(env: &Env, io: &mut crate::repo::Io<'_>) -> Result<(), Fail> {
    let decks = load(env, io.err);
    let ds = deals(env)?;
    for d in fun::fun_decks() {
        let n = decks[d].len();
        let left = ds.get(d).map_or(0, |s| s.order.len());
        let left = if left == 0 { n } else { left };
        crate::say!(io.out, "{d:<6} {n:>5} cards, {left} before a repeat");
    }
    let mut from: Vec<String> = env
        .pack_dirs
        .iter()
        .map(|p| p.display().to_string())
        .collect();
    from.push("built in".into());
    crate::say!(io.out, "packs: {}", from.join(", "));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows() {
        assert!(matches!(parse_window("30m"), Ok(1800)));
        assert!(matches!(parse_window("45"), Ok(2700)));
        assert!(matches!(parse_window("2h"), Ok(7200)));
        assert!(matches!(parse_window("1w"), Err(Fail::Usage(_))));
        assert!(matches!(parse_window("m"), Err(Fail::Usage(_))));
    }

    #[test]
    fn the_built_in_packs_parse_and_hold_no_private_deck() {
        for (name, text) in BUILT_IN {
            let p: Pack = serde_json::from_str(text).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_eq!(p.deck(), Some("mind"), "{name}");
            assert!(!p.items.is_empty(), "{name}");
        }
    }

    #[test]
    fn every_built_in_card_s_art_passes_the_art_check() {
        for (name, text) in BUILT_IN {
            let p: Pack = serde_json::from_str(text).unwrap_or_else(|e| panic!("{name}: {e}"));
            for (i, item) in p.items.iter().enumerate() {
                let fs = art_findings(item);
                assert!(fs.is_empty(), "{name}#{i}: {fs:?}");
            }
        }
    }

    #[test]
    fn a_frame_pads_wide_characters_by_columns() {
        let rows = vec![("日本".to_owned(), ""), ("abc".to_owned(), "")];
        let f = frame(&rows, "cap", false);
        let ls: Vec<&str> = f.lines().collect();
        assert_eq!(ls[1].width(), ls[2].width());
        assert_eq!(ls[0].width(), ls[1].width());
        assert_eq!(ls[4], "  cap");
    }
}
