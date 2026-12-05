//! Where a Claude Code session's tokens went, from its transcript: lens's
//! token card, ported from today's `register.tsx` (phase 7).
//!
//! One assistant message spans several transcript lines (one per content
//! block) that repeat its usage, so a message is keyed by its id: the latest
//! usage wins and its tool calls accumulate. A message is classed by its
//! first tool call (none: a reply, `status`). Subagent transcripts count as
//! one row. The caller reads the files; only complete lines are counted, so
//! a line still being written waits for its newline.

use crate::js::{self, Json};
use crate::js_obj;
use crate::narrate::work_kind;

/// Work classes: doing the work.
pub const WORK: [&str; 3] = ["edit", "read", "build-test"];
/// Overhead around the work.
pub const OVERHEAD: [&str; 6] = [
    "git-pr",
    "ci-poll",
    "wait",
    "messaging",
    "status",
    "tooling",
];
/// Shown, never counted as work.
pub const OTHER: [&str; 2] = ["remote", "shell-unclassified"];

#[derive(Debug, Clone, Default)]
struct Rec {
    /// Input, cache write, cache read, output.
    u: [f64; 4],
    tools: Vec<String>,
    kinds: Vec<&'static str>,
}

#[derive(Debug, Default)]
struct Scan {
    recs: Vec<(String, Rec)>,
    side: Vec<(String, Rec)>,
}

fn usage_num(v: Option<&Json>) -> f64 {
    match v {
        Some(Json::Num(n)) if *n != 0.0 && !n.is_nan() => *n,
        _ => 0.0,
    }
}

impl Scan {
    // Names follow lens's `tokLine` (d record, m message, u usage).
    #[allow(clippy::many_single_char_names)]
    fn line(&mut self, line: &str) {
        let Some(d) = js::json_parse(line) else {
            return;
        };
        let Some(m) = d.get("message") else { return };
        if d.get("type").and_then(Json::as_str) != Some("assistant") || !js::truthy(m.get("usage"))
        {
            return;
        }
        let id = match m.get("id") {
            None | Some(Json::Null) => js::string_or(d.get("uuid"), ""),
            v => js::string(v),
        };
        if id.is_empty() {
            return;
        }
        let map = if js::truthy(d.get("isSidechain")) {
            &mut self.side
        } else {
            &mut self.recs
        };
        let pos = map.iter().position(|(k, _)| *k == id).unwrap_or_else(|| {
            map.push((id, Rec::default()));
            map.len() - 1
        });
        let rec = &mut map[pos].1;
        let u = m.get("usage");
        let f = |k: &str| usage_num(u.and_then(|u| u.get(k)));
        rec.u = [
            f("input_tokens"),
            f("cache_creation_input_tokens"),
            f("cache_read_input_tokens"),
            f("output_tokens"),
        ];
        for c in m.get("content").and_then(Json::as_array).unwrap_or(&[]) {
            let cid = js::string(c.get("id"));
            if c.get("type").and_then(Json::as_str) != Some("tool_use") || rec.tools.contains(&cid)
            {
                continue;
            }
            rec.tools.push(cid);
            let name = js::string(c.get("name"));
            let empty = Json::object(vec![]);
            let inp = match c.get("input") {
                None | Some(Json::Null) => &empty,
                Some(i) => i,
            };
            let text = match inp.get("command").and_then(Json::as_str) {
                Some(cmd) if name == "Bash" => cmd.to_owned(),
                _ => js::clip(&inp.stringify(), 400),
            };
            rec.kinds.push(work_kind(&name, &text));
        }
    }

    fn file(text: &str) -> Scan {
        let mut s = Scan::default();
        let complete = text.rfind('\n').map_or("", |i| &text[..i]);
        for line in complete.split('\n') {
            if line.contains("\"usage\"") {
                s.line(line);
            }
        }
        s
    }
}

#[derive(Debug, Clone)]
struct Row {
    label: String,
    read: f64,
    fresh: f64,
    out: f64,
    w: f64,
    n: u64,
}

impl Row {
    fn new(label: &str) -> Row {
        Row {
            label: label.into(),
            read: 0.0,
            fresh: 0.0,
            out: 0.0,
            w: 0.0,
            n: 0,
        }
    }

    /// Weighted tokens: cache writes cost 1.25, cache reads 0.1, output 5.
    fn add(&mut self, u: [f64; 4]) {
        self.read += u[2];
        self.fresh += u[0] + u[1];
        self.out += u[3];
        self.w += u[0] + 1.25 * u[1] + 0.1 * u[2] + 5.0 * u[3];
        self.n += 1;
    }

    #[allow(clippy::cast_precision_loss)]
    fn json(&self) -> Json {
        js_obj! {
            "label" => self.label.clone(),
            "read" => self.read,
            "fresh" => self.fresh,
            "out" => self.out,
            "w" => self.w,
            "n" => self.n as f64,
        }
    }
}

/// lens's `tokenTally` over a transcript's text and its subagent
/// transcripts' texts (in file-name order): rows by kind of work, heaviest
/// first; the subagent row; and the shares of weighted tokens that are
/// context re-read, work, overhead and other.
pub fn tally(main: &str, subagents: &[String]) -> Json {
    let scan = Scan::file(main);
    let mut rows: Vec<Row> = Vec::new();
    for (_, r) in &scan.recs {
        let k = r.kinds.first().copied().unwrap_or("status");
        let pos = rows.iter().position(|x| x.label == k).unwrap_or_else(|| {
            rows.push(Row::new(k));
            rows.len() - 1
        });
        rows[pos].add(r.u);
    }
    let mut sub = Row::new("subagent transcripts");
    for (_, r) in &scan.side {
        sub.add(r.u);
    }
    for f in subagents {
        let sc = Scan::file(f);
        for (_, r) in sc.recs.iter().chain(&sc.side) {
            sub.add(r.u);
        }
    }
    rows.sort_by(|a, b| b.w.partial_cmp(&a.w).unwrap_or(std::cmp::Ordering::Equal));
    let total = match rows.iter().fold(0.0, |a, r| a + r.w) {
        t if t == 0.0 || t.is_nan() => 1.0,
        t => t,
    };
    let pct = |set: &[&str]| {
        js::round(
            rows.iter()
                .filter(|r| set.contains(&r.label.as_str()))
                .fold(0.0, |a, r| a + r.w - 0.1 * r.read)
                / total
                * 100.0,
        )
    };
    let reread = js::round(rows.iter().fold(0.0, |a, r| a + 0.1 * r.read) / total * 100.0);
    #[allow(clippy::cast_precision_loss)]
    let files = subagents.len() as f64;
    js_obj! {
        "rows" => Json::Arr(rows.iter().map(Row::json).collect()),
        "sub" => if sub.n > 0 { sub.json() } else { Json::Null },
        "reread" => reread,
        "work" => pct(&WORK),
        "overhead" => pct(&OVERHEAD),
        "other" => pct(&OTHER),
        "files" => files,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_counts_once_with_its_latest_usage() {
        let l1 = r#"{"type":"assistant","message":{"id":"m1","usage":{"input_tokens":10,"output_tokens":1},"content":[{"type":"tool_use","id":"t1","name":"Edit","input":{}}]}}"#;
        let l2 = r#"{"type":"assistant","message":{"id":"m1","usage":{"input_tokens":20,"output_tokens":2},"content":[{"type":"tool_use","id":"t2","name":"Bash","input":{"command":"cargo test"}}]}}"#;
        let l3 = r#"{"type":"assistant","message":{"id":"m2","usage":{"input_tokens":5}}}"#;
        let partial = r#"{"type":"assistant","message":{"id":"m3","usage":{"input_tokens":99}}}"#;
        let text = format!("{l1}\n{l2}\n{l3}\n{partial}");
        let t = tally(&text, &[]);
        let rows = t.get("rows").unwrap().as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].get("label").unwrap().as_str(), Some("edit"));
        assert_eq!(rows[0].get("w"), Some(&Json::Num(30.0)));
        assert_eq!(rows[1].get("label").unwrap().as_str(), Some("status"));
        assert_eq!(t.get("sub"), Some(&Json::Null));
    }
}
