//! Spans and gauges from what foremAIn already records (design 26.1): the
//! usage ledger, the session registry, Claude Code transcripts, the
//! activity streams and the bus health files.
//!
//! Every function here turns records into spans and never copies text a
//! person or a model wrote: commands and paths become an activity class, a
//! program from a fixed list and a hash (26.2).

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::{Value, json};

use super::span::{
    Attrs, Gauge, Kind, Span, call_span_id, ns, parse_ns, session_span_id, span_id, text_hash,
    trace_id,
};
use crate::usage::{Activity, Call};

/// Programs named in an export; any other program is `other` (26.2).
const PROGRAMS: &[&str] = &[
    "abus",
    "ansible-playbook",
    "awk",
    "aws",
    "bash",
    "bun",
    "cargo",
    "cat",
    "chmod",
    "cp",
    "curl",
    "deno",
    "docker",
    "echo",
    "find",
    "foremain",
    "gcloud",
    "gh",
    "git",
    "go",
    "gradle",
    "grep",
    "head",
    "jq",
    "just",
    "kill",
    "kubectl",
    "ls",
    "make",
    "mkdir",
    "mv",
    "mvn",
    "node",
    "npm",
    "npx",
    "pnpm",
    "printf",
    "ps",
    "pytest",
    "python",
    "python3",
    "rg",
    "rm",
    "rsync",
    "rustc",
    "rustup",
    "scp",
    "sed",
    "sh",
    "sleep",
    "ssh",
    "tail",
    "tar",
    "terraform",
    "tsc",
    "until",
    "wait",
    "wc",
    "wget",
    "while",
    "yarn",
];

/// The program of a shell command if it is in [`PROGRAMS`], else `other`.
pub fn program(cmd: &str) -> &'static str {
    let (_, word) = crate::usage::first_command(cmd);
    let base = word.rsplit('/').next().unwrap_or(word);
    PROGRAMS
        .iter()
        .find(|p| **p == base)
        .copied()
        .unwrap_or("other")
}

/// A PR number in a `gh pr ...` command or a pull-request URL.
pub fn pr_number(cmd: &str) -> Option<u64> {
    let short = |w: &str| (1..=7).contains(&w.len()) && w.chars().all(|c| c.is_ascii_digit());
    if let Some(i) = cmd.find("/pull/") {
        let d: String = cmd[i + 6..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        if short(&d) {
            return d.parse().ok();
        }
    }
    let words: Vec<&str> = cmd.split_whitespace().collect();
    let at = words
        .windows(2)
        .position(|w| w[0].ends_with("gh") && w[1] == "pr")?;
    // Verbs that name no single PR.
    if matches!(words.get(at + 2), Some(&("list" | "create" | "status"))) {
        return None;
    }
    for w in words.iter().skip(at + 2) {
        let n = w
            .trim_end_matches(';')
            .trim_matches(|c| c == '"' || c == '\'');
        if short(n) {
            return n.parse().ok();
        }
        if matches!(*w, "&&" | "||" | "|") || w.ends_with(';') {
            break;
        }
    }
    None
}

/// The last component of a path (the repository's directory name).
pub fn base_name(p: &str) -> &str {
    p.trim_end_matches('/').rsplit('/').next().unwrap_or("")
}

fn activity_attrs(a: &mut Attrs, class: &str) {
    a.s("foremain.activity", class)
        .s("foremain.activity.group", Activity::class(class));
}

/// The span of one model call (a ledger line).
pub fn call_span(c: &Call) -> Span {
    let t = &c.tokens;
    let any_input = t.input.is_some() || t.cache_write.is_some() || t.cache_read.is_some();
    let all_input = any_input
        .then(|| t.input.unwrap_or(0) + t.cache_write.unwrap_or(0) + t.cache_read.unwrap_or(0));
    let sum = crate::usage::Sum {
        input: t.input.unwrap_or(0),
        cache_write: t.cache_write.unwrap_or(0),
        cache_read: t.cache_read.unwrap_or(0),
        output: t.output.unwrap_or(0),
        ..Default::default()
    };
    let mut a = Attrs::default();
    a.s("gen_ai.operation.name", "chat")
        .s("gen_ai.provider.name", c.provider.as_str())
        .s("gen_ai.request.model", c.model.as_str())
        .s("gen_ai.response.model", c.model.as_str())
        .s(
            "gen_ai.response.id",
            c.call_id.rsplit('/').next().unwrap_or(""),
        )
        .s("gen_ai.conversation.id", c.session.as_str())
        .s("gen_ai.agent.name", c.agent.as_str())
        .i("gen_ai.usage.input_tokens", all_input)
        .i("gen_ai.usage.output_tokens", t.output)
        .i("gen_ai.usage.cache_read.input_tokens", t.cache_read)
        .i("gen_ai.usage.cache_creation.input_tokens", t.cache_write)
        .i("foremain.tokens.uncached_input", t.input)
        .i("foremain.tokens.reasoning", t.reasoning)
        .d("foremain.tokens.weighted", sum.weighted())
        .s("foremain.harness", c.harness.as_str());
    activity_attrs(&mut a, &c.activity);
    a.s("foremain.tier", c.tier.as_str())
        .s("foremain.billing", c.billing.as_str())
        .s("foremain.granularity", c.granularity.as_str())
        .s("vcs.repository.name", base_name(&c.repo))
        .s("vcs.ref.head.name", c.branch.as_str())
        .s("foremain.track", c.track.as_str());
    let at = parse_ns(&c.ts).unwrap_or(0);
    Span {
        machine: c.machine.clone(),
        trace_id: trace_id(&c.harness, &c.session),
        span_id: call_span_id(&c.harness, &c.session, &c.call_id),
        parent: Some(session_span_id(&c.harness, &c.session)),
        name: format!("chat {}", c.model),
        kind: Kind::Client,
        start_ns: at,
        end_ns: at,
        attrs: a,
        error: false,
    }
}

/// What the session registry says about one session.
#[derive(Debug, Clone, Default)]
pub struct Registered {
    /// Start, Unix nanoseconds.
    pub start_ns: u64,
    /// Last activity, Unix nanoseconds.
    pub end_ns: u64,
    /// Repository path.
    pub repo: String,
    /// Track.
    pub track: String,
    /// Owner handle.
    pub owner: String,
}

/// The registry's sessions, keyed by (harness, session).
pub fn registry(
    entries: &[foremain_core::session::SessionRecord],
) -> HashMap<(String, String), Registered> {
    entries
        .iter()
        .map(|r| {
            (
                (r.harness.clone(), r.session_id.clone()),
                Registered {
                    start_ns: parse_ns(&r.started_at).unwrap_or(0),
                    end_ns: parse_ns(&r.last_activity).unwrap_or(0),
                    repo: r.repo.clone().unwrap_or_default(),
                    track: r.track.clone().unwrap_or_default(),
                    owner: r.attribution.owner.clone().unwrap_or_default(),
                },
            )
        })
        .collect()
}

/// One span per session: from the first to the last call in the ledger,
/// widened by the registry's times; sessions only the registry knows (a
/// harness whose record is not read yet) are included on `machine`.
#[allow(clippy::implicit_hasher)]
pub fn session_spans(
    calls: &[Call],
    reg: &HashMap<(String, String), Registered>,
    machine: &str,
    since_ns: u64,
) -> Vec<Span> {
    struct S {
        machine: String,
        start: u64,
        end: u64,
        repo: String,
        track: String,
        calls: u64,
    }
    let mut by: BTreeMap<(String, String), S> = BTreeMap::new();
    for c in calls {
        let at = parse_ns(&c.ts).unwrap_or(0);
        let e = by
            .entry((c.harness.clone(), c.session.clone()))
            .or_insert_with(|| S {
                machine: c.machine.clone(),
                start: at,
                end: at,
                repo: c.repo.clone(),
                track: c.track.clone(),
                calls: 0,
            });
        e.start = e.start.min(at);
        e.end = e.end.max(at);
        e.calls += 1;
        if e.track.is_empty() {
            e.track.clone_from(&c.track);
        }
    }
    for (k, r) in reg {
        if r.end_ns < since_ns {
            continue;
        }
        let e = by.entry(k.clone()).or_insert_with(|| S {
            machine: machine.to_owned(),
            start: r.start_ns,
            end: r.end_ns,
            repo: r.repo.clone(),
            track: r.track.clone(),
            calls: 0,
        });
        if r.start_ns > 0 {
            e.start = e.start.min(r.start_ns);
        }
        e.end = e.end.max(r.end_ns);
    }
    by.into_iter()
        .map(|((harness, session), s)| {
            let r = reg.get(&(harness.clone(), session.clone()));
            let mut a = Attrs::default();
            a.s("gen_ai.conversation.id", session.as_str())
                .s("foremain.harness", harness.as_str())
                .s("vcs.repository.name", base_name(&s.repo))
                .s("foremain.track", s.track.as_str())
                .s("foremain.owner", r.map_or("", |r| r.owner.as_str()))
                .i("foremain.calls", Some(s.calls));
            Span {
                machine: s.machine,
                trace_id: trace_id(&harness, &session),
                span_id: session_span_id(&harness, &session),
                parent: None,
                name: "session".into(),
                kind: Kind::Internal,
                start_ns: s.start,
                end_ns: s.end,
                attrs: a,
                error: false,
            }
        })
        .collect()
}

/// A usage-limit notice seen in a transcript.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    /// When, Unix nanoseconds.
    pub ts_ns: u64,
    /// The limit's name (`5-hour`, `weekly`).
    pub limit: String,
    /// The session that saw it.
    pub session: String,
}

#[derive(Debug, Clone)]
struct Pending {
    line_start: usize,
    ts_ns: u64,
    name: String,
    call_id: String,
    session: String,
    agent: String,
    repo: String,
    track: String,
    class: &'static str,
    program: Option<&'static str>,
    hash: Option<String>,
    pr: Option<u64>,
}

/// Reads one Claude Code transcript line by line into tool-call spans and
/// limit notices. A tool call becomes a span when its result is read.
#[derive(Debug)]
pub struct Transcript {
    machine: String,
    subagent: Option<String>,
    pending: HashMap<String, Pending>,
    /// Finished tool-call spans.
    pub tools: Vec<Span>,
    /// Limit notices.
    pub notices: Vec<Notice>,
    offset: usize,
    last_ts: u64,
}

impl Transcript {
    /// A reader for one transcript on `machine`; `subagent` for a subagent's.
    pub fn new(machine: &str, subagent: Option<String>) -> Self {
        Self {
            machine: machine.to_owned(),
            subagent,
            pending: HashMap::new(),
            tools: Vec::new(),
            notices: Vec::new(),
            offset: 0,
            last_ts: 0,
        }
    }

    /// Bytes read so far up to which every tool call has its result: a
    /// reader that starts again there misses nothing.
    ///
    /// A tool call still without a result an hour after the newest line read
    /// (its session ended mid-call) no longer holds the reader back.
    pub fn resolved_to(&self) -> usize {
        let horizon = self.last_ts.saturating_sub(3_600 * 1_000_000_000);
        self.pending
            .values()
            .filter(|p| p.ts_ns >= horizon)
            .map(|p| p.line_start)
            .min()
            .unwrap_or(self.offset)
    }

    /// Read one line (without its newline); `len` is its length in bytes
    /// with the newline.
    pub fn line(&mut self, line: &str, len: usize) {
        let start = self.offset;
        self.offset += len;
        let is_assistant = line.contains("\"assistant\"");
        if !is_assistant && !line.contains("\"tool_result\"") {
            return;
        }
        let Ok(rec) = serde_json::from_str::<Value>(line) else {
            return;
        };
        let s = |o: &Value, k: &str| o.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
        let ts = parse_ns(&s(&rec, "timestamp")).unwrap_or(0);
        self.last_ts = self.last_ts.max(ts);
        let Some(msg) = rec.get("message") else {
            return;
        };
        let content = msg.get("content").and_then(Value::as_array);
        match rec.get("type").and_then(Value::as_str) {
            Some("assistant") => {
                if msg.get("model").and_then(Value::as_str) == Some("<synthetic>") {
                    let text = content
                        .and_then(|a| a.first())
                        .and_then(|c| c.get("text"))
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    if let Some((limit, _)) = crate::sessions::accounts::claude_limit_notice(text) {
                        self.notices.push(Notice {
                            ts_ns: ts,
                            limit,
                            session: s(&rec, "sessionId"),
                        });
                    }
                    return;
                }
                let (req, mid) = (s(&rec, "requestId"), s(msg, "id"));
                let call_id = if req.is_empty() {
                    mid
                } else {
                    format!("{req}/{mid}")
                };
                let agent = match (
                    &self.subagent,
                    rec.get("isSidechain").and_then(Value::as_bool),
                ) {
                    (Some(n), _) => format!("subagent:{n}"),
                    (None, Some(true)) => format!("subagent:{}", s(&rec, "agentId")),
                    _ => "main".into(),
                };
                let cwd = s(&rec, "cwd");
                let branch = s(&rec, "gitBranch");
                for c in content.into_iter().flatten() {
                    if c.get("type").and_then(Value::as_str) != Some("tool_use") {
                        continue;
                    }
                    let id = s(c, "id");
                    if id.is_empty() {
                        continue;
                    }
                    let name = s(c, "name");
                    let input = c.get("input").cloned().unwrap_or(Value::Null);
                    let class = Activity::of_message(&json!({"content": [c]})).name();
                    let cmd = input.get("command").and_then(Value::as_str);
                    let path = input
                        .get("file_path")
                        .or_else(|| input.get("notebook_path"))
                        .and_then(Value::as_str);
                    self.pending.insert(
                        id,
                        Pending {
                            line_start: start,
                            ts_ns: ts,
                            name,
                            call_id: call_id.clone(),
                            session: s(&rec, "sessionId"),
                            agent: agent.clone(),
                            repo: crate::usage::repo_of(&cwd),
                            track: branch.strip_prefix("track/").unwrap_or("").to_owned(),
                            class,
                            program: cmd.map(program),
                            hash: cmd.or(path).map(text_hash),
                            pr: cmd.and_then(pr_number),
                        },
                    );
                }
            }
            Some("user") => {
                for c in content.into_iter().flatten() {
                    if c.get("type").and_then(Value::as_str) != Some("tool_result") {
                        continue;
                    }
                    let Some(p) = self.pending.remove(&s(c, "tool_use_id")) else {
                        continue;
                    };
                    let error = c.get("is_error").and_then(Value::as_bool) == Some(true);
                    let id = s(c, "tool_use_id");
                    self.tools.push(self.tool_span(&p, &id, ts, error));
                }
            }
            _ => {}
        }
    }

    fn tool_span(&self, p: &Pending, id: &str, end: u64, error: bool) -> Span {
        let h = "claude-code";
        let mut a = Attrs::default();
        a.s("gen_ai.operation.name", "execute_tool")
            .s("gen_ai.tool.name", p.name.as_str())
            .s("gen_ai.tool.call.id", id)
            .s("gen_ai.conversation.id", p.session.as_str())
            .s("gen_ai.agent.name", p.agent.as_str())
            .s("foremain.harness", h);
        activity_attrs(&mut a, p.class);
        a.s("foremain.command.program", p.program.unwrap_or(""))
            .s("foremain.command.hash", p.hash.clone().unwrap_or_default())
            .i("foremain.pr.number", p.pr)
            .s("vcs.repository.name", base_name(&p.repo))
            .s("foremain.track", p.track.as_str());
        if error {
            a.s("error.type", "tool_error");
        }
        Span {
            machine: self.machine.clone(),
            trace_id: trace_id(h, &p.session),
            span_id: span_id(&["tool", h, &p.session, id]),
            parent: Some(call_span_id(h, &p.session, &p.call_id)),
            name: format!("execute_tool {}", p.name),
            kind: Kind::Internal,
            start_ns: p.ts_ns,
            end_ns: end.max(p.ts_ns),
            attrs: a,
            error,
        }
    }
}

/// One span per stretch a session waited at a usage limit: from a notice to
/// the session's next model call (the lane resumed, under the same or another
/// account), or `now_ns` when it has not resumed (`foremain.limit.open`).
/// Notices that end at the same call are one stretch, named by the first.
pub fn limit_spans(notices: &[(String, Notice)], calls: &[Call], now_ns: u64) -> Vec<Span> {
    let mut times: HashMap<&str, Vec<u64>> = HashMap::new();
    for c in calls {
        if let Some(t) = parse_ns(&c.ts) {
            times.entry(c.session.as_str()).or_default().push(t);
        }
    }
    for v in times.values_mut() {
        v.sort_unstable();
    }
    let mut sorted: Vec<&(String, Notice)> = notices.iter().collect();
    sorted.sort_by_key(|(_, n)| n.ts_ns);
    let mut seen: HashSet<(String, String, u64)> = HashSet::new();
    let mut out = Vec::new();
    for (machine, n) in sorted {
        let next = times.get(n.session.as_str()).and_then(|v| {
            let i = v.partition_point(|t| *t <= n.ts_ns);
            v.get(i).copied()
        });
        let (end, open) = next.map_or((now_ns.max(n.ts_ns), true), |t| (t, false));
        if !seen.insert((n.session.clone(), n.limit.clone(), end)) {
            continue;
        }
        let h = "claude-code";
        let mut a = Attrs::default();
        a.s("foremain.limit.name", n.limit.as_str())
            .b("foremain.limit.open", open)
            .s("gen_ai.conversation.id", n.session.as_str())
            .s("foremain.harness", h);
        out.push(Span {
            machine: machine.clone(),
            trace_id: trace_id(h, &n.session),
            span_id: span_id(&["limit", machine, &n.limit, &n.ts_ns.to_string()]),
            parent: Some(session_span_id(h, &n.session)),
            name: "usage_limit.wait".into(),
            kind: Kind::Internal,
            start_ns: n.ts_ns,
            end_ns: end,
            attrs: a,
            error: false,
        });
    }
    out
}

/// The activity class and program of a lens event's redacted tool text.
fn lens_tool(tool: &str) -> (&'static str, Option<&'static str>) {
    if let Some(cmd) = tool.strip_prefix("shell: ") {
        (Activity::of_shell(cmd).name(), Some(program(cmd)))
    } else if tool.starts_with("write(") || tool.starts_with("writes(") {
        ("edit", None)
    } else if let Some(name) = tool.strip_prefix("tool: ") {
        let m = json!({"content": [{"type": "tool_use", "name": name}]});
        (Activity::of_message(&m).name(), None)
    } else {
        ("unknown", None)
    }
}

/// A guard id from a refusal's detail (`<guard>: <what>`), kept only when it
/// looks like an id.
fn guard_of(detail: &str) -> &str {
    let id = detail.split(':').next().unwrap_or("").trim();
    let ok = !id.is_empty()
        && id.len() <= 40
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_' | '.'));
    if ok { id } else { "other" }
}

/// Input for one hook span.
#[derive(Debug, Clone, Default)]
pub struct HookEvent<'a> {
    /// Machine.
    pub machine: &'a str,
    /// Harness.
    pub harness: &'a str,
    /// Session.
    pub session: &'a str,
    /// Core event kind (`tool.before`, ...).
    pub kind: &'a str,
    /// `allow`, `deny`, `send-back`, `info`.
    pub decision: &'a str,
    /// The refusing guard's id.
    pub guard: &'a str,
    /// Activity class of the tool call, when the event has one.
    pub class: &'a str,
    /// Program of a shell command.
    pub program: Option<&'a str>,
    /// Hash of the command or path.
    pub hash: Option<&'a str>,
    /// When the hook started, Unix nanoseconds.
    pub start_ns: u64,
    /// The hook's run time, microseconds, when measured.
    pub latency_us: Option<u64>,
    /// Distinguishes events in the same nanosecond.
    pub seq: u64,
}

/// The span of one hook event.
pub fn hook_span(e: &HookEvent) -> Span {
    let mut a = Attrs::default();
    a.s("foremain.hook.event", e.kind)
        .s("foremain.hook.decision", e.decision)
        .s("foremain.guard", e.guard)
        .s("gen_ai.conversation.id", e.session)
        .s("foremain.harness", e.harness);
    if !e.class.is_empty() {
        activity_attrs(&mut a, e.class);
    }
    a.s("foremain.command.program", e.program.unwrap_or(""))
        .s("foremain.command.hash", e.hash.unwrap_or(""))
        .i("foremain.hook.latency_us", e.latency_us);
    Span {
        machine: e.machine.to_owned(),
        trace_id: trace_id(e.harness, e.session),
        span_id: span_id(&[
            "hook",
            e.harness,
            e.session,
            e.kind,
            &e.start_ns.to_string(),
            &e.seq.to_string(),
        ]),
        parent: Some(session_span_id(e.harness, e.session)),
        name: format!("hook {}", e.kind),
        kind: Kind::Internal,
        start_ns: e.start_ns,
        end_ns: e.start_ns + e.latency_us.unwrap_or(0) * 1000,
        attrs: a,
        error: false,
    }
}

/// Hook spans from one session's activity stream (no run times: the stream
/// does not record them).
pub fn lens_spans(text: &str, machine: &str, since_ns: u64) -> Vec<Span> {
    foremain_core::lens::parse_events(text)
        .iter()
        .enumerate()
        .filter(|(_, ev)| ns(ev.ts) >= since_ns)
        .map(|(i, ev)| {
            let (class, program) = ev.tool.as_deref().map_or(("", None), lens_tool);
            let guard = if ev.decision == "deny" {
                ev.detail.as_deref().map_or("other", guard_of)
            } else {
                ""
            };
            hook_span(&HookEvent {
                machine,
                harness: &ev.harness,
                session: &ev.session_id,
                kind: &ev.kind,
                decision: &ev.decision,
                guard,
                class,
                program,
                hash: None,
                start_ns: ns(ev.ts),
                latency_us: None,
                seq: i as u64,
            })
        })
        .collect()
}

/// Gauges from one bus health file: the daemon's age and each peer's.
pub fn bus_gauges(v: &Value, machine: &str, now: i64) -> Vec<Gauge> {
    let name = v.get("bus").and_then(Value::as_str).unwrap_or("?");
    let bus = match v.get("ns").and_then(Value::as_str) {
        Some(ns) if ns != "internal" && !ns.is_empty() => {
            format!("{name}@{}", ns.strip_prefix("shared/").unwrap_or(ns))
        }
        _ => name.to_owned(),
    };
    let mut out = Vec::new();
    let ts_ns = ns(now);
    if let Some(u) = v.get("updated").and_then(Value::as_i64) {
        let mut a = Attrs::default();
        a.s("foremain.bus", bus.as_str());
        #[allow(clippy::cast_precision_loss)]
        out.push(Gauge {
            machine: machine.to_owned(),
            name: "foremain.bus.daemon.age",
            unit: "s",
            ts_ns,
            value: (now - u) as f64,
            attrs: a,
        });
    }
    if let Some(peers) = v.get("peers").and_then(Value::as_object) {
        for (peer, p) in peers {
            let last = ["last_event", "last_canary"]
                .iter()
                .filter_map(|k| p.get(*k).and_then(Value::as_i64))
                .max();
            let Some(last) = last else { continue };
            let drift = p
                .get("drift")
                .is_some_and(|d| !d.is_null() && d != &Value::Bool(false));
            let mut a = Attrs::default();
            a.s("foremain.bus", bus.as_str())
                .s("foremain.bus.peer", peer.as_str())
                .b("foremain.bus.drift", drift);
            #[allow(clippy::cast_precision_loss)]
            out.push(Gauge {
                machine: machine.to_owned(),
                name: "foremain.bus.peer.age",
                unit: "s",
                ts_ns,
                value: (now - last) as f64,
                attrs: a,
            });
        }
    }
    out
}

/// The span of one bus hop (design 26.1, coordination). The trace is the
/// event's (an acknowledgement's, wherever it is relayed, is the
/// acknowledged event's), the post is
/// its root and every other hop its child, so a message's hops on every
/// machine and for every person form one trace. Identifiers and classes
/// only (26.2).
pub fn hop_span(h: &foremain_bus::hops::HopLine) -> Option<Span> {
    use foremain_bus::hops::Hop;
    let hop = h.hop?;
    if h.event_id.is_empty() {
        return None;
    }
    // An acknowledgement belongs to the acknowledged event's trace, at its
    // own hop and at every relay of it.
    let root = if (hop == Hop::Ack || h.topic == "ack") && !h.ref_id.is_empty() {
        h.ref_id.as_str()
    } else {
        h.event_id.as_str()
    };
    let (span_id, parent) = if hop == Hop::Post {
        (super::span::bus_post_span_id(root), None)
    } else {
        (
            span_id(&[
                "bus-hop",
                hop.word(),
                &h.event_id,
                &h.machine,
                &h.session,
                &h.ts_ns.to_string(),
            ]),
            Some(super::span::bus_post_span_id(root)),
        )
    };
    let mut a = Attrs::default();
    a.s("foremain.hop", hop.word())
        .s("foremain.hop.outcome", h.outcome.as_str())
        .s("foremain.hop.reason", h.reason.as_str())
        .s("foremain.party", h.party.as_str())
        .s("foremain.owner", h.owner.as_str())
        .s("foremain.bus", h.bus.as_str())
        .s("foremain.bus.ns", h.ns.as_str())
        .s("foremain.bus.topic", h.topic.as_str())
        .s("messaging.message.id", h.event_id.as_str())
        .s("foremain.bus.ref_id", h.ref_id.as_str())
        .s("foremain.bus.origin_party", h.origin_party.as_str())
        .s("foremain.bus.origin_owner", h.origin_owner.as_str())
        .s("gen_ai.conversation.id", h.session.as_str())
        .s("foremain.harness", h.harness.as_str());
    Some(Span {
        machine: h.machine.clone(),
        trace_id: super::span::bus_trace_id(root),
        span_id,
        parent,
        name: format!("bus {} {}", hop.word(), h.topic),
        kind: Kind::Internal,
        start_ns: h.ts_ns,
        end_ns: h.ts_ns,
        attrs: a,
        error: h.outcome == "refused",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_outside_the_list_are_other() {
        assert_eq!(program("cd /x && timeout 60 cargo test"), "cargo");
        assert_eq!(program("/usr/bin/git status"), "git");
        assert_eq!(program("./ops/scripts/deploy-thing.sh --now"), "other");
    }

    #[test]
    fn pr_numbers_come_from_gh_pr_and_urls() {
        assert_eq!(pr_number("gh pr checks 92 --watch"), Some(92));
        assert_eq!(
            pr_number("GH_TOKEN=x gh pr view 1442 --json state"),
            Some(1442)
        );
        assert_eq!(
            pr_number("until gh pr checks 7; do sleep 30; done"),
            Some(7)
        );
        assert_eq!(pr_number("gh pr list --limit 50"), None);
        assert_eq!(pr_number("open https://github.com/o/r/pull/31"), Some(31));
        assert_eq!(pr_number("gh run watch 123456789"), None);
    }

    #[test]
    fn guard_ids_are_kept_only_when_they_look_like_ids() {
        assert_eq!(guard_of("destructive-git: refused"), "destructive-git");
        assert_eq!(guard_of("Something with spaces: x"), "other");
    }

    #[test]
    fn a_tool_call_waits_for_its_result() {
        let use_line = r#"{"type":"assistant","timestamp":"2026-01-01T00:00:00.000Z","sessionId":"s","requestId":"r","cwd":"/w/repo","gitBranch":"track/t","message":{"id":"m","model":"x","content":[{"type":"tool_use","id":"tu","name":"Bash","input":{"command":"gh pr checks 5 --watch"}}]}}"#;
        let res_line = r#"{"type":"user","timestamp":"2026-01-01T00:01:00.000Z","sessionId":"s","message":{"content":[{"type":"tool_result","tool_use_id":"tu","is_error":true}]}}"#;
        let mut t = Transcript::new("m1", None);
        t.line(use_line, use_line.len() + 1);
        assert_eq!(t.tools.len(), 0);
        assert_eq!(t.resolved_to(), 0);
        t.line(res_line, res_line.len() + 1);
        assert_eq!(t.resolved_to(), use_line.len() + res_line.len() + 2);
        let s = &t.tools[0];
        assert_eq!(s.end_ns - s.start_ns, 60_000_000_000);
        assert!(s.error);
        assert_eq!(s.parent, Some(call_span_id("claude-code", "s", "r/m")));
        assert_eq!(
            s.attrs.get("foremain.activity"),
            Some(&super::super::span::Attr::Str("ci-poll".into()))
        );
    }
}
