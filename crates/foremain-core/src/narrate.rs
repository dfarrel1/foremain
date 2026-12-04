//! lens's narration rules, ported from today's `register.tsx` (phase 7).
//!
//! lens asks a small model for a card about the agent's recent work; what
//! the model returns is untrusted text. These functions decide what becomes
//! of it: which JSON is accepted, how each field is cut, which evidence and
//! decision tags survive, whether the card repeats what the agent already
//! said, whether a decision is put to the person, how a work map's items are
//! stamped and when they go stale. They also hold lens's labels for tool
//! calls and its activity classifier. The model call, the files and the clock
//! stay in the TypeScript entry; every fact comes in as an argument.

use std::sync::LazyLock;

use regex::Regex;

use crate::edit_diff::real_lines;
use crate::js::{self, Json};
use crate::js_obj;

/// A day in milliseconds: map items untouched this long are stale.
pub const DAY_MS: f64 = 86_400_000.0;

/// lens's `parseJson`: the text from the first `{` to the last `}`, parsed;
/// `None` when there is none or it does not parse.
pub fn parse_json(text: &str) -> Option<Json> {
    let a = text.find('{')?;
    let b = text.rfind('}')?;
    if b < a {
        return None;
    }
    js::json_parse(&text[a..=b])
}

const DIGEST_KEYS: [(&str, &str); 4] = [
    ("needs", "Needs you"),
    ("moving", "Moving"),
    ("stuck", "Stuck"),
    ("dupes", "Duplicated"),
];

/// lens's `parseDigest`: the overview model's four lists, at most four items
/// each, session and what cut to 40 and 60 units.
pub fn parse_digest(text: &str) -> Option<Json> {
    let o = js::parse_braced(text)?;
    let mut es = Vec::new();
    for (k, _) in DIGEST_KEYS {
        let items = o.get(k).and_then(Json::as_array).unwrap_or(&[]);
        let list = items
            .iter()
            .take(4)
            .map(|x| {
                js_obj! {
                    "session" => js::clip(&js::string_or(x.get("session"), ""), 40),
                    "what" => js::clip(&js::string_or(x.get("what"), ""), 60),
                }
            })
            .collect();
        es.push((k.to_owned(), Json::Arr(list)));
    }
    Some(Json::object(es))
}

/// lens's `digestText`: the digest as Markdown lines.
pub fn digest_text(d: &Json) -> String {
    DIGEST_KEYS
        .iter()
        .filter_map(|(k, label)| {
            let items = d.get(k).and_then(Json::as_array).unwrap_or(&[]);
            if items.is_empty() {
                return None;
            }
            let parts: Vec<String> = items
                .iter()
                .map(|x| {
                    format!(
                        "`{}` {}",
                        js::string(x.get("session")),
                        js::string(x.get("what"))
                    )
                })
                .collect();
            Some(format!("- **{label}:** {}", parts.join("; ")))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

const STOP: &str = "the and for with from into than then that this these those was were are been has have had will would can could should after before over under via per about which what when where who not but its out all now one two new";

static WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[a-z0-9][a-z0-9._/#-]*[a-z0-9]").expect("word pattern"));
static NUM: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[0-9][0-9.,:]*[0-9]%?|[0-9]%?").expect("number pattern"));

fn stem(w: &str) -> String {
    if js::len16(w) > 4 {
        for suf in ["ing", "ed", "es", "s"] {
            if let Some(s) = w.strip_suffix(suf) {
                return s.to_owned();
            }
        }
    }
    w.to_owned()
}

fn words(s: &str) -> Vec<String> {
    let lower = s.to_lowercase();
    WORD.find_iter(&lower)
        .map(|m| m.as_str())
        .filter(|w| js::len16(w) >= 3 && !STOP.split(' ').any(|x| x == *w))
        .map(stem)
        .collect()
}

fn key_nums(s: &str) -> Vec<&str> {
    NUM.find_iter(s)
        .map(|m| m.as_str())
        .filter(|n| n.bytes().filter(u8::is_ascii_digit).count() >= 2)
        .collect()
}

/// lens's `alreadySaid`: the reply already carries the card's point when
/// most of the headline's content words appear in it, or its key numbers do
/// along with some of its words. A fixed word-overlap test, never a model.
pub fn already_said(headline: &str, reply: &str) -> bool {
    if js::trim(reply).is_empty() {
        return false;
    }
    let mut h: Vec<String> = Vec::new();
    for w in words(headline) {
        if !h.contains(&w) {
            h.push(w);
        }
    }
    if h.len() < 3 {
        return false;
    }
    let r = words(reply);
    #[allow(clippy::cast_precision_loss)]
    let overlap = h.iter().filter(|w| r.contains(w)).count() as f64 / h.len() as f64;
    if overlap >= 0.6 {
        return true;
    }
    let ns = key_nums(headline);
    !ns.is_empty() && ns.iter().all(|n| reply.contains(n)) && overlap >= 0.3
}

const TAGS: [&str; 4] = ["shortcut", "durable", "risk-live", "risk-deps"];
const CLASSES: [&str; 3] = ["design", "accountability", "default"];

static GIT_WORDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?-u:\b)(commit|branch|pull request|PR|merge|push)(?-u:\b)")
        .expect("git words")
});
static LIVE_WORDS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)deploy|prod|live|host|device|router").expect("live words"));
static ASKED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\?|your call|do you want|which (one|option)|should i |shall i |let me know|confirm",
    )
    .expect("asked")
});

fn tag_map(v: Option<&Json>) -> Json {
    match v {
        Some(Json::Obj(es)) => Json::object(
            es.iter()
                .filter(|(k, _)| TAGS.contains(&k.as_str()))
                .map(|(k, v)| (k.clone(), Json::from(js::clip(&js::string(Some(v)), 110))))
                .collect(),
        ),
        _ => Json::object(vec![]),
    }
}

fn option(o: &Json) -> (Json, bool) {
    let tags: Vec<String> = o
        .get("tags")
        .and_then(Json::as_array)
        .map_or_else(Vec::new, |a| {
            a.iter()
                .filter_map(Json::as_str)
                .filter(|t| TAGS.contains(t))
                .map(str::to_owned)
                .collect()
        });
    let tradeoffs: Vec<String> =
        o.get("tradeoffs")
            .and_then(Json::as_array)
            .map_or_else(Vec::new, |a| {
                a.iter()
                    .take(2)
                    .map(|x| js::clip(&js::string(Some(x)), 90))
                    .collect()
            });
    let name = js::clip(&js::string_or(o.get("name"), ""), 80);
    let tag_why = tag_map(o.get("tag_why"));
    let tag_fix = tag_map(o.get("tag_fix"));
    // A risk tag stays only with a stated mechanism; "risk to a live
    // environment" on a commit, branch or PR needs a mechanism that names
    // something live.
    let tags: Vec<String> = tags
        .into_iter()
        .filter(|tg| {
            if !tg.starts_with("risk") {
                return true;
            }
            let why = tag_why.get(tg).map(|v| js::string(Some(v)));
            let has_why = why.as_deref().is_some_and(|w| !w.is_empty());
            let git_only = tg == "risk-live"
                && GIT_WORDS.is_match(&name)
                && !LIVE_WORDS.is_match(why.as_deref().unwrap_or(""));
            has_why && !git_only
        })
        .collect();
    let recommended = js::truthy(o.get("recommended"));
    (
        js_obj! {
            "name" => name,
            "consequence" => js::clip(&js::string_or(o.get("consequence"), ""), 220),
            "tags" => tags,
            "tradeoffs" => tradeoffs,
            "tagWhy" => tag_why,
            "tagFix" => tag_fix,
            "recommended" => recommended,
        },
        recommended,
    )
}

/// The decision a narration reply carries, normalised as lens does, and
/// whether it is put to the person: only when the model says the agent asked,
/// an agent message reads as a question, and the class is not `default`.
pub fn decision(dz: Option<&Json>, said: &[String]) -> Option<(Json, bool)> {
    let dz = dz.filter(|d| d.truthy())?;
    let title = dz.get("title").and_then(Json::as_str)?;
    let options = dz
        .get("options")
        .and_then(Json::as_array)
        .filter(|o| o.len() >= 2)?;
    let mut opts: Vec<(Json, bool)> = options.iter().take(4).map(option).collect();
    if !opts.iter().any(|(_, r)| *r)
        && let Some((Json::Obj(es), _)) = opts.first_mut()
        && let Some(slot) = es.iter_mut().find(|(k, _)| k == "recommended")
    {
        slot.1 = Json::Bool(true);
    }
    let cls = dz
        .get("class")
        .and_then(Json::as_str)
        .filter(|c| CLASSES.contains(c))
        .unwrap_or("design");
    let asked = said.iter().any(|t| ASKED.is_match(t));
    let ask = js::truthy(dz.get("asks_operator")) && asked && cls != "default";
    let card = js_obj! {
        "kind" => "decision",
        "cls" => cls,
        "title" => js::clip(title, 120),
        "why" => js::clip(&js::string_or(dz.get("why"), ""), 220),
        "options" => Json::Arr(opts.into_iter().map(|(o, _)| o).collect()),
        "ifSilent" => js::clip(&js::string_or(dz.get("if_silent"), ""), 160),
    };
    Some((card, ask))
}

/// What one narration reply becomes, as lens's `narrate` decides it.
#[derive(Debug, Clone, PartialEq)]
pub struct Narration {
    /// The beat card (`kind`, `headline`, `insight`, `evidence`, `snippet`,
    /// `concept`).
    pub beat: Json,
    /// The reply already said it: kept for `/lens list`, not printed.
    pub suppressed: bool,
    /// The decision card, when the reply carries a valid one.
    pub decision: Option<Json>,
    /// The decision is put to the person as an ask.
    pub ask: bool,
}

/// Turn a narration model reply into cards. `said` are the agent's messages
/// in the batch, `last_said` its latest visible reply before them, and
/// `read_file` returns a file's text for the snippet's real lines.
pub fn narration(
    reply: &str,
    said: &[String],
    last_said: &str,
    read_file: &dyn Fn(&str) -> Option<String>,
) -> Option<Narration> {
    let j = parse_json(reply)?;
    let headline = j.get("headline").and_then(Json::as_str)?;
    let evidence = j.get("evidence").filter(|e| e.truthy()).and_then(|e| {
        let level = e.get("level").and_then(Json::as_str)?;
        ["verified", "inferred", "guess"].contains(&level).then(|| {
            js_obj! {
                "level" => level,
                "basis" => js::string_or(e.get("basis"), ""),
            }
        })
    });
    let snippet = j.get("snippet").filter(|s| s.truthy()).and_then(|s| {
        let code = s.get("code").and_then(Json::as_str)?;
        if js::trim(code).is_empty() {
            return None;
        }
        let language = match s.get("language") {
            Some(v) if v.truthy() => js::string(Some(v)),
            _ => "text".into(),
        };
        let sn = js_obj! {
            "language" => language,
            "code" => js::clip(code, 1600),
            "ref" => js::string_or(s.get("ref"), ""),
        };
        Some(real_lines(&sn, read_file))
    });
    let concept = j
        .get("concept")
        .filter(|c| c.truthy())
        .map(|c| js::clip(&js::string(Some(c)), 300));
    let headline = js::clip(headline, 140);
    let mut reply_text = vec![last_said.to_owned()];
    reply_text.extend(said.iter().cloned());
    let suppressed = already_said(&headline, &reply_text.join("\n"));
    let beat = js_obj! {
        "kind" => "beat",
        "headline" => headline,
        "insight" => js::clip(&js::string_or(j.get("insight"), ""), 260),
        "evidence" => evidence,
        "snippet" => snippet,
        "concept" => concept,
    };
    let (decision, ask) = match decision(j.get("decision"), said) {
        Some((d, a)) => (Some(d), a),
        None => (None, false),
    };
    Some(Narration {
        beat,
        suppressed,
        decision,
        ask,
    })
}

const STATES: [&str; 4] = ["done", "active", "todo", "blocked"];

fn map_items(xs: Option<&Json>, max: usize) -> Vec<(String, String)> {
    xs.and_then(Json::as_array)
        .unwrap_or(&[])
        .iter()
        .take(8)
        .take(max)
        .map(|x| {
            let name = js::clip(&js::string_or(x.get("name"), ""), 48);
            let state = x
                .get("state")
                .and_then(Json::as_str)
                .filter(|s| STATES.contains(s))
                .unwrap_or("todo")
                .to_owned();
            (name, state)
        })
        .collect()
}

/// lens's work-map update: the model's reply normalised (at most 8 mainline,
/// 5 offshoot and 5 sidequest items, unknown states as `todo`), each item
/// stamped `touched` now when it is new or its state changed, otherwise
/// keeping its previous stamp, so an item the model repeats unchanged still
/// goes stale.
pub fn map_update(prev: Option<&Json>, reply: &str, now: f64) -> Option<Json> {
    let j = parse_json(reply)?;
    j.get("mainline").and_then(Json::as_array)?;
    let before: Vec<&Json> = prev.filter(|p| p.truthy()).map_or_else(Vec::new, |p| {
        ["mainline", "offshoots", "sidequests"]
            .iter()
            .flat_map(|k| p.get(k).and_then(Json::as_array).unwrap_or(&[]))
            .collect()
    });
    let stamp = |items: Vec<(String, String)>| -> Json {
        Json::Arr(
            items
                .into_iter()
                .map(|(name, state)| {
                    let p = before
                        .iter()
                        .find(|b| b.get("name").and_then(Json::as_str) == Some(name.as_str()));
                    let touched = match p {
                        Some(p) if p.get("state").and_then(Json::as_str) == Some(&state) => {
                            match p.get("touched") {
                                None | Some(Json::Null) => Json::Num(now),
                                Some(t) => t.clone(),
                            }
                        }
                        _ => Json::Num(now),
                    };
                    js_obj! { "name" => name, "state" => state, "touched" => touched }
                })
                .collect(),
        )
    };
    Some(js_obj! {
        "mainline" => stamp(map_items(j.get("mainline"), 8)),
        "offshoots" => stamp(map_items(j.get("offshoots"), 5)),
        "sidequests" => stamp(map_items(j.get("sidequests"), 5)),
        "eta" => js::clip(&js::string_or(j.get("eta"), "unknown"), 30),
        "etaBasis" => js::clip(&js::string_or(j.get("eta_basis"), ""), 120),
    })
}

/// lens's `laneLine`: `<label> <done>/<live> <mark> <current item>` over the
/// items touched in the last day, or `None` when none is open.
pub fn lane_line(label: &str, items: &[Json], now: f64) -> Option<String> {
    let live: Vec<&Json> = items
        .iter()
        .filter(|i| {
            let t = match i.get("touched") {
                None | Some(Json::Null) => now,
                t => js::number(t),
            };
            now - t < DAY_MS
        })
        .collect();
    let state = |i: &Json| i.get("state").and_then(Json::as_str).map(str::to_owned);
    let open: Vec<&Json> = live
        .iter()
        .copied()
        .filter(|i| state(i).as_deref() != Some("done"))
        .collect();
    let cur = open
        .iter()
        .find(|i| state(i).as_deref() == Some("active"))
        .or_else(|| open.iter().find(|i| state(i).as_deref() == Some("blocked")))
        .or_else(|| open.first())?;
    let mark = match state(cur).as_deref() {
        Some("done") => "✓",
        Some("active") => "●",
        Some("todo") => "○",
        Some("blocked") => "✗",
        _ => "undefined",
    };
    Some(format!(
        "{label} {}/{} {mark} {}",
        live.len() - open.len(),
        live.len(),
        js::string(cur.get("name"))
    ))
}

static LABEL_PATH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[^\n\r\u{2028}\u{2029}]*/(src|repo|github\.com)/").expect("label path")
});

/// lens's `labelFor`: the short label of a tool call (`e` is the call's
/// event object: the tool's input fields plus `tool` and `tool_use_id`).
pub fn label_for(tool: &str, e: &Json) -> String {
    let pick = |k: &str| e.get(k).and_then(Json::as_str).unwrap_or("").to_owned();
    let desc = pick("description");
    let or_desc = |f: String| if desc.is_empty() { f } else { desc.clone() };
    match tool {
        "Bash" => or_desc(js::clip(&js::one_line(&pick("command")), 70)),
        "Read" | "Write" | "Edit" => LABEL_PATH.replace(&pick("file_path"), "").into_owned(),
        "Grep" | "Glob" => js::trim(&format!("{} {}", pick("pattern"), pick("path"))).to_owned(),
        "Agent" => or_desc(js::clip(&js::one_line(&pick("prompt")), 60)),
        _ => or_desc(js::clip(
            &js::one_line(js::slice(&e.stringify(), 0, Some(200))),
            60,
        )),
    }
}

/// lens's `inputFor`: the text of a tool call the narrator sees.
pub fn input_for(tool: &str, e: &Json) -> String {
    let rest = match e {
        Json::Obj(es) => Json::Obj(
            es.iter()
                .filter(|(k, _)| k != "tool" && k != "tool_use_id")
                .cloned()
                .collect(),
        ),
        other => other.clone(),
    };
    if tool == "Bash"
        && let Some(c) = rest.get("command").and_then(Json::as_str)
    {
        return c.to_owned();
    }
    if tool == "Edit" {
        return format!(
            "--- {}\n- {}\n+ {}",
            js::string(rest.get("file_path")),
            js::clip(&js::string_or(rest.get("old_string"), ""), 600),
            js::clip(&js::string_or(rest.get("new_string"), ""), 600)
        );
    }
    js::clip(&rest.stringify(), 800)
}

fn is_assignment(w: &str) -> bool {
    match w.find('=') {
        Some(i) if i > 0 => w[..i]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_'),
        _ => false,
    }
}

/// lens's `shellKind`: a shell command classed by its first real program
/// (leading `cd`, `export` and assignments skipped, wrappers looked through).
pub fn shell_kind(cmd: &str) -> &'static str {
    let first = cmd
        .split("&&")
        .flat_map(|p| p.split(';'))
        .map(js::trim)
        .find(|p| {
            !p.is_empty()
                && !p.starts_with("cd ")
                && !p.starts_with("export ")
                && !js::split_space(p).iter().all(|w| is_assignment(w))
        })
        .unwrap_or("");
    let ws: Vec<&str> = js::split_space(first)
        .into_iter()
        .filter(|w| !w.is_empty())
        .collect();
    let mut i = 0;
    while i < ws.len() {
        let w = ws[i];
        if w == "timeout" {
            i += 1;
            if ws
                .get(i)
                .is_some_and(|n| n.starts_with(|c: char| c.is_ascii_digit()))
            {
                i += 1;
            }
        } else if ["nohup", "time", "env", "nice", "sudo", "exec"].contains(&w) || is_assignment(w)
        {
            i += 1;
        } else {
            break;
        }
    }
    let word = ws.get(i).copied().unwrap_or("");
    let has = |x: &str| first.contains(x);
    match word {
        "sleep" | "until" | "wait" | "while" => "wait",
        "ssh" | "scp" | "rsync" | "curl" | "wget" => "remote",
        "abus" => "messaging",
        "foremain" if has(" bus ") => "messaging",
        "gh" if has("pr checks") || has("run ") || has("pr view") || has("--watch") => "ci-poll",
        "git" | "gh" => "git-pr",
        "cat" | "grep" | "rg" | "head" | "tail" | "ls" | "wc" => "read",
        "sed" if has(" -n") && !has(" -i") => "read",
        "find" if !has("-exec") && !has("-delete") => "read",
        "cargo" | "npm" | "pnpm" | "yarn" | "make" | "pytest" | "go" | "tsc" | "rustc" | "node"
        | "deno" | "bun" | "mvn" | "gradle" | "just" => "build-test",
        _ => "shell-unclassified",
    }
}

/// lens's `workKind`: the kind of work a tool call is (`input` is the command
/// for `Bash`, the call's JSON otherwise).
pub fn work_kind(tool: &str, input: &str) -> &'static str {
    match tool {
        "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => "edit",
        "Read" | "Grep" | "Glob" | "LS" | "WebFetch" | "WebSearch" => "read",
        "Bash" => shell_kind(input),
        "Monitor" | "TaskOutput" | "BashOutput" | "TaskStop" | "KillShell" => "wait",
        "SendMessage" | "Agent" | "Task" => "messaging",
        "TodoWrite" => "status",
        _ => "tooling",
    }
}

/// lens's `dur`: `850ms`, `42s`, `3m 07s`.
pub fn dur(ms: f64) -> String {
    let s = js::round(ms / 1000.0);
    if s < 60.0 {
        return if ms < 1000.0 {
            format!("{}ms", js::number_to_string(ms))
        } else {
            format!("{}s", js::number_to_string(s))
        };
    }
    let rem = js::number_to_string(s % 60.0);
    format!(
        "{}m {}{rem}s",
        js::number_to_string((s / 60.0).floor()),
        if js::len16(&rem) < 2 { "0" } else { "" }
    )
}

/// lens's `tok`: a token count as `950`, `1.2k`, `34k`, `5.6M`, `12G`.
pub fn tok(n: f64) -> String {
    let a = n.abs();
    for (unit, suffix) in [(1e9, "G"), (1e6, "M"), (1e3, "k")] {
        if a >= unit {
            let digits = usize::from(a < unit * 10.0);
            return format!("{}{suffix}", js::to_fixed(n / unit, digits));
        }
    }
    js::number_to_string(js::round(n))
}

static PICTO: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\p{Extended_Pictographic}$").expect("pictographic"));

fn cols_of_char(c: char) -> usize {
    let mut b = [0u8; 4];
    if PICTO.is_match(c.encode_utf8(&mut b)) {
        2
    } else {
        1
    }
}

/// lens's `colsOf`: terminal columns, pictographs taking two.
pub fn cols_of(s: &str) -> usize {
    s.chars().map(cols_of_char).sum()
}

/// lens's `cut`: at most `w` columns, ending in `…` when cut.
pub fn cut(s: &str, w: usize) -> String {
    if cols_of(s) <= w {
        return s.to_owned();
    }
    let mut out = String::new();
    let mut n = 0;
    for ch in s.chars() {
        let c = cols_of_char(ch);
        if n + c > w.saturating_sub(1) {
            break;
        }
        out.push(ch);
        n += c;
    }
    out + "…"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_json_takes_first_brace_to_last() {
        assert_eq!(
            parse_json("ok {\"a\":1} tail").unwrap().stringify(),
            r#"{"a":1}"#
        );
        assert!(parse_json("{\"a\":1} and {\"b\":2}").is_none());
        assert!(parse_json("no json").is_none());
    }

    #[test]
    fn already_said_by_words_or_numbers() {
        assert!(already_said(
            "Build cache fixed in deploy script",
            "I fixed the build cache in the deploy script."
        ));
        assert!(!already_said(
            "Build cache fixed in deploy script",
            "Unrelated reply."
        ));
        assert!(!already_said("two words", "two words"));
    }

    #[test]
    fn risk_live_on_a_commit_needs_a_live_mechanism() {
        let dz: Json = serde_json::from_str(
            r#"{"title":"Push now?","options":[
              {"name":"Push the branch","tags":["risk-live"],"tag_why":{"risk-live":"CI reruns"}},
              {"name":"Deploy","tags":["risk-live","durable"],"tag_why":{"risk-live":"touches prod host"}}],
              "asks_operator":true,"class":"accountability"}"#,
        )
        .unwrap();
        let (d, ask) = decision(Some(&dz), &["Should I push?".into()]).unwrap();
        let opts = d.get("options").unwrap().as_array().unwrap();
        assert_eq!(opts[0].get("tags").unwrap().stringify(), "[]");
        assert_eq!(
            opts[1].get("tags").unwrap().stringify(),
            r#"["risk-live","durable"]"#
        );
        assert_eq!(opts[0].get("recommended"), Some(&Json::Bool(true)));
        assert!(ask);
    }

    #[test]
    fn shell_kind_looks_through_wrappers() {
        assert_eq!(shell_kind("cd x && timeout 900 cargo test"), "build-test");
        assert_eq!(shell_kind("FOO=1 gh pr checks 3 --watch"), "ci-poll");
        assert_eq!(shell_kind("sed -n 1,5p f"), "read");
        assert_eq!(work_kind("TodoWrite", ""), "status");
    }

    #[test]
    fn formats() {
        assert_eq!(dur(850.0), "850ms");
        assert_eq!(dur(187_000.0), "3m 07s");
        assert_eq!(tok(1250.0), "1.3k");
        assert_eq!(tok(34_000.0), "34k");
        assert_eq!(cut("abcdef", 4), "abc…");
        assert_eq!(cols_of("a😀"), 3);
    }
}
