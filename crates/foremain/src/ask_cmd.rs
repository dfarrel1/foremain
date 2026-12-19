//! `foremain ask` (design 50.5): a question about the effort board, answered
//! from the board's own sources and the work graphs' last passes, each fact
//! with its source. The matching is `foremain_core::effort_ask`'s.

use std::path::Path;

use clap::{Arg, ArgMatches, Command};
use foremain_core::effort_ask::{self, Answer, GraphNode, Sources};
use foremain_core::effort_links::Services;
use foremain_core::session_view;

use crate::sessions::ctx::Ctx;
use crate::status_efforts;

/// A work graph's last pass older than this is named, not read (seconds).
const GRAPH_FRESH_SECS: i64 = 3600;

/// The `ask` command.
pub fn command() -> Command {
    Command::new("ask")
        .about("Ask about an effort, a pull request, a lane or a machine: the board's facts, each with its source (design 50.5)")
        .arg(
            Arg::new("question")
                .required(true)
                .num_args(1..)
                .help("An effort id, a focus name, `#n` or `owner/repo#n`, a lane, a machine, or words from an effort's title"),
        )
        .arg(crate::output::json_flag().help("The answer as JSON"))
}

/// A work graph node in the plain facts `effort_ask` reads.
pub fn node_of(
    program: &str,
    file: &str,
    n: &foremain_workgraph::reconcile::NodeStatus,
) -> GraphNode {
    GraphNode {
        program: program.to_owned(),
        file: file.to_owned(),
        id: n.id.clone(),
        title: n.title.clone(),
        owner: n.owner.clone(),
        outcome: n.outcome.word().to_owned(),
        pr: n.pr.as_ref().map(|p| p.pr.clone()),
        claim: n.claim.as_ref().map(|c| c.claim.stage.clone()),
        verified: n.claim.as_ref().and_then(|c| c.verified),
    }
}

/// Every node of every `dag.graphs` program's last pass, and the programs
/// that could not be read or whose last pass is over an hour old.
pub fn graph_nodes(ctx: &Ctx) -> (Vec<GraphNode>, Vec<String>) {
    let graphs = match crate::dag::load_config(ctx) {
        Ok(c) => c.graphs,
        Err(e) => return (Vec::new(), vec![e]),
    };
    let mut nodes = Vec::new();
    let mut unread = Vec::new();
    for g in &graphs {
        let program = match crate::dag::load_graph(Path::new(g)) {
            Ok(l) => l.graph.program,
            Err(e) => {
                unread.push(format!("{g}: {}", e.join("; ")));
                continue;
            }
        };
        let path = crate::dag::state_dir(&ctx.state, &program).join("status.json");
        let status = std::fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|t| {
                serde_json::from_str::<foremain_workgraph::reconcile::Status>(&t)
                    .map_err(|e| e.to_string())
            });
        match status {
            Ok(s) if ctx.now - s.at <= GRAPH_FRESH_SECS => {
                nodes.extend(s.nodes.iter().map(|n| node_of(&program, g, n)));
            }
            // No age: it would change the page on every read.
            Ok(_) => unread.push(format!(
                "work graph {program}: its last pass is over an hour old"
            )),
            Err(e) => unread.push(format!("work graph {program}: {}: {e}", path.display())),
        }
    }
    (nodes, unread)
}

/// Answer `question` from the configured sources.
pub fn ask(ctx: &Ctx, question: &str, services: &Services) -> Result<Answer, String> {
    let cfg = status_efforts::load_config(ctx)?;
    let g = status_efforts::gather(ctx, &cfg)?;
    let s = Sources {
        rows: &g.rows,
        focus: &cfg.focus,
        ev: &g.ev,
        services,
        now: ctx.now,
    };
    let mut a = effort_ask::answer(&s, question, &|t| {
        format!("{} ago", session_view::ago(ctx.now, t))
    });
    a.unread = g.problems;
    a.unread.extend(services.unread.iter().cloned());
    Ok(a)
}

/// Run `foremain ask`.
pub fn run(m: &ArgMatches, sys: &crate::repo::Ctx, io: &mut crate::repo::Io<'_>) -> u8 {
    let ctx = match Ctx::from_repo(sys) {
        Ok(c) => c,
        Err(e) => {
            crate::say!(io.err, "foremain ask: {e}");
            return 1;
        }
    };
    let ctx = &ctx;
    let question = m
        .get_many::<String>("question")
        .map_or_else(String::new, |v| v.cloned().collect::<Vec<_>>().join(" "));
    let a = match ask(ctx, &question, &crate::status_links::services(ctx)) {
        Ok(a) => a,
        Err(e) => {
            crate::say!(io.err, "foremain ask: {e}");
            return 1;
        }
    };
    if m.get_flag("json") {
        let doc = crate::output::stamped(foremain_core::schema::Output::EffortAsk, &a);
        crate::say!(io.out, "{doc}");
    } else {
        for l in effort_ask::lines(&a) {
            crate::say!(io.out, "{l}");
        }
    }
    0
}
