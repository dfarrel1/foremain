//! `foremain status`, and the keeper pass that posts it to the bus only
//! when it changes (design 25.5). Coordinators read the post, or run the
//! command once; no session runs status turns on a timer.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_core::session_view::{self, Row};
use foremain_core::status_board::{self, PrLine};
use foremain_forge::{Check, CheckState, Op, PrQuery, StateFilter, Support};

use crate::hook::state;
use crate::sessions::ctx::Ctx;

/// How often the keeper computes the status (seconds).
pub const KEEPER_EVERY_SECS: u64 = 180;

/// `foremain status`.
pub fn command() -> Command {
    Command::new("status")
        .about("Job runners' slots, jobs the inchworm check holds, stalled sessions and open pull requests' checks, one line each; the keeper posts it to the bus when a line changes")
        .arg(
            Arg::new("json")
                .long("json")
                .action(ArgAction::SetTrue)
                .help("The lines and the pull requests as JSON"),
        )
}

/// Where a pull request's checks stand, from the checks on its head.
pub fn checks_word(checks: &[Check]) -> &'static str {
    let required: Vec<&Check> = checks.iter().filter(|c| c.required).collect();
    let set: Vec<&Check> = if required.is_empty() {
        checks.iter().collect()
    } else {
        required
    };
    if set.is_empty() {
        "no checks"
    } else if set
        .iter()
        .any(|c| matches!(c.state, CheckState::Failure | CheckState::Error))
    {
        "fail"
    } else if set
        .iter()
        .any(|c| matches!(c.state, CheckState::Pending | CheckState::Missing))
    {
        "pending"
    } else {
        "pass"
    }
}

/// Every row `top` would show: this computer's and those of
/// `sessions.machines`, with waits on jobs settled.
fn rows(ctx: &Ctx) -> Vec<Row> {
    let mut rows = crate::sessions::top::local_rows(ctx, None);
    let config = &ctx.config;
    let now = ctx.now;
    let remote: Vec<Vec<Row>> = std::thread::scope(|sc| {
        let hs: Vec<_> = config
            .machines
            .iter()
            .map(|h| {
                sc.spawn(move || {
                    let mut good = None;
                    crate::sessions::remote::rows_of(config, h, &mut good)
                        .and_then(|t| crate::sessions::top::read_remote(h, &t, now))
                        .map_or_else(|_| Vec::new(), |d| d.rows)
                })
            })
            .collect();
        hs.into_iter().filter_map(|h| h.join().ok()).collect()
    });
    rows.extend(remote.into_iter().flatten());
    session_view::settle(&mut rows, ctx.now);
    rows
}

/// The open pull requests of each repository a session that is not done
/// works in (its `repo`, else the repository around its `cwd`), with their
/// checks. A repository whose forge cannot be asked gives one line saying
/// why; one with no remote, or a forge with no pull requests, gives none.
fn prs(rows: &[Row]) -> Vec<PrLine> {
    let mut seen = BTreeSet::new();
    let repos: Vec<crate::tools::common::Repo> = rows
        .iter()
        .filter(|r| !session_view::is_job(r) && !session_view::is_relay(r))
        .filter(|r| session_view::group_of(r) != session_view::Group::Done)
        .filter_map(|r| r.repo.as_deref().or(Some(r.cwd.as_str())))
        .filter(|p| Path::new(p).is_dir())
        .filter_map(|p| crate::tools::common::Repo::discover(Path::new(p)).ok())
        .filter(|r| seen.insert(r.main.clone()))
        .collect();
    let mut out = Vec::new();
    for repo in repos {
        let Some(remote) = repo.remotes().into_iter().next() else {
            continue;
        };
        let d = match crate::forge_cmd::detect_for(&repo.main, &remote, &repo.config) {
            Ok(d) => d,
            Err(e) => {
                out.push(PrLine {
                    repo: repo.main.display().to_string(),
                    number: 0,
                    title: String::new(),
                    checks: format!("forge unread ({})", format!("{:?}", e.kind).to_lowercase()),
                });
                continue;
            }
        };
        if d.forge.support(Op::PrList) != Support::Full {
            continue;
        }
        let name = d.forge.target();
        let protected = d.forge.support(Op::ProtectionGet) == Support::Full;
        match d.forge.pr_list(&PrQuery::new(StateFilter::Open).limit(50)) {
            Ok(list) => {
                for p in list {
                    let checks = match p.head_sha.as_deref() {
                        None => "no head commit".to_owned(),
                        Some(sha) => match d
                            .forge
                            .checks_list(sha, protected.then_some(p.base.as_str()))
                        {
                            Ok(c) => checks_word(&c).to_owned(),
                            Err(e) => format!(
                                "checks unread ({})",
                                format!("{:?}", e.kind).to_lowercase()
                            ),
                        },
                    };
                    out.push(PrLine {
                        repo: name.clone(),
                        number: p.number,
                        title: p.title,
                        checks,
                    });
                }
            }
            Err(e) => out.push(PrLine {
                repo: name,
                number: 0,
                title: String::new(),
                checks: format!(
                    "pull requests unread ({})",
                    format!("{:?}", e.kind).to_lowercase()
                ),
            }),
        }
    }
    out
}

/// Run `foremain status`.
pub fn run(m: &ArgMatches) -> ExitCode {
    let ctx = match Ctx::from_process() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("foremain status: {e}");
            return ExitCode::from(2);
        }
    };
    let rows = rows(&ctx);
    let prs = prs(&rows);
    let lines = status_board::lines(&rows, &prs);
    if m.get_flag("json") {
        let doc = serde_json::json!({ "lines": lines, "prs": prs });
        println!("{doc}");
    } else {
        for l in &lines {
            println!("{l}");
        }
    }
    ExitCode::SUCCESS
}

/// The keeper's pass: every [`KEEPER_EVERY_SECS`], compute the status and,
/// when a bus is configured and a line differs from the last post, post the
/// change (topic `status`). Returns a line for the keeper's log when it
/// posted or failed.
pub fn keeper_pass(ctx: &Ctx, last: &mut Option<Instant>) -> Option<String> {
    let bus = ctx.config.bus.clone()?;
    if last.is_some_and(|t| t.elapsed() < Duration::from_secs(KEEPER_EVERY_SECS)) {
        return None;
    }
    *last = Some(Instant::now());
    let rows = rows(ctx);
    let lines = status_board::lines(&rows, &prs(&rows));
    let path = ctx.keeper_dir().join("status.last");
    let before: Vec<String> = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    let msg = status_board::change(&before, &lines)?;
    let post = || -> Result<(), String> {
        let opened =
            foremain_bus::ops::open(&ctx.env, &ctx.home, Some(&bus)).map_err(|e| e.to_string())?;
        let o = foremain_bus::ops::PostOpts {
            level: "info".into(),
            topic: "status".into(),
            msg,
            force: true,
            ..Default::default()
        };
        foremain_bus::ops::post(&opened.bus, &opened.identity, &o).map_err(|e| e.to_string())?;
        let text = serde_json::to_vec(&lines).map_err(|e| e.to_string())?;
        state::write_private(&path, &text).map_err(|e| e.to_string())
    };
    Some(match post() {
        Ok(()) => format!("status: posted a change ({} lines)", lines.len()),
        Err(e) => format!("status: {e}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use foremain_forge::Source;

    fn check(state: CheckState, required: bool) -> Check {
        Check {
            name: "c".into(),
            state,
            required,
            source: Source::Forge,
        }
    }

    #[test]
    fn checks_read_as_one_word_from_the_required_ones_when_any() {
        assert_eq!(checks_word(&[]), "no checks");
        assert_eq!(checks_word(&[check(CheckState::Success, false)]), "pass");
        assert_eq!(
            checks_word(&[
                check(CheckState::Success, true),
                check(CheckState::Failure, false)
            ]),
            "pass"
        );
        assert_eq!(
            checks_word(&[
                check(CheckState::Success, true),
                check(CheckState::Missing, true)
            ]),
            "pending"
        );
        assert_eq!(
            checks_word(&[
                check(CheckState::Pending, false),
                check(CheckState::Error, false)
            ]),
            "fail"
        );
    }
}
