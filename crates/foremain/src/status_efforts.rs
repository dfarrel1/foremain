//! `foremain status efforts` (design 50): the effort board, read live. The
//! efforts file, the focus order and the repositories come from `status` in
//! the user config; lanes from the sessions `top` shows; bus posts from the
//! configured bus; pull requests from GitHub through the work graph's cached,
//! budgeted reader. The decisions are `foremain_core::effort_board`'s.

use clap::{ArgMatches, Command};
use foremain_core::effort_board::{self, Board, EffortRow, Evidence, Focus, Lane, Post, Pr};
use foremain_core::session_view::{self, Row, View};
use serde::Deserialize;
use serde_json::Value;

use crate::dag::gh::{Cache, Gh, GhCli};
use crate::hook::state;
use crate::sessions::ctx::Ctx;

/// Pull requests read per repository.
const PRS_PER_REPO: u32 = 100;
/// How long a GitHub answer is fresh (seconds).
const GH_TTL_SECS: i64 = 120;
/// GitHub calls per read.
const GH_BUDGET: usize = 20;

/// `status` in `${XDG_CONFIG_HOME}/foremain/config.yaml`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// The efforts file (tab-separated: id, owner lane, `open|held|closed`,
    /// title, pattern).
    pub efforts: Option<String>,
    /// The focus efforts, in priority order.
    pub focus: Vec<Focus>,
    /// Repositories (`owner/name`) whose pull requests count.
    pub repos: Vec<String>,
    /// The bus whose posts count [default: `sessions.bus`].
    pub bus: Option<String>,
    /// The environment variable holding a GitHub read token [default:
    /// `gh`'s own login].
    pub token_env: Option<String>,
}

/// Read `status` from the user config; defaults when absent.
pub fn load_config(ctx: &Ctx) -> Result<Config, String> {
    ctx.user_config()
        .required()?
        .parse_section::<Config>("status")
        .map(Option::unwrap_or_default)
}

/// The `efforts` subcommand of `foremain status`.
pub fn command() -> Command {
    Command::new("efforts")
        .about("Every effort of the efforts file: status derived from sessions, bus posts and pull requests, last moved, stale past an hour (design 50)")
        .arg(crate::output::json_flag().help("The board as JSON"))
}

/// The lanes the session rows name: one per session that is not a job or a
/// relay, under its tab name, else its label.
pub fn lanes(rows: &[Row]) -> Vec<Lane> {
    rows.iter()
        .filter(|r| !session_view::is_job(r) && !session_view::is_relay(r))
        .filter(|r| session_view::group_of(r) != session_view::Group::Done)
        .map(|r| Lane {
            name: r.tab.clone().unwrap_or_else(|| r.label.clone()),
            machine: r.machine.clone(),
            session: r.session_id.clone(),
            state: state_word(r.state).to_owned(),
            waits_on: r.waits.first().map(|w| w.on.clone()),
            active: r.active,
        })
        .collect()
}

/// A session's state in the board's words (`effort_board::Lane::state`).
pub fn state_word(v: View) -> &'static str {
    match v {
        View::Busy => "busy",
        View::Idle => "idle",
        View::Ask => "needs you",
        View::Limit => "limit",
        View::Unknown => "unknown",
    }
}

/// One word for a pull request's checks from `statusCheckRollup`.
pub fn rollup_word(v: &Value) -> String {
    let Some(items) = v.get("statusCheckRollup").and_then(Value::as_array) else {
        return "no checks".into();
    };
    if items.is_empty() {
        return "no checks".into();
    }
    let mut pending = false;
    // A check that ran again is judged by its newest run, as in the work
    // graph's reader.
    for (_, c) in items
        .iter()
        .enumerate()
        .filter(|(i, _)| !crate::dag::gh::replaced(items, *i))
    {
        // A check run has status and conclusion; a status context has state.
        let word = c
            .get("conclusion")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .or_else(|| c.get("state").and_then(Value::as_str))
            .unwrap_or("")
            .to_ascii_uppercase();
        match word.as_str() {
            "FAILURE" | "ERROR" | "CANCELLED" | "TIMED_OUT" | "ACTION_REQUIRED"
            | "STARTUP_FAILURE" => return "fail".into(),
            "SUCCESS" | "SKIPPED" | "NEUTRAL" => {}
            _ => pending = true,
        }
    }
    if pending { "pending" } else { "pass" }.into()
}

/// A `gh pr list` entry as the board's pull request.
pub fn pr_of(repo: &str, v: &Value) -> Option<Pr> {
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
    Some(Pr {
        repo: repo.to_owned(),
        number: v.get("number")?.as_u64()?,
        title: s("title"),
        branch: s("headRefName"),
        state: s("state").to_ascii_lowercase(),
        checks: rollup_word(v),
        updated: v
            .get("updatedAt")
            .and_then(Value::as_str)
            .and_then(foremain_core::time::Timestamp::parse)
            .map_or(0, |t| t.unix),
        url: s("url"),
    })
}

/// What the board is built from: the efforts file's rows, the evidence, and
/// the sources that could not be read.
#[derive(Debug, Default)]
pub struct Gathered {
    /// The efforts file's rows.
    pub rows: Vec<EffortRow>,
    /// Sources that could not be read, and lines that could not be parsed.
    pub problems: Vec<String>,
    /// Lanes, bus posts and pull requests, uncut.
    pub ev: Evidence,
}

/// Read every source and build the board. Sources that cannot be read are
/// named in the board's problems; the rest still count.
pub fn read(ctx: &Ctx, cfg: &Config) -> Result<Board, String> {
    let g = gather(ctx, cfg)?;
    Ok(effort_board::board(
        &g.rows, g.problems, &cfg.focus, &g.ev, ctx.now,
    ))
}

/// Read every source the board reads.
pub fn gather(ctx: &Ctx, cfg: &Config) -> Result<Gathered, String> {
    let Some(path) = cfg.efforts.as_deref() else {
        return Err(
            "status.efforts is not set in the user config: name the efforts file (design 50)"
                .into(),
        );
    };
    let path = std::path::PathBuf::from(
        foremain_core::path::expand_tilde(path, ctx.home.to_str())
            .unwrap_or_else(|| path.to_owned()),
    );
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let (rows, mut problems) = effort_board::parse(&text);

    let mut ev = Evidence {
        lanes: lanes(&crate::status_cmd::rows(ctx)),
        repos: cfg.repos.clone(),
        ..Evidence::default()
    };
    if let Some(bus) = cfg.bus.as_deref().or(ctx.config.bus.as_deref()) {
        match crate::status_cmd::messages(ctx, bus) {
            Ok(msgs) => {
                ev.posts = msgs
                    .into_iter()
                    .map(|m| Post {
                        id: m.id,
                        bus: m.bus,
                        at: m.at,
                        track: m.track,
                        text: m.text,
                    })
                    .collect();
            }
            Err(e) => problems.push(format!("bus {bus} unread: {e}")),
        }
    }
    if !cfg.repos.is_empty() {
        let dir = ctx.state.join("status");
        let cache_path = dir.join("gh-cache.json");
        let mut cache = Cache::load(&cache_path);
        cache.prune(ctx.now);
        let token = cfg
            .token_env
            .as_deref()
            .and_then(|k| ctx.env.get(k))
            .filter(|t| !t.is_empty())
            .map(str::to_owned);
        let mut api = GhCli { token };
        {
            let mut gh = Gh::new(&mut api, &mut cache, ctx.now, GH_TTL_SECS, GH_BUDGET);
            for repo in &cfg.repos {
                // The open ones, then the newest of any state: `gh pr list`
                // orders by creation, so an old open one would drop out of a
                // single list. A full open list is named; older closed ones
                // are not needed.
                for state in ["open", "all"] {
                    match gh.pr_list(repo, state, PRS_PER_REPO) {
                        Ok(list) => {
                            if state == "open" && list.len() >= PRS_PER_REPO as usize {
                                problems.push(format!(
                                    "open pull requests of {repo}: only the newest {PRS_PER_REPO} read"
                                ));
                            }
                            for p in list.iter().filter_map(|v| pr_of(repo, v)) {
                                if !ev
                                    .prs
                                    .iter()
                                    .any(|q| q.repo == p.repo && q.number == p.number)
                                {
                                    ev.prs.push(p);
                                }
                            }
                        }
                        Err(e) => problems.push(format!("pull requests of {repo} unread: {e}")),
                    }
                }
            }
        }
        if std::fs::create_dir_all(&dir).is_ok()
            && let Ok(t) = serde_json::to_vec(&cache)
        {
            let _ = state::write_private(&cache_path, &t);
        }
    }
    Ok(Gathered { rows, problems, ev })
}

/// The board as text, ages from `now`.
pub fn text(b: &Board, now: i64) -> Vec<String> {
    effort_board::lines(b, |t| session_view::ago(now, t))
}

/// Run `foremain status efforts`.
pub fn run(m: &ArgMatches, ctx: &Ctx, io: &mut crate::repo::Io<'_>) -> u8 {
    let cfg = match load_config(ctx) {
        Ok(c) => c,
        Err(e) => {
            crate::say!(io.err, "foremain status efforts: {e}");
            return 1;
        }
    };
    let board = match read(ctx, &cfg) {
        Ok(b) => b,
        Err(e) => {
            crate::say!(io.err, "foremain status efforts: {e}");
            return 1;
        }
    };
    if m.get_flag("json") {
        let doc = crate::output::stamped(foremain_core::schema::Output::StatusEfforts, &board);
        crate::say!(io.out, "{doc}");
    } else {
        for l in text(&board, ctx.now) {
            crate::say!(io.out, "{l}");
        }
    }
    0
}

/// Whether the efforts file is configured (for `foremain status` at a
/// terminal, which shows the board first when it is).
pub fn configured(ctx: &Ctx) -> Option<Config> {
    load_config(ctx).ok().filter(|c| c.efforts.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_working_session_is_a_busy_lane() {
        // The board marks an open effort active when its owner lane is busy.
        assert_eq!(state_word(View::Busy), "busy");
        assert_eq!(state_word(View::Ask), "needs you");
    }

    #[test]
    fn rollup_reads_one_word() {
        let v = |j: &str| serde_json::from_str::<Value>(j).unwrap();
        assert_eq!(rollup_word(&v("{}")), "no checks");
        assert_eq!(rollup_word(&v(r#"{"statusCheckRollup":[]}"#)), "no checks");
        assert_eq!(
            rollup_word(&v(
                r#"{"statusCheckRollup":[{"name":"a","conclusion":"SUCCESS"},{"context":"b","state":"SUCCESS"},{"name":"c","conclusion":"SKIPPED"}]}"#
            )),
            "pass"
        );
        assert_eq!(
            rollup_word(&v(
                r#"{"statusCheckRollup":[{"name":"a","conclusion":"SUCCESS"},{"name":"b","status":"IN_PROGRESS","conclusion":""}]}"#
            )),
            "pending"
        );
        assert_eq!(
            rollup_word(&v(
                r#"{"statusCheckRollup":[{"name":"a","status":"IN_PROGRESS"},{"context":"b","state":"FAILURE"}]}"#
            )),
            "fail"
        );
        // A cancelled run that a newer run of the same check replaced is
        // not a failure; a newer failure is.
        assert_eq!(
            rollup_word(&v(
                r#"{"statusCheckRollup":[{"name":"ci","workflowName":"w","conclusion":"CANCELLED","startedAt":"2026-12-18T10:00:00Z"},{"name":"ci","workflowName":"w","conclusion":"SUCCESS","startedAt":"2026-12-18T10:05:00Z"}]}"#
            )),
            "pass"
        );
        assert_eq!(
            rollup_word(&v(
                r#"{"statusCheckRollup":[{"name":"ci","workflowName":"w","conclusion":"SUCCESS","startedAt":"2026-12-18T10:00:00Z"},{"name":"ci","workflowName":"w","conclusion":"FAILURE","startedAt":"2026-12-18T10:05:00Z"}]}"#
            )),
            "fail"
        );
    }

    #[test]
    fn a_listed_pull_request_reads_into_the_board_shape() {
        let v: Value = serde_json::from_str(
            r#"{"number":7,"title":"t","headRefName":"b","state":"MERGED","updatedAt":"2026-12-02T12:00:00Z","url":"u","statusCheckRollup":[]}"#,
        )
        .unwrap();
        let p = pr_of("o/r", &v).unwrap();
        assert_eq!(
            (p.number, p.state.as_str(), p.checks.as_str()),
            (7, "merged", "no checks")
        );
        assert!(p.updated > 0);
    }

    #[test]
    fn unknown_config_keys_are_refused() {
        let y: Result<Config, _> = serde_norway::from_str("efforts: x\nfocuss: []\n");
        assert!(y.is_err());
        let y: Config = serde_norway::from_str(
            "efforts: ~/e.tsv\nfocus:\n  - name: One\n    rows: [A, B]\nrepos: [o/r]\n",
        )
        .unwrap();
        assert_eq!(y.focus[0].rows, ["A", "B"]);
    }
}
