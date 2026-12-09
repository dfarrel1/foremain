//! `foremain forge pr automerge`: turn on the forge's auto-merge for one
//! pull request, so the merge queue merges it when its checks pass and no
//! session watches it to merge (design 25.5).
//!
//! With `--on-review` it first waits, with `foremain wait`'s poll loop, for
//! the pull request's one review round: a forge review `APPROVED` on the
//! head commit, or a bus message that names `#<n>` and carries the reviewer
//! skill's verdict line, `verdict: ready`. A review asking for changes on
//! the head commit, or a `verdict: not ready` posted after the wait began,
//! ends it with exit 1 and turns nothing on.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use clap::{Arg, ArgAction, ArgMatches, Command};
use foremain_forge::{Detected, Pr, PrState, Review, ReviewState};
use regex::Regex;

use crate::wait_cmd::{self, Backoff, End, Real, Seen, s};

/// The latest review verdict found on the bus for one pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BusVerdict {
    /// `verdict: ready`.
    pub ready: bool,
    /// Posted after the wait began. A `not ready` from before is a round
    /// the lane has since answered, so it does not end the wait.
    pub fresh: bool,
    /// Who posted it.
    pub who: String,
}

/// The verdict a bus message gives pull request `n`: it must name `#n` (not
/// `#n0`) and hold a `verdict: ready` or `verdict: not ready` line.
pub fn bus_verdict(msg: &str, n: u64) -> Option<bool> {
    let names = Regex::new(&format!(r"#{n}\b")).ok()?;
    if !names.is_match(msg) {
        return None;
    }
    let verdict = Regex::new(r"(?im)\bverdict:\s*(not ready|ready)\b").ok()?;
    let last = verdict.captures_iter(msg).last()?;
    Some(last[1].eq_ignore_ascii_case("ready"))
}

/// Where the review round of `pr` stands, from the forge's reviews and the
/// latest bus verdict.
pub fn review_seen(pr: &Pr, reviews: &[Review], bus: Option<&BusVerdict>) -> Seen {
    let n = pr.number;
    match pr.state {
        PrState::Merged => return Seen::Done(format!("pr #{n}: already merged")),
        PrState::Closed => return Seen::Bad(format!("pr #{n}: closed without merging")),
        PrState::Open => {}
    }
    // Each reviewer's latest review counts, and only on the head commit: a
    // push after it starts a new round.
    let head = pr.head_sha.as_deref();
    let mut latest: HashMap<&str, &Review> = HashMap::new();
    for r in reviews {
        if matches!(
            r.state,
            ReviewState::Approved | ReviewState::ChangesRequested
        ) {
            latest.insert(r.author.as_str(), r);
        }
    }
    let on_head = |r: &&Review| head.is_none_or(|h| r.commit.as_deref().is_none_or(|c| c == h));
    let mut current: Vec<&Review> = latest.into_values().filter(on_head).collect();
    current.sort_by(|a, b| a.author.cmp(&b.author));
    if let Some(r) = current
        .iter()
        .find(|r| r.state == ReviewState::ChangesRequested)
    {
        return Seen::Bad(format!("pr #{n}: changes requested by {}", r.author));
    }
    if let Some(v) = bus.filter(|v| !v.ready && v.fresh) {
        return Seen::Bad(format!("pr #{n}: verdict not ready from {}", v.who));
    }
    if let Some(r) = current.iter().find(|r| r.state == ReviewState::Approved) {
        return Seen::Done(format!("pr #{n}: approved by {}", r.author));
    }
    if let Some(v) = bus.filter(|v| v.ready) {
        return Seen::Done(format!("pr #{n}: verdict ready from {}", v.who));
    }
    Seen::Pending(format!("pr #{n}: no review verdict yet"))
}

/// `foremain forge pr automerge`.
pub fn command() -> Command {
    Command::new("automerge")
        .about("Turn on the forge's auto-merge, so the merge queue merges the pull request when its checks pass; with --on-review, first wait for its review round to pass")
        .arg(
            Arg::new("pr")
                .required(true)
                .value_name("PR|BRANCH")
                .help("A pull request number, or a branch with one open pull request"),
        )
        .arg(
            Arg::new("on-review")
                .long("on-review")
                .action(ArgAction::SetTrue)
                .help("First wait for an approving review on the head commit, or a bus message naming #<pr> with `verdict: ready`; changes requested, or `verdict: not ready`, exits 1 and turns nothing on"),
        )
        .arg(
            Arg::new("method")
                .long("method")
                .value_parser(["merge", "squash", "rebase"])
                .help("[default: the forge's, or the merge queue's]"),
        )
        .arg(
            Arg::new("timeout")
                .long("timeout")
                .value_name("DURATION")
                .default_value("24h")
                .help("With --on-review: how long to wait for the review round; exit 3 when it passes first"),
        )
        .arg(Arg::new("remote").long("remote").value_name("NAME").help("[default: the first remote]"))
        .arg(
            Arg::new("repo")
                .long("repo")
                .value_name("OWNER/NAME")
                .help("A GitHub repository, when the remote's host is not one the forge knows [default: GH_REPO]"),
        )
        .arg(
            Arg::new("bus")
                .long("bus")
                .value_name("NAME")
                .help("Bus name [default: FOREMAIN_BUS, then the repository's declaration]"),
        )
}

fn fail(err: &mut dyn std::io::Write, msg: &str) -> u8 {
    crate::say!(err, "foremain forge pr automerge: {msg}");
    2
}

/// Run `foremain forge pr automerge`.
pub fn run(m: &ArgMatches, sys: &crate::repo::Ctx, io: &mut crate::repo::Io<'_>) -> u8 {
    let d = match wait_cmd::detect_in(m, "forge pr automerge", sys, io.err) {
        Ok(d) => d,
        Err(c) => return c,
    };
    let pr = match crate::forge_cmd::find_pr(&d, s(m, "pr").unwrap_or_default()) {
        Ok(p) => p,
        Err(e) => return fail(io.err, &e.to_string()),
    };
    let mut why = String::new();
    if m.get_flag("on-review") {
        let Some(limit) = s(m, "timeout")
            .and_then(foremain_core::inchworm_gate::parse_duration)
            .map(Duration::from_secs)
        else {
            return fail(io.err, "--timeout takes a duration such as 90s, 25m or 2h");
        };
        let mut probe = review_probe(m, &d, pr.number);
        let every = Backoff {
            first: Duration::from_secs(20),
            cap: Duration::from_secs(120),
        };
        match wait_cmd::poll(&mut probe, every, limit, &mut Real(Instant::now())) {
            End::Done(l) if l.ends_with("already merged") => {
                crate::say!(io.out, "{l}");
                return 0;
            }
            End::Done(l) => why = format!(" ({})", l.split_once(": ").map_or(l.as_str(), |x| x.1)),
            End::Bad(l) => {
                crate::say!(io.out, "{l}; auto-merge not turned on");
                return 1;
            }
            End::TimedOut(l) => {
                let after = s(m, "timeout").unwrap_or_default();
                crate::say!(
                    io.out,
                    "timed out after {after}: {l}; auto-merge not turned on"
                );
                return 3;
            }
            End::Failed(e) => return fail(io.err, &e),
        }
    }
    match d.forge.pr_automerge(&pr, s(m, "method")) {
        Ok(()) => {
            crate::say!(io.out, "pr #{}: auto-merge on{why}", pr.number);
            0
        }
        Err(e) => fail(io.err, &e.to_string()),
    }
}

/// One poll of the review round: the pull request, its reviews, and the bus
/// messages since the last poll (from the start of each namespace on the
/// first, so a verdict posted before the wait counts).
fn review_probe<'a>(
    m: &ArgMatches,
    d: &'a Detected,
    n: u64,
) -> impl FnMut() -> Result<Seen, String> + 'a {
    let env = foremain_bus::Env::from_process();
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let bus = foremain_bus::ops::open(&env, &cwd, s(m, "bus"))
        .map(|o| o.bus)
        .ok();
    let began = wait_cmd::now_secs();
    let mut at: HashMap<String, u64> = HashMap::new();
    let mut verdict: Option<BusVerdict> = None;
    move || {
        if let Some(bus) = &bus {
            for ns in bus.namespaces().map_err(|e| format!("{e:#}"))? {
                let (recs, end) = bus
                    .read(&ns, at.get(&ns).copied().unwrap_or(0))
                    .map_err(|e| format!("{e:#}"))?;
                at.insert(ns, end);
                for r in recs {
                    let ev = r.event;
                    if let Some(ready) = bus_verdict(&ev.msg, n) {
                        let fresh = foremain_core::time::parse_utc_seconds(&ev.ts)
                            .is_some_and(|t| t >= began);
                        let who = if ev.agent.is_empty() {
                            ev.session_id.chars().take(8).collect()
                        } else {
                            ev.agent.clone()
                        };
                        verdict = Some(BusVerdict { ready, fresh, who });
                    }
                }
            }
        }
        let pr = match d.forge.pr_get(n) {
            Ok(p) => p,
            Err(e) => return wait_cmd::forge_error(&e),
        };
        let reviews = if pr.state == PrState::Open {
            match d.forge.reviews_list(&pr) {
                Ok(r) => r,
                Err(e) => return wait_cmd::forge_error(&e),
            }
        } else {
            Vec::new()
        };
        Ok(review_seen(&pr, &reviews, verdict.as_ref()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use foremain_forge::Source;

    fn pr(state: PrState, head: &str) -> Pr {
        Pr {
            number: 230,
            title: "t".into(),
            state,
            head: "track/x".into(),
            head_sha: Some(head.into()),
            base: "main".into(),
            url: None,
            author: None,
            mergeable: None,
            merge_commit: None,
        }
    }

    fn review(who: &str, state: ReviewState, commit: &str) -> Review {
        Review {
            author: who.into(),
            state,
            commit: Some(commit.into()),
            source: Source::Forge,
        }
    }

    fn bv(ready: bool, fresh: bool) -> BusVerdict {
        BusVerdict {
            ready,
            fresh,
            who: "reviewer-1".into(),
        }
    }

    #[test]
    fn a_bus_verdict_must_name_the_pr_and_the_last_verdict_line_wins() {
        assert_eq!(
            bus_verdict("review of #230: no findings\nverdict: ready", 230),
            Some(true)
        );
        assert_eq!(
            bus_verdict("#230 must: x.rs:3: wrong\nverdict: not ready", 230),
            Some(false)
        );
        assert_eq!(bus_verdict("#230 Verdict: Ready", 230), Some(true));
        assert_eq!(bus_verdict("#2301 verdict: ready", 230), None);
        assert_eq!(bus_verdict("#23 verdict: ready", 230), None);
        assert_eq!(bus_verdict("review of #230 started", 230), None);
        assert_eq!(
            bus_verdict(
                "#230 first verdict: not ready, then after the fix verdict: ready",
                230
            ),
            Some(true)
        );
    }

    #[test]
    fn an_approval_on_the_head_commit_passes_the_round() {
        let p = pr(PrState::Open, "abc");
        let r = [review("alice", ReviewState::Approved, "abc")];
        assert_eq!(
            review_seen(&p, &r, None),
            Seen::Done("pr #230: approved by alice".into())
        );
        // An approval of an older commit is an older round.
        let r = [review("alice", ReviewState::Approved, "old")];
        assert!(matches!(review_seen(&p, &r, None), Seen::Pending(_)));
    }

    #[test]
    fn changes_requested_on_the_head_ends_the_wait_unless_superseded() {
        let p = pr(PrState::Open, "abc");
        let r = [
            review("alice", ReviewState::Approved, "abc"),
            review("bob", ReviewState::ChangesRequested, "abc"),
        ];
        assert_eq!(
            review_seen(&p, &r, None),
            Seen::Bad("pr #230: changes requested by bob".into())
        );
        // Bob's later approval replaces his request.
        let r = [
            review("bob", ReviewState::ChangesRequested, "abc"),
            review("bob", ReviewState::Approved, "abc"),
        ];
        assert_eq!(
            review_seen(&p, &r, None),
            Seen::Done("pr #230: approved by bob".into())
        );
        // A request on an older commit was answered by the push.
        let r = [review("bob", ReviewState::ChangesRequested, "old")];
        assert!(matches!(review_seen(&p, &r, None), Seen::Pending(_)));
    }

    #[test]
    fn a_bus_verdict_passes_or_ends_the_round_and_an_old_not_ready_waits() {
        let p = pr(PrState::Open, "abc");
        assert_eq!(
            review_seen(&p, &[], Some(&bv(true, false))),
            Seen::Done("pr #230: verdict ready from reviewer-1".into())
        );
        assert_eq!(
            review_seen(&p, &[], Some(&bv(false, true))),
            Seen::Bad("pr #230: verdict not ready from reviewer-1".into())
        );
        assert!(matches!(
            review_seen(&p, &[], Some(&bv(false, false))),
            Seen::Pending(_)
        ));
        assert_eq!(
            review_seen(&p, &[], None),
            Seen::Pending("pr #230: no review verdict yet".into())
        );
    }

    #[test]
    fn a_merged_or_closed_pr_ends_the_wait() {
        assert_eq!(
            review_seen(&pr(PrState::Merged, "abc"), &[], None),
            Seen::Done("pr #230: already merged".into())
        );
        assert_eq!(
            review_seen(&pr(PrState::Closed, "abc"), &[], None),
            Seen::Bad("pr #230: closed without merging".into())
        );
    }
}
