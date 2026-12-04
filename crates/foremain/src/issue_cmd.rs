//! `foremain issue take|release|list|check` (design 21.5): one clear way
//! for teammates and their agents to take an issue, so no two of them work
//! on the same one.
//!
//! On a forge the holder is the issue's one assignee: the person's forge
//! login, also when an agent takes it for them (the comment names the
//! session). Without a forge the holder is a claim file on the
//! `foremain/claims` branch of the remote. A take also posts a `claim`
//! event on the bus and starts a track tied to the issue; a release (or a
//! pull request that closes the issue) frees it. `check` is what
//! `track start --issue` and the agent hooks ask.

use std::path::PathBuf;

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_core::claim;
use foremain_core::issue_claim::{
    self, CHECK_POLICY, ClaimFile, Claimant, DEFAULT_STALE_AFTER, Decision, IssueRef, NS_POLICY,
    STALE_POLICY, Seen,
};
use foremain_forge::claims::{ClaimsBranch, Written};
use foremain_forge::{Forge, ForgeError, Issue, Kind};
use serde_json::json;

use crate::hook::issue::{Cached, write_cache};
use crate::repo::{Ctx, Io, Repo, git_out};
use crate::say;

const TOOL: &str = "foremain issue";

/// Verbs that are built.
pub const BUILT: &[&str] = &["take", "release", "list", "check"];

fn issue_arg() -> Arg {
    Arg::new("issue")
        .required(true)
        .value_name("ISSUE")
        .help("The issue: 42, #42 or its URL; without a forge, a claim name such as login-timeout")
}

fn remote_arg() -> Arg {
    Arg::new("remote").long("remote").value_name("REMOTE").help(
        "The remote whose forge or claims branch to use [default: origin, else the first remote]",
    )
}

fn json_arg() -> Arg {
    Arg::new("json")
        .long("json")
        .action(ArgAction::SetTrue)
        .help("Print the result as JSON")
}

/// The `issue` command tree.
pub fn command() -> Command {
    Command::new("issue")
        .about("Take, release, list and check issues, so teammates and their agents never work on the same one")
        .subcommand_required(true)
        .subcommand(
            Command::new("take")
                .about("Assign the issue to you (one holder), comment, post a claim on the bus, and start its track")
                .arg(issue_arg())
                .arg(Arg::new("eta").long("eta").value_name("WHEN").help("When you expect to be done [default: within the stale window]"))
                .arg(Arg::new("track").long("track").value_name("NAME").help("Track name [default: issue-<issue>]"))
                .arg(Arg::new("no-track").long("no-track").action(ArgAction::SetTrue).help("Take the issue; start no track"))
                .arg(Arg::new("no-check").long("no-check").action(ArgAction::SetTrue).help("Skip the track's baseline check"))
                .arg(remote_arg())
                .arg(json_arg()),
        )
        .subcommand(
            Command::new("release")
                .about("Unassign yourself with a note, so someone else can take the issue")
                .arg(issue_arg())
                .arg(Arg::new("note").long("note").value_name("TEXT").help("Why, for the issue and the bus"))
                .arg(remote_arg()),
        )
        .subcommand(
            Command::new("list")
                .about("Open issues with their holder and idle time; stale claims marked")
                .arg(Arg::new("free").long("free").action(ArgAction::SetTrue).help("Only issues nobody holds"))
                .arg(Arg::new("mine").long("mine").action(ArgAction::SetTrue).help("Only issues you hold"))
                .arg(remote_arg())
                .arg(json_arg()),
        )
        .subcommand(
            Command::new("check")
                .about("Exit 1 when someone else holds the issue, naming them; 0 when it is free, yours or closed")
                .arg(issue_arg())
                .arg(Arg::new("quiet").long("quiet").action(ArgAction::SetTrue).help("Print nothing; only the exit status and the kept answer"))
                .arg(remote_arg())
                .arg(json_arg()),
        )
}

/// Where holders are kept.
enum Backend {
    Forge(Box<dyn Forge>),
    Plain(ClaimsBranch),
}

/// An opened repository: its forge or claims branch and its settings.
struct Opened {
    repo: Repo,
    main: PathBuf,
    remote: String,
    backend: Backend,
    stale_after: i64,
}

/// Why a command stopped.
#[derive(Debug)]
enum Stop {
    /// Someone else holds it; the refusal is already printed (exit 1).
    Held,
    /// A refusal with its full text (exit 1).
    Refused(String),
    /// The forge, git or the repository failed (exit 1, like a refusal).
    Failed(String),
}

impl From<ForgeError> for Stop {
    fn from(e: ForgeError) -> Self {
        Stop::Failed(e.to_string())
    }
}

impl From<String> for Stop {
    fn from(e: String) -> Self {
        Stop::Failed(e)
    }
}

/// Run `foremain issue <verb>`; returns the exit code.
pub fn run(m: &ArgMatches, ctx: &Ctx, io: &mut Io<'_>) -> u8 {
    let Some((verb, vm)) = m.subcommand() else {
        return 2;
    };
    let result = match verb {
        "take" => take(vm, ctx, io),
        "release" => release(vm, ctx, io),
        "list" => list(vm, ctx, io),
        "check" => check(vm, ctx, io),
        _ => return 2,
    };
    match result {
        Ok(code) => code,
        Err(Stop::Held) => 1,
        Err(Stop::Refused(t) | Stop::Failed(t)) => {
            say!(io.err, "{TOOL} {verb}: {t}");
            1
        }
    }
}

fn s<'a>(m: &'a ArgMatches, k: &str) -> Option<&'a str> {
    m.try_get_one::<String>(k)
        .ok()
        .flatten()
        .map(String::as_str)
}

fn now(ctx: &Ctx) -> i64 {
    ctx.now.unix
}

/// The stale window from `policies.issue_stale_after`.
fn stale_after(repo: &Repo) -> Result<i64, String> {
    let v = repo
        .config
        .policies
        .get(STALE_POLICY)
        .map_or(DEFAULT_STALE_AFTER, String::as_str);
    foremain_core::track_rules::parse_duration(v)
        .filter(|s| *s > 0)
        .ok_or_else(|| {
            format!(
                "policies.{STALE_POLICY} {v:?} is not a positive duration\n  fix: write it like 48h or 72h in .foremain.yaml"
            )
        })
}

fn open(ctx: &Ctx, m: &ArgMatches) -> Result<Opened, Stop> {
    let repo = Repo::discover(ctx).map_err(|e| Stop::Failed(e.to_string()))?;
    let main = repo.main_root.clone().unwrap_or_else(|| repo.root.clone());
    let remote = if let Some(r) = s(m, "remote") {
        r.to_owned()
    } else {
        let mut rs: Vec<String> = git_out(&main, &["remote"])
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .filter(|r| !r.is_empty())
            .collect();
        rs.sort_by_key(|r| r != "origin");
        rs.into_iter().next().ok_or_else(|| {
            Stop::Failed(
                "no remote\n  why: issues are held on the remote's forge or on its claims branch, where teammates see them\n  fix: git remote add origin <url>".into(),
            )
        })?
    };
    let url = git_out(&main, &["remote", "get-url", &remote]).ok_or_else(|| {
        Stop::Failed(format!(
            "no remote named {remote}\n  fix: git remote -v lists the remotes; pass one with --remote"
        ))
    })?;
    let fctx = foremain_forge::Context {
        dir: main.clone(),
        remote: remote.clone(),
        remote_url: url,
        trunk: repo.config.trunk.clone(),
        setting: repo.config.forge.clone(),
    };
    let detected = foremain_forge::detect(&fctx, &|k| ctx.var(k))?;
    let backend = if detected.forge.kind() == Kind::Git {
        Backend::Plain(ClaimsBranch::new(&main, &remote))
    } else {
        Backend::Forge(detected.forge)
    };
    let stale_after = stale_after(&repo)?;
    Ok(Opened {
        repo,
        main,
        remote,
        backend,
        stale_after,
    })
}

/// Who is acting: the person, and the session when an agent acts for them.
fn claimant(ctx: &Ctx, o: &Opened) -> Result<Claimant, Stop> {
    let env =
        foremain_bus::env::Env::from_pairs(ctx.vars.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    let harness = foremain_bus::identity::provider(&env);
    let explicit = env.first(&foremain_bus::identity::SESSION_VARS).is_some();
    let session = if harness.is_empty() && !explicit {
        String::new()
    } else {
        foremain_bus::identity::session_id(&env)
    };
    let owner = crate::track_cmd::owner(ctx);
    let login = match &o.backend {
        Backend::Forge(f) => f.identity_login()?,
        Backend::Plain(_) => owner.clone(),
    };
    Ok(Claimant {
        login,
        owner,
        party: crate::track_cmd::party(ctx),
        harness,
        session,
    })
}

fn seen_of(i: &Issue) -> Seen {
    Seen {
        open: i.state == "open",
        holders: i.assignees.clone(),
        last_activity: i.updated_at.as_deref().and_then(issue_claim::parse_rfc3339),
    }
}

fn seen_of_claim(text: Option<&str>, key: &str) -> Result<(Seen, Option<ClaimFile>), String> {
    match text {
        None => Ok((
            Seen {
                open: true,
                ..Seen::default()
            },
            None,
        )),
        Some(t) => {
            let c = ClaimFile::parse(t).map_err(|e| {
                format!(
                    "the claim file {key}.yaml on {} does not read: {e}\n  fix: correct or remove it on that branch",
                    issue_claim::CLAIMS_BRANCH
                )
            })?;
            Ok((c.seen(), Some(c)))
        }
    }
}

fn number(issue: &IssueRef) -> Result<u64, Stop> {
    issue.number().ok_or_else(|| {
        Stop::Refused(format!(
            "{issue} is not an issue number\n  why: this repository's forge numbers its issues\n  fix: give the issue's number, as in foremain issue take 42"
        ))
    })
}

fn state_word(d: &Decision) -> &'static str {
    match d {
        Decision::Free => "free",
        Decision::Closed => "closed",
        Decision::Mine { .. } => "mine",
        Decision::Held { .. } => "held",
    }
}

/// Keep the answer for the agent hooks; a failure to keep it changes
/// nothing about the command's own answer.
fn remember(ctx: &Ctx, o: &Opened, issue: &IssueRef, d: &Decision, io: &mut Io<'_>) {
    let Some(state) = crate::hook::state::state_dir_in(|k| ctx.var(k)) else {
        return;
    };
    let holders = match d {
        Decision::Held { holders, .. } => holders.clone(),
        _ => Vec::new(),
    };
    let main = std::fs::canonicalize(&o.main).unwrap_or_else(|_| o.main.clone());
    let c = Cached {
        issue: issue.key(),
        state: state_word(d).into(),
        holders,
        mode: o
            .repo
            .config
            .policies
            .get(CHECK_POLICY)
            .cloned()
            .unwrap_or_default(),
        checked_at: now(ctx),
    };
    if let Err(e) = write_cache(&state, &main, &c) {
        say!(
            io.err,
            "note: could not keep the answer for the agent hooks: {e}"
        );
    }
}

/// Post one event on the bus, on `policies.issue_bus_ns` (the team space
/// in a team) or `internal`. The claim is already on the forge or the
/// claims branch, so a bus failure is reported, not fatal.
/// The `claim.v1` subject of an issue: `issue:<number>`, or
/// `issue:<name>` for a claim name without a forge.
fn subject(issue: &IssueRef) -> String {
    format!("issue:{}", issue.key())
}

/// Post one `claim.v1` event on the bus, on `policies.issue_bus_ns` (the
/// team space in a team) or `internal`. A claim the claim.v1 rules refuse
/// stays off the bus: today `issue:` takes only numbers, so a plain-git
/// claim name is held on the claims branch alone. The claim is already on
/// the forge or the claims branch, so a bus failure is reported, not fatal.
fn post(
    ctx: &Ctx,
    o: &Opened,
    level: &str,
    track: &str,
    to: Vec<String>,
    claim: &claim::Claim,
    io: &mut Io<'_>,
) {
    use foremain_bus::ops::{self, PostOpts};
    if let Some(why) = claim.problem() {
        say!(
            io.err,
            "note: not posted on the bus: {why}; teammates see the claim on the {} branch",
            issue_claim::CLAIMS_BRANCH
        );
        return;
    }
    let msg = claim::claim_event(claim);
    let env =
        foremain_bus::env::Env::from_pairs(ctx.vars.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    let ns = o
        .repo
        .config
        .policies
        .get(NS_POLICY)
        .cloned()
        .unwrap_or_default();
    let result = ops::open(&env, &o.repo.root, None).and_then(|opened| {
        ops::post(
            &opened.bus,
            &opened.identity,
            &PostOpts {
                level: level.into(),
                topic: claim::TOPIC.into(),
                shared_ok: !ns.is_empty(),
                ns: ns.clone(),
                track: track.into(),
                msg: msg.clone(),
                to,
                force: true,
                ..PostOpts::default()
            },
        )
    });
    if let Err(e) = result {
        say!(
            io.err,
            "note: the bus post did not go out ({e:#}); teammates see the claim on the forge or claims branch\n  fix: foremain bus post {level} '{msg}' --topic claim"
        );
    }
}

/// Who holds an issue someone was refused, and where a nudge goes.
struct Holding {
    holders: Vec<String>,
    idle: Option<i64>,
    stale: bool,
    /// The holder as the claim names them, for the nudge.
    holder: Option<claim::Holder>,
}

impl Holding {
    fn new(holders: Vec<String>, idle: Option<i64>, stale: bool) -> Self {
        Self {
            holders,
            idle,
            stale,
            holder: None,
        }
    }
}

/// Print the refusal; on a stale claim, first nudge its holder on the bus
/// for `me`, who asked.
fn held_stop(
    ctx: &Ctx,
    o: &Opened,
    issue: &IssueRef,
    action: &str,
    me: Option<&Claimant>,
    h: &Holding,
    io: &mut Io<'_>,
) -> Stop {
    let holders = h.holders.join(", ");
    if h.stale
        && let Some(me) = me
    {
        let mut c = claim::Claim::new(&subject(issue), claim::Action::Nudge);
        c.holder = Some(h.holder.clone().unwrap_or_else(|| claim::Holder {
            owner: holders.clone(),
            ..claim::Holder::default()
        }));
        c.idle_secs = h.idle.and_then(|i| u64::try_from(i).ok());
        c.reason = Some(format!(
            "idle past {}; {} wants to take it: release it with `foremain issue release {}`, or reply",
            issue_claim::age(o.stale_after),
            me.who(),
            issue.key()
        ));
        let to = h
            .holder
            .as_ref()
            .filter(|x| !x.party.is_empty())
            .map_or_else(Vec::new, |x| vec![format!("party:{}", x.party)]);
        post(ctx, o, "warn", "", to, &c, io);
    }
    say!(
        io.err,
        "{TOOL} {action}: {}",
        issue_claim::held_message(issue, action, &h.holders, h.idle, h.stale, o.stale_after)
    );
    Stop::Held
}

// --------------------------------------------------------------------- take

fn take(m: &ArgMatches, ctx: &Ctx, io: &mut Io<'_>) -> Result<u8, Stop> {
    let issue = IssueRef::parse(s(m, "issue").unwrap_or_default()).map_err(Stop::Refused)?;
    let o = open(ctx, m)?;
    let me = claimant(ctx, &o)?;
    let eta = s(m, "eta").map_or_else(
        || format!("within {}", issue_claim::age(o.stale_after)),
        str::to_owned,
    );
    let track = s(m, "track").map_or_else(|| issue.track_name(), str::to_owned);
    let t = now(ctx);
    let (title, already) = match &o.backend {
        Backend::Forge(f) => take_forge(ctx, &o, f.as_ref(), &issue, &me, &eta, io)?,
        Backend::Plain(cb) => take_plain(ctx, &o, cb, &issue, &me, &track, &eta, t, io)?,
    };
    remember(ctx, &o, &issue, &Decision::Mine { others: vec![] }, io);
    if !already {
        let mut c = claim::Claim::new(&subject(&issue), claim::Action::Take);
        c.title = (!title.is_empty()).then(|| title.clone());
        // claim.v1 carries an RFC 3339 eta; a free-form one stays in the
        // issue comment.
        c.eta = foremain_core::time::Timestamp::parse(&eta).map(|_| eta.clone());
        post(ctx, &o, "info", &track, Vec::new(), &c, io);
    }
    say!(
        io.err,
        "{} issue {issue}{}",
        if already { "you already hold" } else { "took" },
        if title.is_empty() {
            String::new()
        } else {
            format!(" ({title})")
        }
    );
    let mut worktree = None;
    if !m.get_flag("no-track") {
        let mut args = vec!["track", "start", track.as_str(), "--no-launch", "--issue"];
        let key = issue.key();
        args.push(&key);
        if m.get_flag("no-check") {
            args.push("--no-check");
        }
        let sm = crate::track_cmd::command()
            .try_get_matches_from(&args)
            .map_err(|e| Stop::Failed(e.to_string()))?;
        let (_, start_m) = sm
            .subcommand()
            .ok_or_else(|| Stop::Failed("track start did not parse".into()))?;
        let mut out = Vec::new();
        let code = {
            let mut sub = Io {
                out: &mut out,
                err: &mut *io.err,
            };
            crate::track_start::start(start_m, ctx, &mut sub)
        };
        if code != 0 {
            return Err(Stop::Failed(format!(
                "the issue is yours, but its track did not start (above)\n  fix: foremain track start {track} --issue {}",
                issue.key()
            )));
        }
        worktree = Some(String::from_utf8_lossy(&out).trim().to_owned());
    }
    if m.get_flag("json") {
        say!(
            io.out,
            "{}",
            json!({"issue": issue.key(), "title": title, "holder": me.login, "already": already, "track": (!m.get_flag("no-track")).then_some(&track), "worktree": worktree})
        );
    } else if let Some(w) = worktree {
        say!(io.out, "{w}");
    }
    Ok(0)
}

/// Take on a forge: (title, already held).
fn take_forge(
    ctx: &Ctx,
    o: &Opened,
    f: &dyn Forge,
    issue: &IssueRef,
    me: &Claimant,
    eta: &str,
    io: &mut Io<'_>,
) -> Result<(String, bool), Stop> {
    let n = number(issue)?;
    let i = f.issues_get(n)?;
    match issue_claim::decide(&seen_of(&i), &me.login, now(ctx), o.stale_after) {
        Decision::Closed => Err(Stop::Refused(format!(
            "issue {issue} is closed\n  why: a closed issue needs no more work\n  fix: reopen it on the forge if it does, or pick an open one with `foremain issue list --free`"
        ))),
        Decision::Held {
            holders,
            idle,
            stale,
        } => Err(held_stop(
            ctx,
            o,
            issue,
            "take",
            Some(me),
            &Holding::new(holders, idle, stale),
            io,
        )),
        Decision::Mine { others } => {
            if !others.is_empty() {
                say!(
                    io.err,
                    "note: issue {issue} is also assigned to {}; it should have one holder, so agree with them who keeps it",
                    others.join(", ")
                );
            }
            Ok((i.title, true))
        }
        Decision::Free => {
            f.issues_assign(n, &[&me.login])?;
            // Two takes at once: GitHub keeps both assignees and Forgejo the
            // last. The lowest login keeps the issue and every other taker
            // steps back, so exactly one holder remains.
            let after = f.issues_get(n)?;
            let mine = after
                .assignees
                .iter()
                .any(|a| a.eq_ignore_ascii_case(&me.login));
            let others: Vec<String> = after
                .assignees
                .iter()
                .filter(|a| !a.eq_ignore_ascii_case(&me.login))
                .cloned()
                .collect();
            let lowest = others
                .iter()
                .all(|a| me.login.to_ascii_lowercase() < a.to_ascii_lowercase());
            if !mine || (!others.is_empty() && !lowest) {
                if mine {
                    let keep: Vec<&str> = others.iter().map(String::as_str).collect();
                    f.issues_assign(n, &keep)?;
                }
                return Err(held_stop(
                    ctx,
                    o,
                    issue,
                    "take",
                    None,
                    &Holding::new(others, Some(0), false),
                    io,
                ));
            }
            if !others.is_empty() {
                f.issues_assign(n, &[&me.login])?;
            }
            f.issues_comment(n, &me.taking_comment(eta))?;
            Ok((i.title, false))
        }
    }
}

/// Take without a forge, through the claims branch: (title, already held).
#[allow(clippy::too_many_arguments)]
fn take_plain(
    ctx: &Ctx,
    o: &Opened,
    cb: &ClaimsBranch,
    issue: &IssueRef,
    me: &Claimant,
    track: &str,
    eta: &str,
    t: i64,
    io: &mut Io<'_>,
) -> Result<(String, bool), Stop> {
    let key = issue.key();
    let mut already = false;
    let mut held: Option<Holding> = None;
    let written = cb.update::<Stop>(&key, &format!("claim {key}: {}", me.who()), |cur| {
        let (seen, claim) = seen_of_claim(cur, &key)?;
        match issue_claim::decide(&seen, &me.login, t, o.stale_after) {
            Decision::Free | Decision::Closed => Ok(Some(Some(
                ClaimFile::new(&key, me, track, eta, t).to_yaml(),
            ))),
            Decision::Mine { .. } => {
                already = true;
                let mut c = claim.unwrap_or_else(|| ClaimFile::new(&key, me, track, eta, t));
                c.last_activity_at = foremain_core::time::utc_seconds(t);
                Ok(Some(Some(c.to_yaml())))
            }
            Decision::Held {
                holders,
                idle,
                stale,
            } => {
                held = Some(Holding {
                    holder: claim.map(|c| c.holder),
                    ..Holding::new(holders, idle, stale)
                });
                Ok(None)
            }
        }
    })?;
    if let Some(h) = held {
        return Err(held_stop(ctx, o, issue, "take", Some(me), &h, io));
    }
    if let Written::Pushed(c) = &written {
        say!(
            io.err,
            "claim {key} pushed to {} on {} ({})",
            issue_claim::CLAIMS_BRANCH,
            o.remote,
            foremain_forge::short(c)
        );
    }
    Ok((String::new(), already))
}

// ------------------------------------------------------------------ release

#[allow(clippy::many_single_char_names)]
fn release(m: &ArgMatches, ctx: &Ctx, io: &mut Io<'_>) -> Result<u8, Stop> {
    let issue = IssueRef::parse(s(m, "issue").unwrap_or_default()).map_err(Stop::Refused)?;
    let o = open(ctx, m)?;
    let me = claimant(ctx, &o)?;
    let note = s(m, "note").unwrap_or_default();
    let t = now(ctx);
    let not_yours = |holders: &[String]| {
        Stop::Refused(format!(
            "issue {issue} is held by {}, not by you ({})\n  why: only the holder releases a claim\n  fix: ask {} to run `foremain issue release {}`",
            holders.join(", "),
            me.login,
            holders.join(", "),
            issue.key()
        ))
    };
    let released = match &o.backend {
        Backend::Forge(f) => {
            let n = number(&issue)?;
            let i = f.issues_get(n)?;
            match issue_claim::decide(&seen_of(&i), &me.login, t, o.stale_after) {
                Decision::Held { holders, .. } => return Err(not_yours(&holders)),
                Decision::Free | Decision::Closed => false,
                Decision::Mine { others } => {
                    let keep: Vec<&str> = others.iter().map(String::as_str).collect();
                    f.issues_assign(n, &keep)?;
                    f.issues_comment(n, &me.release_comment(note))?;
                    true
                }
            }
        }
        Backend::Plain(cb) => {
            let key = issue.key();
            let mut refused = None;
            let w = cb.update(&key, &format!("release {key}: {}", me.who()), |cur| {
                let (seen, _) = seen_of_claim(cur, &key)?;
                match issue_claim::decide(&seen, &me.login, t, o.stale_after) {
                    Decision::Mine { .. } => Ok(Some(None)),
                    Decision::Held { holders, .. } => {
                        refused = Some(holders);
                        Ok(None)
                    }
                    Decision::Free | Decision::Closed => Ok::<_, Stop>(None),
                }
            })?;
            if let Some(h) = refused {
                return Err(not_yours(&h));
            }
            matches!(w, Written::Pushed(_))
        }
    };
    remember(ctx, &o, &issue, &Decision::Free, io);
    if released {
        let mut c = claim::Claim::new(&subject(&issue), claim::Action::Release);
        c.reason = (!note.trim().is_empty()).then(|| note.trim().to_owned());
        post(ctx, &o, "info", "", Vec::new(), &c, io);
        say!(io.err, "released issue {issue}");
    } else {
        say!(io.err, "issue {issue} was not held; nothing to release");
    }
    Ok(0)
}

// --------------------------------------------------------------------- list

#[allow(clippy::many_single_char_names)]
fn list(m: &ArgMatches, ctx: &Ctx, io: &mut Io<'_>) -> Result<u8, Stop> {
    let o = open(ctx, m)?;
    let me = claimant(ctx, &o)?;
    let t = now(ctx);
    let mut rows: Vec<(String, String, Decision)> = Vec::new();
    match &o.backend {
        Backend::Forge(f) => {
            for i in f.issues_list("open", 200)? {
                let d = issue_claim::decide(&seen_of(&i), &me.login, t, o.stale_after);
                rows.push((i.number.to_string(), i.title, d));
            }
        }
        Backend::Plain(cb) => {
            if let Some(tip) = cb.fetch()? {
                for (key, text) in cb.read_all(&tip)? {
                    let (seen, c) = seen_of_claim(Some(&text), &key)?;
                    let d = issue_claim::decide(&seen, &me.login, t, o.stale_after);
                    rows.push((key, c.map_or_default(|c| c.track), d));
                }
            }
        }
    }
    rows.retain(|(_, _, d)| {
        (!m.get_flag("free") || matches!(d, Decision::Free))
            && (!m.get_flag("mine") || matches!(d, Decision::Mine { .. }))
    });
    if m.get_flag("json") {
        let items: Vec<_> = rows
            .iter()
            .map(|(k, title, d)| {
                let (holders, idle, stale) = match d {
                    Decision::Held { holders, idle, stale } => (holders.clone(), *idle, *stale),
                    Decision::Mine { .. } => (vec![me.login.clone()], None, false),
                    _ => (Vec::new(), None, false),
                };
                json!({"issue": k, "title": title, "state": state_word(d), "holders": holders, "idle_secs": idle, "stale": stale})
            })
            .collect();
        say!(io.out, "{}", serde_json::Value::Array(items));
        return Ok(0);
    }
    for (k, title, d) in &rows {
        let holder = match d {
            Decision::Free => "free".to_owned(),
            Decision::Closed => "closed".to_owned(),
            Decision::Mine { .. } => format!("yours ({})", me.login),
            Decision::Held {
                holders,
                idle,
                stale,
            } => format!(
                "{}{}{}",
                holders.join(","),
                idle.map_or_else(String::new, |i| format!(", idle {}", issue_claim::age(i))),
                if *stale { ", STALE" } else { "" }
            ),
        };
        say!(io.out, "{k}\t{holder}\t{title}");
    }
    if rows.is_empty() {
        say!(io.err, "no issues match");
    }
    Ok(0)
}

// -------------------------------------------------------------------- check

/// What [`gate`] found.
pub(crate) enum Gate {
    /// Free, yours or closed: go ahead.
    Go,
    /// Someone else holds it; the refusal text.
    Held(String),
    /// The forge or claims branch could not be asked; why. The check fails
    /// open.
    Unknown(String),
}

/// Who holds `issue` for the person in `ctx`, kept for the hooks.
fn decide_now(ctx: &Ctx, o: &Opened, issue: &IssueRef) -> Result<Decision, Stop> {
    let me = claimant(ctx, o)?;
    let t = now(ctx);
    let d = match &o.backend {
        Backend::Forge(f) => {
            let i = f.issues_get(number(issue)?)?;
            issue_claim::decide(&seen_of(&i), &me.login, t, o.stale_after)
        }
        Backend::Plain(cb) => {
            let tip = cb.fetch()?;
            let text = cb.read(tip.as_deref(), &issue.key())?;
            let (seen, _) = seen_of_claim(text.as_deref(), &issue.key())?;
            issue_claim::decide(&seen, &me.login, t, o.stale_after)
        }
    };
    Ok(d)
}

/// The check `track start --issue` runs before it creates a worktree.
pub(crate) fn gate(ctx: &Ctx, issue: &IssueRef, action: &str, io: &mut Io<'_>) -> Gate {
    let m = command()
        .try_get_matches_from(["issue", "check", &issue.key()])
        .ok();
    let Some(cm) = m
        .as_ref()
        .and_then(|m| m.subcommand())
        .map(|(_, cm)| cm.clone())
    else {
        return Gate::Unknown("the check did not parse".into());
    };
    let o = match open(ctx, &cm) {
        Ok(o) => o,
        Err(Stop::Failed(e) | Stop::Refused(e)) => return Gate::Unknown(e),
        Err(Stop::Held) => return Gate::Unknown("unexpected".into()),
    };
    match decide_now(ctx, &o, issue) {
        Ok(d) => {
            remember(ctx, &o, issue, &d, io);
            match d {
                Decision::Held {
                    holders,
                    idle,
                    stale,
                } => Gate::Held(issue_claim::held_message(
                    issue,
                    action,
                    &holders,
                    idle,
                    stale,
                    o.stale_after,
                )),
                _ => Gate::Go,
            }
        }
        Err(Stop::Failed(e) | Stop::Refused(e)) => Gate::Unknown(e),
        Err(Stop::Held) => Gate::Unknown("unexpected".into()),
    }
}

fn check(m: &ArgMatches, ctx: &Ctx, io: &mut Io<'_>) -> Result<u8, Stop> {
    let issue = IssueRef::parse(s(m, "issue").unwrap_or_default()).map_err(Stop::Refused)?;
    let quiet = m.get_flag("quiet");
    let o = open(ctx, m)?;
    let d = match decide_now(ctx, &o, &issue) {
        Ok(d) => d,
        Err(Stop::Failed(e)) => {
            // A check that cannot reach the forge allows: refusing work
            // because the network is down would stop everyone.
            if !quiet {
                say!(
                    io.err,
                    "{TOOL} check: could not ask who holds issue {issue}; allowing\n  why: {e}"
                );
            }
            return Ok(0);
        }
        Err(e) => return Err(e),
    };
    remember(ctx, &o, &issue, &d, io);
    if m.get_flag("json") && !quiet {
        let holders = match &d {
            Decision::Held { holders, .. } => holders.clone(),
            _ => Vec::new(),
        };
        say!(
            io.out,
            "{}",
            json!({"issue": issue.key(), "state": state_word(&d), "holders": holders})
        );
    }
    match d {
        Decision::Held {
            holders,
            idle,
            stale,
        } => {
            if !quiet {
                say!(
                    io.err,
                    "{TOOL} check: {}",
                    issue_claim::held_message(
                        &issue,
                        "work on",
                        &holders,
                        idle,
                        stale,
                        o.stale_after
                    )
                );
            }
            Ok(1)
        }
        d => {
            if !quiet && !m.get_flag("json") {
                say!(
                    io.err,
                    "issue {issue} is {}",
                    match d {
                        Decision::Mine { .. } => "yours",
                        Decision::Closed => "closed",
                        _ => "free",
                    }
                );
            }
            Ok(0)
        }
    }
}
