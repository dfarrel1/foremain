//! `foremain ask` (design 50.5): answer a question about the effort board
//! from the same evidence the board reads, each fact with the source a person
//! can open. Deterministic: no model call, and no I/O; the CLI and the
//! server read the sources.
//!
//! A question is matched, in this order, against: pull requests (`#n`,
//! `owner/repo#n`, a pull request URL); effort ids, as whole words (exact
//! case, or any case when the id is three letters or more), and focus names;
//! lane names; machine names; else its words of four letters or more,
//! scored against effort titles and patterns, best three. The first kind
//! that matches answers; a question that matches nothing is answered with
//! the efforts not complete.

use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::effort_board::{self, Effort, EffortRow, Evidence, Focus, Intent, Pr, Status};
use crate::effort_links::{self, Index, Link, Services};

/// Pull requests shown per effort, newest first.
pub const PRS_SHOWN: usize = 3;
/// Bus posts shown per effort, newest first.
pub const POSTS_SHOWN: usize = 3;
/// Efforts a question answered by its words names.
pub const WORD_MATCHES: usize = 3;
/// A bus post's text is cut to this many characters.
const TEXT_MAX: usize = 160;
/// Words too common to say which effort a question is about.
const COMMON: &[&str] = &[
    "about", "after", "anything", "does", "doing", "effort", "efforts", "from", "going", "have",
    "status", "that", "their", "there", "this", "what", "when", "where", "which", "with",
];

/// A node of a work graph's last pass, as plain facts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphNode {
    /// The graph's program.
    pub program: String,
    /// The graph's file, as `dag.graphs` names it.
    pub file: String,
    /// Node id.
    pub id: String,
    /// Title.
    pub title: String,
    /// Its owner as the graph writes it (43.1): `lane:<name>`,
    /// `session:<id>`, or a bare name.
    pub owner: String,
    /// The outcome in words (`on track`, `diverged`, ...).
    pub outcome: String,
    /// Its pull request, `owner/repo#n`.
    pub pr: Option<String>,
    /// The stage last claimed for it.
    pub claim: Option<String>,
    /// Whether the artifacts bear the claim out; `None` when unchecked.
    pub verified: Option<bool>,
}

/// One fact and where it was read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fact {
    /// The fact.
    pub text: String,
    /// A pull request URL, `bus <id>`, `session <id>`, `graph <program>/<id>`
    /// or `efforts file line <n>`.
    pub source: String,
}

/// What the answer is about: an effort, a pull request, a lane or a machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Topic {
    /// `effort`, `pull request`, `lane` or `machine`.
    pub kind: String,
    /// Its name.
    pub name: String,
    /// What is known about it.
    pub facts: Vec<Fact>,
}

/// The answer to one question.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    /// The question as asked.
    pub question: String,
    /// What it matched: `pull request`, `effort`, `focus`, `lane`, `machine`,
    /// `words` or `nothing`.
    pub matched: String,
    /// The topics, in the order matched.
    pub topics: Vec<Topic>,
    /// When nothing matched: every effort not complete with its status, then
    /// how many are complete.
    pub efforts: Vec<String>,
    /// Sources that could not be read; the answer is from the rest.
    pub unread: Vec<String>,
}

/// What an answer reads.
#[derive(Debug)]
pub struct Sources<'a> {
    /// The efforts file's rows.
    pub rows: &'a [EffortRow],
    /// The focus efforts.
    pub focus: &'a [Focus],
    /// Lanes, bus posts and pull requests, uncut.
    pub ev: &'a Evidence,
    /// The work graph, the zombie hunter, hunger and placement.
    pub services: &'a Services,
    /// Now (Unix seconds).
    pub now: i64,
}

fn intent_word(i: Intent) -> &'static str {
    match i {
        Intent::Open => "open",
        Intent::Held => "held",
        Intent::Closed => "closed",
    }
}

fn cut(s: &str) -> String {
    let one_line = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.chars().count() <= TEXT_MAX {
        return one_line;
    }
    let mut out: String = one_line.chars().take(TEXT_MAX - 1).collect();
    out.push('…');
    out
}

fn pr_ref(p: &Pr) -> String {
    format!("{}#{}", p.repo, p.number)
}

fn pr_source(p: &Pr) -> String {
    if p.url.is_empty() {
        pr_ref(p)
    } else {
        p.url.clone()
    }
}

/// The pull requests a question names: `(repo, number)`, repo when given.
fn pr_refs(q: &str) -> Vec<(Option<String>, u64)> {
    let re = Regex::new(
        r"https?://github\.com/([\w.-]+/[\w.-]+)/pull/(\d+)|(?:\b([\w.-]+/[\w.-]+))?#(\d+)\b",
    )
    .expect("a fixed pattern compiles");
    re.captures_iter(q)
        .filter_map(|c| match (c.get(2), c.get(4)) {
            (Some(n), _) => Some((Some(c[1].to_owned()), n.as_str().parse().ok()?)),
            (None, Some(n)) => Some((
                c.get(3).map(|m| m.as_str().to_owned()),
                n.as_str().parse().ok()?,
            )),
            _ => None,
        })
        .collect()
}

fn tokens(q: &str) -> Vec<&str> {
    q.split(|c: char| !(c.is_alphanumeric() || c == '-' || c == '_' || c == '.'))
        .map(|t| t.trim_matches('.'))
        .filter(|t| !t.is_empty())
        .collect()
}

fn id_matches(id: &str, token: &str) -> bool {
    id == token || (id.chars().count() >= 3 && id.eq_ignore_ascii_case(token))
}

/// Whether a row names a pull request, by the board's own rule (50.2).
fn pr_in_effort(ev: &Evidence, r: &EffortRow, p: &Pr) -> bool {
    let m = effort_board::matcher(r);
    let one_repo = effort_board::repo_count(ev) == 1;
    effort_board::pr_named(&m, &effort_board::at_end(&m), p, one_repo)
}

fn node_fact(n: &GraphNode) -> Fact {
    let key = effort_links::node_key(n);
    Fact {
        text: format!("work graph {key} is {}", effort_links::node_says(n)),
        source: format!("graph {key}"),
    }
}

/// A link to one of the services as a fact, its source the command that
/// shows the item.
fn link_fact(l: &Link, ago: &dyn Fn(i64) -> String) -> Fact {
    let when = l.at.map_or_else(String::new, |t| format!(" {}", ago(t)));
    let why = if l.why.is_empty() {
        String::new()
    } else {
        format!(": {}", cut(&l.why))
    };
    Fact {
        text: format!("{} {}: {}{when}{why}", l.service, l.item, l.says),
        source: if l.service == effort_links::WORK_GRAPH {
            format!("graph {}", l.item)
        } else {
            l.open.clone()
        },
    }
}

fn pick(i: usize, picked: &mut Vec<usize>) {
    if !picked.contains(&i) {
        picked.push(i);
    }
}

fn effort_topic(e: &Effort, links: &[Link], ago: &dyn Fn(i64) -> String) -> Topic {
    let row = &e.row;
    let line = format!("efforts file line {}", row.line);
    let mut facts = vec![Fact {
        text: format!(
            "{} (the file says {}): {}",
            e.status.word(),
            intent_word(row.intent),
            row.title
        ),
        source: line.clone(),
    }];
    match &e.moved {
        Some(m) => {
            facts.push(Fact {
                text: format!("last moved {} by {}", ago(m.at), m.by),
                source: m.by.clone(),
            });
            if e.stale {
                facts.push(Fact {
                    text: "stale: nothing has moved it in the last hour".into(),
                    source: m.by.clone(),
                });
            }
        }
        None => facts.push(Fact {
            text: "no bus post or pull request has moved it".into(),
            source: line.clone(),
        }),
    }
    if e.lanes.is_empty() {
        facts.push(Fact {
            text: format!("owner lane {} has no live session", row.owner),
            source: line.clone(),
        });
    }
    for l in &e.lanes {
        let source = format!("session {}", l.session);
        facts.push(Fact {
            text: format!("owner lane {} is {} on {}", l.name, l.state, l.machine),
            source: source.clone(),
        });
        if let Some(w) = &l.waits_on {
            facts.push(Fact {
                text: format!("{} waits on {w}", l.name),
                source,
            });
        }
    }
    for p in e.prs.iter().take(PRS_SHOWN) {
        facts.push(Fact {
            text: format!(
                "{} {}, checks {}: {}",
                pr_ref(p),
                p.state,
                p.checks,
                p.title
            ),
            source: pr_source(p),
        });
    }
    for p in e
        .prs
        .iter()
        .filter(|p| p.state == "open" && (p.checks == "fail" || p.checks == "pending"))
    {
        facts.push(Fact {
            text: format!("waits on the checks of {} ({})", pr_ref(p), p.checks),
            source: pr_source(p),
        });
    }
    for p in e.posts.iter().take(POSTS_SHOWN) {
        let track = if p.track.is_empty() {
            String::new()
        } else {
            format!(" on {}", p.track)
        };
        facts.push(Fact {
            text: format!("{}{track}: {}", ago(p.at), cut(&p.text)),
            source: format!("bus {}", p.id),
        });
    }
    facts.extend(links.iter().map(|l| link_fact(l, ago)));
    Topic {
        kind: "effort".into(),
        name: row.id.clone(),
        facts,
    }
}

fn by_prs(
    s: &Sources<'_>,
    question: &str,
    ago: &dyn Fn(i64) -> String,
    picked: &mut Vec<usize>,
) -> Vec<Topic> {
    let mut topics = Vec::new();
    for (repo, n) in pr_refs(question) {
        let found: Vec<&Pr> =
            s.ev.prs
                .iter()
                .filter(|p| {
                    p.number == n
                        && repo
                            .as_ref()
                            .is_none_or(|r| r.eq_ignore_ascii_case(&p.repo))
                })
                .collect();
        let mut facts = Vec::new();
        if found.is_empty() {
            facts.push(Fact {
                text: "not among the pull requests read (status.repos)".into(),
                source: "forge".into(),
            });
        }
        for p in &found {
            facts.push(Fact {
                text: format!(
                    "{} {}, checks {}, updated {}: {}",
                    pr_ref(p),
                    p.state,
                    p.checks,
                    ago(p.updated),
                    p.title
                ),
                source: pr_source(p),
            });
            for (i, r) in s.rows.iter().enumerate() {
                if pr_in_effort(s.ev, r, p) {
                    facts.push(Fact {
                        text: format!("part of effort {}", r.id),
                        source: format!("efforts file line {}", r.line),
                    });
                    pick(i, picked);
                }
            }
            let reference = pr_ref(p);
            facts.extend(
                s.services
                    .nodes
                    .iter()
                    .filter(|x| x.pr.as_deref() == Some(reference.as_str()))
                    .map(node_fact),
            );
        }
        topics.push(Topic {
            kind: "pull request".into(),
            name: repo.map_or_else(|| format!("#{n}"), |r| format!("{r}#{n}")),
            facts,
        });
    }
    topics
}

/// Effort ids, then focus names; what matched.
fn by_ids(s: &Sources<'_>, question: &str, toks: &[&str], picked: &mut Vec<usize>) -> &'static str {
    let mut matched = "nothing";
    for (i, r) in s.rows.iter().enumerate() {
        if toks.iter().any(|t| id_matches(&r.id, t)) {
            pick(i, picked);
            matched = "effort";
        }
    }
    let q = question.to_lowercase();
    for f in s.focus {
        if !f.name.is_empty() && q.contains(&f.name.to_lowercase()) {
            for id in &f.rows {
                if let Some(i) = s.rows.iter().position(|r| &r.id == id) {
                    pick(i, picked);
                }
            }
            if matched == "nothing" {
                matched = "focus";
            }
        }
    }
    matched
}

/// Lanes the question names: the live ones, and owners with no session.
fn by_lanes(
    s: &Sources<'_>,
    toks: &[&str],
    efforts: &[Effort],
    ago: &dyn Fn(i64) -> String,
) -> Vec<Topic> {
    let mut names: Vec<String> = Vec::new();
    for t in toks {
        let live = s.ev.lanes.iter().find(|l| l.name.eq_ignore_ascii_case(t));
        let owner = s.rows.iter().find(|r| r.owner.eq_ignore_ascii_case(t));
        let name = live
            .map(|l| l.name.clone())
            .or_else(|| owner.map(|r| r.owner.clone()));
        if let Some(n) = name.filter(|n| !names.contains(n)) {
            names.push(n);
        }
    }
    names
        .into_iter()
        .map(|name| {
            let mut facts = Vec::new();
            let lanes: Vec<_> =
                s.ev.lanes
                    .iter()
                    .filter(|l| l.name.eq_ignore_ascii_case(&name))
                    .collect();
            if lanes.is_empty() {
                facts.push(Fact {
                    text: "no live session".into(),
                    source: "sessions".into(),
                });
            }
            for l in lanes {
                let source = format!("session {}", l.session);
                facts.push(Fact {
                    text: format!(
                        "{} on {}, last active {}",
                        l.state,
                        l.machine,
                        ago(l.active)
                    ),
                    source: source.clone(),
                });
                if let Some(w) = &l.waits_on {
                    facts.push(Fact {
                        text: format!("waits on {w}"),
                        source,
                    });
                }
            }
            facts.extend(
                efforts
                    .iter()
                    .filter(|e| e.row.owner.eq_ignore_ascii_case(&name))
                    .map(|e| Fact {
                        text: format!("owns effort {} ({})", e.row.id, e.status.word()),
                        source: format!("efforts file line {}", e.row.line),
                    }),
            );
            Topic {
                kind: "lane".into(),
                name,
                facts,
            }
        })
        .collect()
}

/// Machines the question names, with the lanes on each.
fn by_machines(s: &Sources<'_>, toks: &[&str]) -> Vec<Topic> {
    let mut machines: Vec<String> = Vec::new();
    for t in toks {
        if let Some(l) =
            s.ev.lanes
                .iter()
                .find(|l| l.machine.eq_ignore_ascii_case(t))
            && !machines.contains(&l.machine)
        {
            machines.push(l.machine.clone());
        }
    }
    machines
        .into_iter()
        .map(|m| Topic {
            kind: "machine".into(),
            facts: s
                .ev
                .lanes
                .iter()
                .filter(|l| l.machine == m)
                .map(|l| Fact {
                    text: format!("lane {} is {}", l.name, l.state),
                    source: format!("session {}", l.session),
                })
                .collect(),
            name: m,
        })
        .collect()
}

/// The efforts whose id, title and pattern hold most of the question's
/// words, best [`WORD_MATCHES`].
fn by_words(s: &Sources<'_>, toks: &[&str], picked: &mut Vec<usize>) {
    let words: Vec<String> = toks
        .iter()
        .filter(|t| t.chars().count() >= 4)
        .map(|t| t.to_lowercase())
        .filter(|t| !COMMON.contains(&t.as_str()))
        .collect();
    let mut scored: Vec<(usize, usize)> = s
        .rows
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let hay = format!("{} {} {}", r.id, r.title, r.pattern).to_lowercase();
            (words.iter().filter(|w| hay.contains(w.as_str())).count(), i)
        })
        .filter(|(n, _)| *n > 0)
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    for (_, i) in scored.into_iter().take(WORD_MATCHES) {
        pick(i, picked);
    }
}

/// Answer `question` from `s`; ages are written by `ago`.
pub fn answer(s: &Sources<'_>, question: &str, ago: &dyn Fn(i64) -> String) -> Answer {
    let efforts: Vec<Effort> = s
        .rows
        .iter()
        .map(|r| effort_board::effort(r, s.ev, s.now))
        .collect();
    let toks = tokens(question);
    let mut picked: Vec<usize> = Vec::new();
    let mut topics = by_prs(s, question, ago, &mut picked);
    let mut matched = if topics.is_empty() {
        by_ids(s, question, &toks, &mut picked)
    } else {
        "pull request"
    };
    if matched == "nothing" {
        topics = by_lanes(s, &toks, &efforts, ago);
        if topics.is_empty() {
            topics = by_machines(s, &toks);
            if !topics.is_empty() {
                matched = "machine";
            }
        } else {
            matched = "lane";
        }
    }
    if matched == "nothing" {
        by_words(s, &toks, &mut picked);
        if !picked.is_empty() {
            matched = "words";
        }
    }
    let links = Index::new(s.rows, s.ev, &s.services.nodes).links(s.services);
    topics.extend(picked.into_iter().map(|i| {
        let of = links.get(&efforts[i].row.id).map_or(&[][..], Vec::as_slice);
        effort_topic(&efforts[i], of, ago)
    }));
    let mut list: Vec<String> = Vec::new();
    if topics.is_empty() {
        list.extend(
            efforts
                .iter()
                .filter(|e| e.status != Status::Complete)
                .map(|e| format!("{} ({})", e.row.id, e.status.word())),
        );
        let done = efforts.len() - list.len();
        if done > 0 {
            list.push(format!("{done} complete"));
        }
    }
    Answer {
        question: question.to_owned(),
        matched: matched.into(),
        topics,
        efforts: list,
        unread: Vec::new(),
    }
}

/// The answer as text lines.
pub fn lines(a: &Answer) -> Vec<String> {
    let mut out = Vec::new();
    if a.topics.is_empty() {
        out.push(format!("Nothing on the board matches \"{}\".", a.question));
        if !a.efforts.is_empty() {
            out.push(format!("Efforts: {}", a.efforts.join(", ")));
        }
    } else {
        for (i, t) in a.topics.iter().enumerate() {
            if i > 0 {
                out.push(String::new());
            }
            out.push(format!("{} {}", t.kind, t.name));
            for f in &t.facts {
                out.push(format!("  {}  [{}]", f.text, f.source));
            }
        }
    }
    for u in &a.unread {
        out.push(format!("not read: {u}"));
    }
    out
}

/// The answer as HTML for the status page's ask box; every text escaped, a
/// source that is a URL linked.
pub fn html(a: &Answer) -> String {
    use crate::effort_html::esc;
    let mut o = String::new();
    if a.topics.is_empty() {
        o.push_str(&format!(
            "<p>Nothing on the board matches \u{201c}{}\u{201d}.</p>",
            esc(&a.question)
        ));
        if !a.efforts.is_empty() {
            o.push_str(&format!(
                "<p class=\"mute\">Efforts: {}</p>",
                esc(&a.efforts.join(", "))
            ));
        }
    }
    for t in &a.topics {
        o.push_str(&format!(
            "<section class=\"topic\"><h3>{} <b>{}</b></h3><ul>",
            esc(&t.kind),
            esc(&t.name)
        ));
        for f in &t.facts {
            let src = if f.source.starts_with("https://") {
                format!("<a href=\"{0}\" rel=\"noopener\">{0}</a>", esc(&f.source))
            } else {
                esc(&f.source)
            };
            o.push_str(&format!(
                "<li>{} <span class=\"src\">{src}</span></li>",
                esc(&f.text)
            ));
        }
        o.push_str("</ul></section>");
    }
    for u in &a.unread {
        o.push_str(&format!("<p class=\"warn\">Not read: {}</p>", esc(u)));
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effort_board::{Lane, Post, parse};
    use crate::effort_links::Placed;

    const NOW: i64 = 1_800_000_000;

    fn ago(t: i64) -> String {
        format!("{}s ago", NOW - t)
    }

    fn rows() -> Vec<EffortRow> {
        parse(
            "RMF-CA\tlane-r\topen\t[P1] control assessment\trmf-ca\n\
             UI\tlane-u\theld\tthe status page\tstatus-page\n\
             PKI\tlane-p\tclosed\tcertificate rotation\t\n",
        )
        .0
    }

    fn ev() -> Evidence {
        Evidence {
            lanes: vec![Lane {
                name: "lane-r".into(),
                machine: "horse".into(),
                session: "s1".into(),
                state: "busy".into(),
                waits_on: Some("a review".into()),
                active: NOW - 30,
            }],
            posts: vec![Post {
                id: "m1".into(),
                bus: "b".into(),
                at: NOW - 60,
                track: "lane-r".into(),
                session: String::new(),
                text: "rmf-ca: the portal\nis up".into(),
            }],
            prs: vec![Pr {
                repo: "o/r".into(),
                number: 12,
                title: "fix(rmf-ca): portal".into(),
                branch: "rmf-ca/portal".into(),
                state: "open".into(),
                checks: "fail".into(),
                updated: NOW - 120,
                url: "https://github.com/o/r/pull/12".into(),
            }],
            repos: vec!["o/r".into()],
        }
    }

    fn nodes() -> Vec<GraphNode> {
        vec![GraphNode {
            program: "p".into(),
            file: "p.yaml".into(),
            id: "n1".into(),
            title: "portal".into(),
            owner: "other".into(),
            outcome: "on track".into(),
            pr: Some("o/r#12".into()),
            claim: Some("released".into()),
            verified: Some(false),
        }]
        .into_iter()
        .chain(
            [
                ("n2", "lane:lane-r"),
                ("n3", "session:s1"),
                ("n4", "lane:lane-u"),
            ]
            .map(|(id, owner)| GraphNode {
                program: "p".into(),
                file: "p.yaml".into(),
                id: id.into(),
                title: "work".into(),
                owner: owner.into(),
                outcome: "on track".into(),
                pr: None,
                claim: None,
                verified: None,
            }),
        )
        .collect()
    }

    fn ask(question: &str) -> Answer {
        let (efforts, evidence) = (rows(), ev());
        let services = Services {
            nodes: nodes(),
            placed: vec![Placed {
                lane: "lane-r".into(),
                target: "horse".into(),
                at: NOW - 90,
                why: "headroom 0.40".into(),
                ..Placed::default()
            }],
            ..Services::default()
        };
        let sources = Sources {
            rows: &efforts,
            focus: &[Focus {
                name: "Accreditation".into(),
                rows: vec!["RMF-CA".into()],
            }],
            ev: &evidence,
            services: &services,
            now: NOW,
        };
        answer(&sources, question, &ago)
    }

    fn texts(t: &Topic) -> Vec<&str> {
        t.facts.iter().map(|f| f.text.as_str()).collect()
    }

    #[test]
    fn a_pull_request_names_its_effort_and_graph_claim() {
        for q in [
            "what about #12?",
            "o/r#12",
            "https://github.com/o/r/pull/12",
        ] {
            let a = ask(q);
            assert_eq!(a.matched, "pull request", "{q}");
            assert_eq!(a.topics[0].name.trim_start_matches("o/r"), "#12");
            let t = texts(&a.topics[0]);
            assert!(t.contains(&"part of effort RMF-CA"), "{t:?}");
            assert!(
                t.iter()
                    .any(|x| x.contains("claims released, contradicted by the artifacts")),
                "{t:?}"
            );
            assert_eq!(a.topics[1].name, "RMF-CA");
        }
        let a = ask("x/y#12");
        assert_eq!(a.topics[0].facts[0].source, "forge");
    }

    #[test]
    fn an_effort_answers_with_lane_prs_posts_and_what_it_waits_on() {
        let a = ask("where is rmf-ca");
        assert_eq!(a.matched, "effort");
        let t = &a.topics[0];
        let x = texts(t);
        assert!(x[0].starts_with("active (the file says open)"), "{x:?}");
        assert!(x.contains(&"owner lane lane-r is busy on horse"));
        assert!(x.contains(&"lane-r waits on a review"));
        assert!(x.contains(&"waits on the checks of o/r#12 (fail)"));
        assert!(x.contains(&"60s ago on lane-r: rmf-ca: the portal is up"));
        assert!(t.facts.iter().any(|f| f.source == "bus m1"));
        assert!(
            t.facts
                .iter()
                .any(|f| f.source == "https://github.com/o/r/pull/12")
        );
        assert!(t.facts.iter().any(|f| f.source == "graph p/n1"));
        // Nodes its owner lane holds, written as the graph writes owners:
        // by lane name or by one of the lane's sessions; not another lane's.
        assert!(t.facts.iter().any(|f| f.source == "graph p/n2"));
        assert!(t.facts.iter().any(|f| f.source == "graph p/n3"));
        assert!(!t.facts.iter().any(|f| f.source == "graph p/n4"));
        // A link to another service names the command that shows the item.
        assert!(t.facts.iter().any(|f| {
            f.text == "placement lane-r: placed on horse 90s ago: headroom 0.40"
                && f.source == "foremain lane show lane-r"
        }));
    }

    #[test]
    fn a_short_id_matches_in_its_own_case_only() {
        assert_eq!(ask("how is UI").topics[0].name, "UI");
        assert_eq!(ask("how is ui").matched, "nothing");
        assert_eq!(ask("pki?").topics[0].name, "PKI");
    }

    #[test]
    fn a_focus_name_answers_with_its_rows() {
        let a = ask("accreditation");
        assert_eq!(a.matched, "focus");
        assert_eq!(a.topics[0].name, "RMF-CA");
    }

    #[test]
    fn lanes_and_machines_answer_for_what_runs_there() {
        let a = ask("lane-r");
        assert_eq!(
            (a.matched.as_str(), a.topics[0].kind.as_str()),
            ("lane", "lane")
        );
        assert!(texts(&a.topics[0]).contains(&"owns effort RMF-CA (active)"));
        let a = ask("lane-u");
        assert_eq!(texts(&a.topics[0])[0], "no live session");
        let a = ask("what runs on HORSE");
        assert_eq!(a.matched, "machine");
        assert_eq!(texts(&a.topics[0]), ["lane lane-r is busy"]);
    }

    #[test]
    fn words_score_titles_and_nothing_lists_the_efforts() {
        let a = ask("what is the status of the certificate rotation");
        assert_eq!(a.matched, "words");
        assert_eq!(a.topics[0].name, "PKI");
        let a = ask("what is going on");
        assert_eq!(a.matched, "nothing");
        assert_eq!(a.efforts, ["RMF-CA (active)", "UI (held)", "1 complete"]);
        assert!(lines(&a)[0].starts_with("Nothing on the board matches"));
        let mut a = ask("pki");
        a.unread.push("bus b unread".into());
        assert_eq!(lines(&a).last().unwrap(), "not read: bus b unread");
    }

    #[test]
    fn the_html_escapes_text_and_links_only_urls() {
        let mut a = ask("#12");
        a.topics[0].facts[0].text = "<script>".into();
        a.unread.push("a & b".into());
        let h = html(&a);
        assert!(!h.contains("<script>") && h.contains("&lt;script&gt;"));
        assert!(h.contains(r#"<a href="https://github.com/o/r/pull/12" rel="noopener">"#));
        assert!(h.contains("graph p/n1") && !h.contains(r#"href="graph"#));
        assert!(h.contains("Not read: a &amp; b"));
        let h = html(&ask("<b>?</b>"));
        assert!(h.starts_with("<p>Nothing on the board matches") && h.contains("&lt;b&gt;"));
    }

    #[test]
    fn long_post_text_is_cut_on_one_line() {
        let s = "word ".repeat(100);
        let c = cut(&s);
        assert_eq!(c.chars().count(), TEXT_MAX);
        assert!(c.ends_with('…') && !c.contains('\n'));
    }
}
