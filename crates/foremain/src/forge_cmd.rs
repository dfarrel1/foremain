//! `foremain forge`: the repository's forge (design 21.3, 5.2).
//!
//! `status` says which forge answers for each remote, how it was chosen,
//! and which operations are full, degraded or unavailable. `pr create`,
//! `pr list`, `pr checks` and `pr reviews` are the thin operations tracks,
//! merge-train and close-out use. `note review` and `note check` write the
//! signed notes the plain-git floor reads in place of forge reviews and
//! required checks (design 21.4).
//!
//! [`detect_for`] is also how every other command reaches a forge, so no
//! command calls `gh` directly.

use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_core::marker::Effective;
use foremain_forge::plain::{NoteKind, PlainGit};
use foremain_forge::{
    CheckState, Created, Detected, ErrorKind, ForgeError, NewPr, Op, Pr, PrQuery, PrState,
    ReviewState, StateFilter, Support,
};
use foremain_git::Outcome;

use crate::tools::common::Repo;

const GIT_TIMEOUT: Duration = Duration::from_secs(30);

/// The forge for `remote` of the repository whose main worktree is `dir`.
pub fn detect_for(dir: &Path, remote: &str, config: &Effective) -> Result<Detected, ForgeError> {
    detect_with(dir, remote, config, None)
}

/// [`detect_for`] with `repo` (`owner/name`) overriding the marker's and the
/// remote's; a repo given this way with no declared kind means GitHub, as
/// `--repo` and `GH_REPO` always have.
pub fn detect_with(
    dir: &Path,
    remote: &str,
    config: &Effective,
    repo: Option<&str>,
) -> Result<Detected, ForgeError> {
    let url = match foremain_git::git(["remote", "get-url", remote], Some(dir), GIT_TIMEOUT) {
        Outcome::Success(o) => o.stdout.trim().to_owned(),
        _ => {
            return Err(ForgeError::new(
                ErrorKind::NotFound,
                format!("no remote named {remote}"),
                "a forge is found through a remote's URL",
                "git remote add origin <url>",
            ));
        }
    };
    let mut setting = config.forge.clone();
    if let Some(r) = repo {
        setting.repo = Some(r.to_owned());
        if setting.kind.is_none() {
            setting.kind = Some("github".to_owned());
        }
    }
    let ctx = foremain_forge::Context {
        dir: dir.to_path_buf(),
        remote: remote.to_owned(),
        remote_url: url,
        trunk: config.trunk.clone(),
        setting,
    };
    foremain_forge::detect(&ctx, &|k| std::env::var(k).ok())
}

/// An argument's value; `None` also when the command does not define it.
fn s<'a>(m: &'a ArgMatches, k: &str) -> Option<&'a str> {
    m.try_get_one::<String>(k)
        .ok()
        .flatten()
        .map(String::as_str)
}

fn json_flag() -> Arg {
    Arg::new("json")
        .long("json")
        .action(ArgAction::SetTrue)
        .help("Print the result as JSON")
}

fn remote_arg() -> Arg {
    Arg::new("remote")
        .long("remote")
        .value_name("REMOTE")
        .help("The remote whose forge to ask [default: origin, else the first remote]")
}

fn pr_arg() -> Arg {
    Arg::new("pr")
        .required(true)
        .value_name("PR|BRANCH")
        .help("A pull request number, or a branch (the plain-git floor takes a branch)")
}

/// The `foremain forge` command tree.
pub fn command() -> Command {
    Command::new("forge")
        .about("The repository's forge: status, pull requests, checks, reviews, signed notes")
        .subcommand_required(true)
        .subcommand(
            Command::new("status")
                .about("Which forge answers for each remote, and what is full, degraded or unavailable")
                .arg(remote_arg())
                .arg(json_flag()),
        )
        .subcommand(
            Command::new("pr")
                .about("Thin forge operations used by tracks, merge-train and close-out")
                .subcommand_required(true)
                .subcommand(
                    Command::new("create")
                        .about("Open a pull request from a pushed branch (plain git: post a review request on the bus)")
                        .arg(Arg::new("title").long("title").required(true).value_name("TEXT"))
                        .arg(Arg::new("body").long("body").value_name("TEXT").default_value(""))
                        .arg(Arg::new("head").long("head").value_name("BRANCH").help("[default: the current branch]"))
                        .arg(Arg::new("base").long("base").value_name("BRANCH").help("[default: the trunk]"))
                        .arg(remote_arg())
                        .arg(json_flag()),
                )
                .subcommand(
                    Command::new("list")
                        .about("List pull requests")
                        .arg(
                            Arg::new("state")
                                .long("state")
                                .value_parser(["open", "closed", "merged", "all"])
                                .default_value("open"),
                        )
                        .arg(Arg::new("head").long("head").value_name("BRANCH"))
                        .arg(Arg::new("mine").long("mine").action(ArgAction::SetTrue).help("Only your own"))
                        .arg(
                            Arg::new("limit")
                                .long("limit")
                                .value_parser(clap::value_parser!(u32))
                                .default_value("100"),
                        )
                        .arg(remote_arg())
                        .arg(json_flag()),
                )
                .subcommand(held_command())
                .subcommand(
                    Command::new("checks")
                        .about("Checks on a pull request's head, required ones marked; exit 1 unless every required check passed")
                        .arg(pr_arg())
                        .arg(remote_arg())
                        .arg(json_flag()),
                )
                .subcommand(
                    Command::new("reviews")
                        .about("Reviews of a pull request, with where each came from")
                        .arg(pr_arg())
                        .arg(remote_arg())
                        .arg(json_flag()),
                ),
        )
        .subcommand(
            Command::new("note")
                .about("Write a signed review or check note (the plain-git floor, design 21.4)")
                .subcommand_required(true)
                .subcommand(
                    Command::new("review")
                        .about("Sign a review of a commit into refs/notes/review")
                        .arg(Arg::new("commit").required(true).value_name("COMMIT"))
                        .arg(
                            Arg::new("state")
                                .long("state")
                                .required(true)
                                .value_parser(["approved", "changes-requested", "commented"]),
                        )
                        .arg(Arg::new("push").long("push").action(ArgAction::SetTrue).help("Push refs/notes/review to the remote"))
                        .arg(remote_arg()),
                )
                .subcommand(
                    Command::new("check")
                        .about("Sign a check result for a commit into refs/notes/checks")
                        .arg(Arg::new("commit").required(true).value_name("COMMIT"))
                        .arg(Arg::new("name").long("name").required(true).value_name("CHECK"))
                        .arg(
                            Arg::new("state")
                                .long("state")
                                .required(true)
                                .value_parser(["success", "failure", "pending", "error", "skipped"]),
                        )
                        .arg(Arg::new("push").long("push").action(ArgAction::SetTrue).help("Push refs/notes/checks to the remote"))
                        .arg(remote_arg()),
                ),
        )
}

fn fail(cmd: &str, e: &ForgeError) -> ExitCode {
    eprintln!("foremain forge {cmd}: {e}");
    ExitCode::from(2)
}

fn pick_remote(repo: &Repo, m: &ArgMatches) -> Result<String, ForgeError> {
    if let Some(r) = s(m, "remote") {
        return Ok(r.to_owned());
    }
    repo.remotes().into_iter().next().ok_or_else(|| {
        ForgeError::new(
            ErrorKind::NotFound,
            "no remote",
            "a forge is found through a remote",
            "git remote add origin <url>",
        )
    })
}

fn open(cmd: &str, m: &ArgMatches) -> Result<(Repo, String, Detected), ExitCode> {
    let repo = Repo::here(&format!("forge {cmd}"))?;
    let remote = pick_remote(&repo, m).map_err(|e| fail(cmd, &e))?;
    let d = detect_for(&repo.main, &remote, &repo.config).map_err(|e| fail(cmd, &e))?;
    Ok((repo, remote, d))
}

/// Run `foremain forge ...`.
pub fn run(m: &ArgMatches) -> ExitCode {
    match m.subcommand() {
        Some(("status", sm)) => status(sm),
        Some(("pr", pm)) => match pm.subcommand() {
            Some(("create", cm)) => pr_create(cm),
            Some(("list", lm)) => pr_list(lm),
            Some(("held", hm)) => pr_held(hm),
            Some(("checks", cm)) => pr_checks(cm),
            Some(("reviews", rm)) => pr_reviews(rm),
            _ => ExitCode::from(2),
        },
        Some(("note", nm)) => match nm.subcommand() {
            Some(("review", rm)) => note(rm, NoteKind::Review),
            Some(("check", cm)) => note(cm, NoteKind::Checks),
            _ => ExitCode::from(2),
        },
        _ => ExitCode::from(2),
    }
}

fn status(m: &ArgMatches) -> ExitCode {
    let repo = match Repo::here("forge status") {
        Ok(r) => r,
        Err(c) => return c,
    };
    let remotes = match s(m, "remote") {
        Some(r) => vec![r.to_owned()],
        None => repo.remotes(),
    };
    if remotes.is_empty() {
        return fail(
            "status",
            &ForgeError::new(
                ErrorKind::NotFound,
                "no remote",
                "a forge is found through a remote",
                "git remote add origin <url>",
            ),
        );
    }
    let mut rows = Vec::new();
    let mut text = String::new();
    for r in &remotes {
        match detect_for(&repo.main, r, &repo.config) {
            Ok(d) => {
                let reach = match d.forge.kind() {
                    foremain_forge::Kind::Git => None,
                    _ => Some(d.forge.identity_login()),
                };
                text.push_str(&format!(
                    "{r}: {} ({}), chosen by {}\n",
                    d.forge.kind(),
                    d.forge.target(),
                    serde_json::to_value(d.by)
                        .ok()
                        .and_then(|v| v.as_str().map(str::to_owned))
                        .unwrap_or_default()
                ));
                match &reach {
                    Some(Ok(login)) => text.push_str(&format!("  signed in as {login}\n")),
                    Some(Err(e)) => text.push_str(&format!(
                        "  API not usable: {}: {}\n  fix: {}\n",
                        e.what, e.why, e.fix
                    )),
                    None => {}
                }
                let mut ops = Vec::new();
                for op in Op::ALL {
                    let sup = d.forge.support(*op);
                    let line = match &sup {
                        Support::Full => "full".to_owned(),
                        Support::Degraded(how) => format!("degraded: {how}"),
                        Support::Unavailable(why) => format!("unavailable: {why}"),
                    };
                    text.push_str(&format!("  {:<16} {line}\n", op.as_str()));
                    ops.push(serde_json::json!({"op": op.as_str(), "support": sup}));
                }
                rows.push(serde_json::json!({
                    "remote": r,
                    "kind": d.forge.kind(),
                    "target": d.forge.target(),
                    "by": d.by,
                    "login": reach.as_ref().and_then(|x| x.as_ref().ok()),
                    "api_error": reach.as_ref().and_then(|x| x.as_ref().err()),
                    "operations": ops,
                }));
            }
            Err(e) => {
                text.push_str(&format!(
                    "{r}: no forge\n  {}\n  why: {}\n  fix: {}\n",
                    e.what, e.why, e.fix
                ));
                rows.push(serde_json::json!({"remote": r, "error": e}));
            }
        }
    }
    if m.get_flag("json") {
        println!(
            "{}",
            serde_json::to_string_pretty(&rows).unwrap_or_default()
        );
    } else {
        print!("{text}");
    }
    ExitCode::SUCCESS
}

fn current_branch(dir: &Path) -> Option<String> {
    match foremain_git::git(
        ["symbolic-ref", "--quiet", "--short", "HEAD"],
        Some(dir),
        GIT_TIMEOUT,
    ) {
        Outcome::Success(o) => Some(o.stdout.trim().to_owned()).filter(|b| !b.is_empty()),
        _ => None,
    }
}

fn pr_line(p: &Pr) -> String {
    let n = if p.number == 0 {
        "-".to_owned()
    } else {
        format!("#{}", p.number)
    };
    let state = match p.state {
        PrState::Open => "open",
        PrState::Closed => "closed",
        PrState::Merged => "merged",
    };
    format!(
        "{n}\t{state}\t{}\t{} -> {}\t{}",
        p.head_sha.as_deref().map_or("-", foremain_forge::short),
        p.head,
        p.base,
        p.title
    )
}

fn pr_create(m: &ArgMatches) -> ExitCode {
    let (repo, _remote, d) = match open("pr create", m) {
        Ok(x) => x,
        Err(c) => return c,
    };
    let cwd = std::env::current_dir().unwrap_or_else(|_| repo.top.clone());
    let Some(head) = s(m, "head")
        .map(str::to_owned)
        .or_else(|| current_branch(&cwd))
    else {
        return fail(
            "pr create",
            &ForgeError::new(
                ErrorKind::NotFound,
                "no head branch",
                "HEAD is detached and --head was not given",
                "foremain forge pr create --head <branch> --title <text>",
            ),
        );
    };
    let new = NewPr {
        head,
        base: s(m, "base").map_or_else(|| repo.trunk(), str::to_owned),
        title: s(m, "title").unwrap_or_default().to_owned(),
        body: s(m, "body").unwrap_or_default().to_owned(),
    };
    match d.forge.pr_create(&new) {
        Ok(Created::Pr(p)) => {
            if m.get_flag("json") {
                println!("{}", serde_json::to_string_pretty(&p).unwrap_or_default());
            } else {
                println!("{}", pr_line(&p));
                if let Some(u) = &p.url {
                    println!("{u}");
                }
            }
            ExitCode::SUCCESS
        }
        Ok(Created::ReviewRequest(rq)) => {
            let posted = post_review_request(&repo, &rq);
            if m.get_flag("json") {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "review_request": rq,
                        "bus_event": posted.as_ref().ok(),
                        "bus_error": posted.as_ref().err(),
                    }))
                    .unwrap_or_default()
                );
            } else {
                println!("{}", rq.message());
            }
            match posted {
                Ok(id) => {
                    eprintln!("posted to the bus as {id} (plain git has no pull requests)");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!(
                        "foremain forge pr create: the review request was not posted\n  why: {e}\n  fix: foremain bus post info \"{}\"",
                        rq.message()
                    );
                    ExitCode::from(1)
                }
            }
        }
        Err(e) => fail("pr create", &e),
    }
}

fn post_review_request(repo: &Repo, rq: &foremain_forge::ReviewRequest) -> Result<String, String> {
    use foremain_bus::ops::{self, PostOpts};
    let env = foremain_bus::Env::from_process();
    let o = ops::open(&env, &repo.top, None).map_err(|e| format!("{e:#}"))?;
    let ev = ops::post(
        &o.bus,
        &o.identity,
        &PostOpts {
            level: "info".into(),
            topic: "review-request".into(),
            ns: String::new(),
            reference: String::new(),
            track: String::new(),
            msg: rq.message(),
            ..PostOpts::default()
        },
    )
    .map_err(|e| format!("{e:#}"))?;
    Ok(ev.id)
}

fn pr_list(m: &ArgMatches) -> ExitCode {
    let (_repo, _remote, d) = match open("pr list", m) {
        Ok(x) => x,
        Err(c) => return c,
    };
    let state = match s(m, "state") {
        Some("closed") => StateFilter::Closed,
        Some("merged") => StateFilter::Merged,
        Some("all") => StateFilter::All,
        _ => StateFilter::Open,
    };
    let mut q = PrQuery::new(state).limit(*m.get_one::<u32>("limit").unwrap_or(&100));
    if let Some(h) = s(m, "head") {
        q = q.head(h);
    }
    if m.get_flag("mine") {
        q = q.mine();
    }
    match d.forge.pr_list(&q) {
        Ok(prs) => {
            if m.get_flag("json") {
                println!("{}", serde_json::to_string_pretty(&prs).unwrap_or_default());
            } else {
                for p in &prs {
                    println!("{}", pr_line(p));
                }
                if prs.is_empty() {
                    eprintln!("(none)");
                }
            }
            ExitCode::SUCCESS
        }
        Err(e) => fail("pr list", &e),
    }
}

/// `forge pr held`.
fn held_command() -> Command {
    Command::new("held")
        .about("Open pull requests whose merge waits on a person, with their age; a hold of 24 hours or more is an ASK, listed first")
        .long_about(
            "A pull request is held when its body has a line `Held on: <what>` \
             (one per hold), or when a job on its head waits for a person to approve \
             its environment. Age counts from the pull request's opening, or from the \
             job's start. Exit 0 with or without holds.",
        )
        .arg(
            Arg::new("now")
                .long("now")
                .value_name("RFC3339")
                .help("Count ages from this time [default: now]"),
        )
        .arg(remote_arg())
        .arg(json_flag())
}

/// Open pull requests held on a person, asks first, then oldest first.
fn pr_held(m: &ArgMatches) -> ExitCode {
    let now = if let Some(t) = s(m, "now") {
        let Some(ts) = foremain_core::time::Timestamp::parse(t) else {
            eprintln!("pr held: --now {t} is not an RFC 3339 time");
            return ExitCode::from(2);
        };
        ts.unix
    } else {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
    };
    let (_repo, _remote, d) = match open("pr held", m) {
        Ok(x) => x,
        Err(c) => return c,
    };
    match d
        .forge
        .pr_list(&PrQuery::new(StateFilter::Open).limit(1000).holds())
    {
        Ok(prs) => {
            let rows = held_rows(&prs, now);
            if m.get_flag("json") {
                let out: Vec<_> = rows
                    .iter()
                    .map(|r| {
                        serde_json::json!({
                            "number": r.pr.number, "title": r.pr.title, "url": r.pr.url,
                            "kind": r.hold.kind, "what": r.hold.what, "since": r.hold.since,
                            "age_hours": r.age, "ask": r.ask,
                        })
                    })
                    .collect();
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "ask_after_hours": foremain_forge::ASK_AFTER_HOURS, "holds": out,
                    }))
                    .unwrap_or_default()
                );
            } else {
                print!("{}", held_text(&rows));
            }
            ExitCode::SUCCESS
        }
        Err(e) => fail("pr held", &e),
    }
}

/// One hold of one pull request, with its age at `now`.
struct HeldRow<'a> {
    pr: &'a Pr,
    hold: &'a foremain_forge::Hold,
    age: Option<i64>,
    ask: bool,
}

fn held_rows(prs: &[Pr], now: i64) -> Vec<HeldRow<'_>> {
    let mut rows: Vec<HeldRow<'_>> = prs
        .iter()
        .flat_map(|pr| {
            pr.holds.iter().map(move |hold| HeldRow {
                pr,
                hold,
                age: hold.age_hours(now),
                ask: hold.is_ask(now),
            })
        })
        .collect();
    rows.sort_by_key(|r| (!r.ask, std::cmp::Reverse(r.age.unwrap_or(-1)), r.pr.number));
    rows
}

fn held_text(rows: &[HeldRow<'_>]) -> String {
    let asks = rows.iter().filter(|r| r.ask).count();
    let mut out = format!(
        "HELD ON A PERSON  {} held · {asks} over {} h\n",
        rows.len(),
        foremain_forge::ASK_AFTER_HOURS
    );
    if rows.is_empty() {
        out.push_str("  none\n");
    }
    for r in rows {
        let age = r
            .age
            .map_or_else(|| "?".to_owned(), |h| format!("{}d{:02}h", h / 24, h % 24));
        let state = if r.ask { "ASK" } else { "HELD" };
        out.push_str(&format!(
            "  {state:<5} #{:<6} {age:>7}  {}\n",
            r.pr.number, r.hold.what
        ));
        if r.ask {
            out.push_str(&format!(
                "  {:<5} {:<7} {:>7}  ask whoever holds it: {}\n",
                "", "", "", r.hold.what
            ));
        }
    }
    out
}

/// A pull request by number, or the open one from a branch.
fn find_pr(d: &Detected, which: &str) -> Result<Pr, ForgeError> {
    if let Ok(n) = which.trim_start_matches('#').parse::<u64>()
        && d.forge.kind() != foremain_forge::Kind::Git
    {
        return d.forge.pr_get(n);
    }
    d.forge
        .pr_list(&PrQuery::new(StateFilter::Open).head(which).limit(1))?
        .into_iter()
        .next()
        .ok_or_else(|| {
            ForgeError::new(
                ErrorKind::NotFound,
                format!("no open pull request from {which}"),
                "a branch names the open pull request whose head it is",
                "foremain forge pr list",
            )
        })
}

fn pr_checks(m: &ArgMatches) -> ExitCode {
    let (_repo, _remote, d) = match open("pr checks", m) {
        Ok(x) => x,
        Err(c) => return c,
    };
    let pr = match find_pr(&d, s(m, "pr").unwrap_or_default()) {
        Ok(p) => p,
        Err(e) => return fail("pr checks", &e),
    };
    let Some(sha) = pr.head_sha.clone() else {
        return fail(
            "pr checks",
            &ForgeError::new(
                ErrorKind::Failed,
                "the forge reported no head commit",
                "checks are read per commit",
                "re-run; if it repeats, check the pull request on the forge",
            ),
        );
    };
    let base = (d.forge.support(Op::ProtectionGet) == Support::Full).then_some(pr.base.as_str());
    match d.forge.checks_list(&sha, base) {
        Ok(checks) => {
            let pass = foremain_forge::required_checks_pass(&checks);
            if m.get_flag("json") {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "commit": sha, "required_pass": pass, "checks": checks
                    }))
                    .unwrap_or_default()
                );
            } else {
                for c in &checks {
                    println!(
                        "{}\t{}\t{}\t{}",
                        c.state.as_str(),
                        if c.required { "required" } else { "optional" },
                        c.name,
                        serde_json::to_value(c.source)
                            .ok()
                            .and_then(|v| v.as_str().map(str::to_owned))
                            .unwrap_or_default()
                    );
                }
                println!(
                    "required checks on {}: {}",
                    foremain_forge::short(&sha),
                    if pass {
                        "PASS"
                    } else {
                        "NOT PASSED (missing, pending, failed or unverified)"
                    }
                );
            }
            if pass {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(e) => fail("pr checks", &e),
    }
}

fn pr_reviews(m: &ArgMatches) -> ExitCode {
    let (_repo, _remote, d) = match open("pr reviews", m) {
        Ok(x) => x,
        Err(c) => return c,
    };
    let pr = match find_pr(&d, s(m, "pr").unwrap_or_default()) {
        Ok(p) => p,
        Err(e) => return fail("pr reviews", &e),
    };
    match d.forge.reviews_list(&pr) {
        Ok(rs) => {
            if m.get_flag("json") {
                println!("{}", serde_json::to_string_pretty(&rs).unwrap_or_default());
            } else {
                for r in &rs {
                    println!(
                        "{}\t{}\t{}{}",
                        r.state.as_str(),
                        r.author,
                        serde_json::to_value(r.source)
                            .ok()
                            .and_then(|v| v.as_str().map(str::to_owned))
                            .unwrap_or_default(),
                        if r.source.trusted() {
                            ""
                        } else {
                            " (not counted)"
                        }
                    );
                }
                let approvals = rs
                    .iter()
                    .filter(|r| r.state == ReviewState::Approved && r.source.trusted())
                    .count();
                println!("counted approvals: {approvals}");
            }
            ExitCode::SUCCESS
        }
        Err(e) => fail("pr reviews", &e),
    }
}

fn note(m: &ArgMatches, kind: NoteKind) -> ExitCode {
    let cmd = match kind {
        NoteKind::Review => "note review",
        NoteKind::Checks => "note check",
    };
    let repo = match Repo::here(&format!("forge {cmd}")) {
        Ok(r) => r,
        Err(c) => return c,
    };
    let remote = match pick_remote(&repo, m) {
        Ok(r) => r,
        Err(e) => return fail(cmd, &e),
    };
    let state = s(m, "state").unwrap_or_default();
    // Validated by clap; parsed again so a note never carries a word the
    // reader would not understand.
    let known = match kind {
        NoteKind::Review => ReviewState::parse(state).is_some(),
        NoteKind::Checks => CheckState::parse(state).is_some(),
    };
    if !known {
        return ExitCode::from(2);
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let cwd = std::env::current_dir().unwrap_or_else(|_| repo.top.clone());
    let floor = PlainGit::new(&cwd, &remote, &repo.trunk());
    let rec = match floor.add_note(
        kind,
        s(m, "commit").unwrap_or_default(),
        s(m, "name").unwrap_or_default(),
        state,
        now,
    ) {
        Ok(r) => r,
        Err(e) => return fail(cmd, &e),
    };
    println!(
        "signed {} note on {} as {}: {}{}",
        match kind {
            NoteKind::Review => "review",
            NoteKind::Checks => "check",
        },
        foremain_forge::short(&rec.commit),
        rec.by,
        if rec.name.is_empty() {
            String::new()
        } else {
            format!("{} ", rec.name)
        },
        rec.state
    );
    if m.get_flag("push") {
        if let Err(e) = floor.push_notes(kind) {
            return fail(cmd, &e);
        }
        println!("pushed {} to {remote}", kind.local_ref());
    } else {
        println!(
            "not pushed; to share it: foremain forge {cmd} ... --push, or git push {remote} {0}:{0}",
            kind.local_ref()
        );
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;
    use foremain_forge::{Hold, HoldKind};

    fn pr(number: u64, holds: &[(&str, Option<&str>)]) -> Pr {
        Pr {
            number,
            title: format!("pull request {number}"),
            state: PrState::Open,
            head: "h".into(),
            head_sha: None,
            base: "main".into(),
            url: None,
            author: None,
            mergeable: None,
            merge_commit: None,
            created_at: None,
            holds: holds
                .iter()
                .map(|(what, since)| Hold {
                    kind: HoldKind::Body,
                    what: (*what).to_owned(),
                    since: since.map(str::to_owned),
                })
                .collect(),
        }
    }

    #[test]
    fn asks_come_first_then_the_oldest_hold() {
        let now = foremain_core::time::Timestamp::parse("2026-12-10T12:00:00Z")
            .unwrap()
            .unix;
        let prs = [
            pr(1, &[("a decision", Some("2026-12-10T06:00:00Z"))]),
            pr(2, &[("an older decision", Some("2026-12-01T00:00:00Z"))]),
            pr(3, &[("a decision with no start", None)]),
            pr(4, &[]),
            pr(
                5,
                &[("a slightly older decision", Some("2026-12-10T02:00:00Z"))],
            ),
        ];
        let rows = held_rows(&prs, now);
        let order: Vec<u64> = rows.iter().map(|r| r.pr.number).collect();
        assert_eq!(order, [2, 5, 1, 3]);
        let text = held_text(&rows);
        assert!(text.starts_with("HELD ON A PERSON  4 held · 1 over 24 h\n"));
        assert!(text.contains("ASK   #2"));
        assert!(text.contains("ask whoever holds it: an older decision"));
        assert!(text.contains("HELD  #3            ?  a decision with no start"));
    }

    #[test]
    fn no_holds_says_none() {
        assert_eq!(
            held_text(&[]),
            "HELD ON A PERSON  0 held · 0 over 24 h\n  none\n"
        );
    }
}
