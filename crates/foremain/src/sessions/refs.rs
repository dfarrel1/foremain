//! Session references across harnesses and computers (design 4.5):
//! `foremain sessions resolve <ref>` and `foremain sessions context <ref>`.
//!
//! A reference is `<harness>:<id>` (an id prefix after the colon is fine),
//! a bare id prefix, a tab name, or `track:<name>`. It is matched against
//! this computer's session registry and, with `--hosts`, the sessions other
//! computers report through `foremain top --json`. An ambiguous reference
//! lists the candidates and refuses.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use foremain_core::session::SessionRecord;
use serde::Serialize;

use super::collect;
use super::ctx::Ctx;

/// One session a reference can name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Entry {
    /// The computer it runs on.
    pub machine: String,
    /// Its harness.
    pub harness: String,
    /// The harness's session id.
    pub session_id: String,
    /// Its tab name, when one was recorded.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// The repository's main worktree.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub repo: String,
    /// The worktree it works in.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub worktree: String,
    /// Its track, from a `track/<name>` branch.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub track: String,
    /// Registry state (or the live view's state for another computer).
    pub state: String,
    /// Its transcript on this computer, when the harness's reader finds one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transcript: Option<PathBuf>,
}

impl Entry {
    /// `<harness>:<id>`.
    pub fn reference(&self) -> String {
        format!("{}:{}", self.harness, self.session_id)
    }

    /// The command that reopens it on its computer.
    pub fn reopen(&self) -> String {
        format!("foremain sessions open '{}'", self.reference())
    }
}

/// Every session in this computer's registry, with transcripts.
pub fn local(ctx: &Ctx) -> Vec<Entry> {
    let claude = collect::claude_transcripts(ctx);
    let codex = collect::codex_transcripts(ctx);
    let Ok(rd) = fs::read_dir(ctx.state.join("sessions")) else {
        return Vec::new();
    };
    let mut out: Vec<Entry> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .filter_map(|p| fs::read(&p).ok())
        .filter_map(|b| serde_json::from_slice::<SessionRecord>(&b).ok())
        .map(|r| {
            let transcript = match r.harness.as_str() {
                "claude-code" => claude.get(&r.session_id).cloned(),
                "codex" => codex.get(&r.session_id).cloned(),
                _ => None,
            };
            let state = serde_json::to_value(r.state)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_default();
            Entry {
                machine: ctx.machine.clone(),
                harness: r.harness,
                session_id: r.session_id,
                name: String::new(),
                repo: r.repo.unwrap_or_default(),
                worktree: r.worktree.unwrap_or_default(),
                track: r.track.unwrap_or_default(),
                state,
                transcript,
            }
        })
        .collect();
    let names = ctx.tab_names();
    for e in &mut out {
        if let Some(n) = names.get(&e.session_id) {
            e.name.clone_from(n);
        }
    }
    out
}

/// Sessions other computers report (`foremain top --json` over SSH).
pub fn remote(ctx: &Ctx) -> Vec<Entry> {
    let cmd = ctx
        .config
        .remote_cmd
        .clone()
        .unwrap_or_else(|| "foremain top --json".into());
    let mut out = Vec::new();
    for host in &ctx.config.machines {
        let o = foremain_git::run(
            "ssh",
            [
                "-o",
                "BatchMode=yes",
                "-o",
                "ConnectTimeout=5",
                host.as_str(),
                cmd.as_str(),
            ],
            None,
            Duration::from_secs(20),
        );
        let foremain_git::Outcome::Success(o) = o else {
            continue;
        };
        let Ok(rows) = foremain_core::session_view::parse_remote(&o.stdout, ctx.now) else {
            continue;
        };
        out.extend(rows.into_iter().map(|r| Entry {
            machine: if r.machine.is_empty() {
                host.clone()
            } else {
                r.machine
            },
            harness: r.harness,
            session_id: r.session_id,
            name: if r.named { r.label } else { String::new() },
            repo: r.repo.unwrap_or_default(),
            worktree: r.cwd,
            track: String::new(),
            state: format!("{:?}", r.state).to_lowercase(),
            transcript: None,
        }));
    }
    out
}

/// The entries `reference` names.
pub fn matches<'a>(all: &'a [Entry], reference: &str) -> Vec<&'a Entry> {
    let r = reference.trim();
    if r.is_empty() {
        return Vec::new();
    }
    if let Some(track) = r.strip_prefix("track:") {
        return all.iter().filter(|e| e.track == track).collect();
    }
    if let Some((h, id)) = r.split_once(':')
        && all.iter().any(|e| e.harness == h)
    {
        if id.is_empty() {
            return Vec::new();
        }
        return all
            .iter()
            .filter(|e| e.harness == h && e.session_id.starts_with(id))
            .collect();
    }
    // An exact id or tab name wins over a prefix.
    let exact: Vec<&Entry> = all
        .iter()
        .filter(|e| e.session_id == r || (!e.name.is_empty() && e.name == r))
        .collect();
    if !exact.is_empty() {
        return exact;
    }
    all.iter().filter(|e| e.session_id.starts_with(r)).collect()
}

/// Resolve to exactly one entry, or say why not.
pub fn resolve<'a>(all: &'a [Entry], reference: &str) -> Result<&'a Entry, String> {
    let m = matches(all, reference);
    match m.as_slice() {
        [one] => Ok(one),
        [] => Err(format!(
            "no session matches {reference:?}\nfix: foremain top lists sessions; a reference is <harness>:<id>, an id prefix, a tab name or track:<name> (add --hosts for other computers)"
        )),
        many => Err(format!(
            "{reference:?} matches {} sessions; name one:\n{}",
            many.len(),
            many.iter()
                .map(|e| format!("  {}  on {}  {}", e.reference(), e.machine, e.worktree))
                .collect::<Vec<_>>()
                .join("\n")
        )),
    }
}

/// The text form of one resolved entry.
pub fn describe(e: &Entry) -> String {
    let mut s = format!(
        "session   {}\ncomputer  {}\nstate     {}\n",
        e.reference(),
        e.machine,
        e.state
    );
    for (k, v) in [
        ("name", &e.name),
        ("repo", &e.repo),
        ("worktree", &e.worktree),
        ("track", &e.track),
    ] {
        if !v.is_empty() {
            s.push_str(&format!("{k:<9} {v}\n"));
        }
    }
    if let Some(t) = &e.transcript {
        s.push_str(&format!("transcript {}\n", t.display()));
    }
    s.push_str(&format!("reopen    {}\n", e.reopen()));
    s
}

fn redact(s: &str) -> String {
    foremain_core::lens::redact(s)
}

/// A harness-neutral handoff packet for `e`: where it works, its last
/// exchange, what its worktree changed, its open asks and its recent bus
/// lines, all redacted. Another session of any harness reads it as text.
pub fn context(ctx: &Ctx, e: &Entry) -> String {
    let mut out = format!(
        "Handoff packet for {} on {} (redacted; read it, do not resume the other harness's transcript)\n\n",
        e.reference(),
        e.machine
    );
    out.push_str(&describe(e));
    if let Some(t) = &e.transcript {
        let tr = collect::tail_of(&e.harness, t);
        out.push_str(&format!("\n## Last exchange ({} prompts)\n", tr.prompts));
        if !tr.last_prompt.is_empty() {
            out.push_str(&format!("person: {}\n", redact(&tr.last_prompt)));
        }
        if !tr.last_said.is_empty() {
            out.push_str(&format!("agent: {}\n", redact(&tr.last_said)));
        }
    } else if e.machine == ctx.machine {
        out.push_str("\n## Last exchange\nno transcript reader for this harness yet\n");
    } else {
        out.push_str(&format!(
            "\n## Last exchange\non another computer: run `foremain sessions context {}` there\n",
            e.reference()
        ));
    }
    let wt = Path::new(&e.worktree);
    if e.machine == ctx.machine && wt.is_dir() {
        let git = |args: &[&str]| match foremain_git::git(args, Some(wt), Duration::from_secs(10)) {
            foremain_git::Outcome::Success(o) => o.stdout,
            _ => String::new(),
        };
        let branch = git(&["symbolic-ref", "--short", "-q", "HEAD"]);
        let stat = git(&["diff", "--stat", "HEAD"]);
        let status = git(&["status", "--short"]);
        out.push_str(&format!("\n## Worktree\nbranch: {}\n", branch.trim()));
        out.push_str(&format!(
            "uncommitted: {} path(s)\n",
            status.lines().filter(|l| !l.trim().is_empty()).count()
        ));
        if !stat.trim().is_empty() {
            out.push_str(&redact_lines(&stat, 30));
        }
    }
    let mut skipped = Vec::new();
    let asks: Vec<String> =
        super::asks::load_all(&ctx.asks(), &super::lens_asks(ctx), &mut skipped)
            .into_iter()
            .map(|l| l.ask)
            .filter(|a| {
                a.session_id == e.session_id && a.status == foremain_core::ask::AskStatus::Open
            })
            .map(|a| format!("- {} ({})", redact(&a.title), a.id))
            .collect();
    out.push_str("\n## Open asks\n");
    out.push_str(&if asks.is_empty() {
        "none\n".to_owned()
    } else {
        asks.join("\n") + "\n"
    });
    out.push_str("\n## Recent bus lines from this session\n");
    out.push_str(&bus_lines(ctx, e));
    out
}

fn redact_lines(s: &str, max: usize) -> String {
    let mut out = String::new();
    for l in s.lines().take(max) {
        out.push_str(&redact(l));
        out.push('\n');
    }
    out
}

fn bus_lines(ctx: &Ctx, e: &Entry) -> String {
    let dir = if e.worktree.is_empty() {
        ctx.home.clone()
    } else {
        PathBuf::from(&e.worktree)
    };
    let Ok(opened) = foremain_bus::ops::open(&ctx.env, &dir, None) else {
        return "no bus\n".into();
    };
    let ns = foremain_core::bus::INTERNAL;
    let size = opened.bus.size(ns).unwrap_or(0);
    let recs = opened
        .bus
        .read(ns, size.saturating_sub(256 * 1024))
        .map_or_default(|(r, _)| r);
    let lines: Vec<String> = recs
        .iter()
        .rev()
        .filter(|r| r.event.session_id == e.session_id && r.event.topic != "session")
        .take(10)
        .map(|r| {
            format!(
                "- {} {}: {}",
                r.event.ts,
                r.event.level,
                redact(&r.event.msg)
            )
        })
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    if lines.is_empty() {
        "none\n".into()
    } else {
        lines.join("\n") + "\n"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(h: &str, id: &str, name: &str, track: &str) -> Entry {
        Entry {
            machine: "host-a".into(),
            harness: h.into(),
            session_id: id.into(),
            name: name.into(),
            track: track.into(),
            state: "working".into(),
            ..Entry::default()
        }
    }

    #[test]
    fn references_resolve_or_refuse_when_ambiguous() {
        let all = vec![
            e("claude-code", "abc123", "api", "billing"),
            e("codex", "abd999", "", "billing"),
            e("gemini", "zz1", "docs", ""),
        ];
        assert_eq!(resolve(&all, "codex:abd").unwrap().session_id, "abd999");
        assert_eq!(resolve(&all, "abc").unwrap().harness, "claude-code");
        assert_eq!(resolve(&all, "docs").unwrap().session_id, "zz1");
        assert_eq!(resolve(&all, "zz1").unwrap().harness, "gemini");
        let amb = resolve(&all, "ab").unwrap_err();
        assert!(
            amb.contains("matches 2 sessions") && amb.contains("codex:abd999"),
            "{amb}"
        );
        assert!(
            resolve(&all, "track:billing").is_err(),
            "two sessions on the track"
        );
        assert!(
            resolve(&all, "track:none")
                .unwrap_err()
                .contains("no session matches")
        );
        assert!(resolve(&all, "").is_err());
        assert_eq!(matches(&all, "track:billing").len(), 2);
        // A colon in a tab name is not a harness.
        let all = vec![e("claude-code", "x1", "fix:login", "")];
        assert_eq!(resolve(&all, "fix:login").unwrap().session_id, "x1");
    }

    #[test]
    fn describe_names_the_reopen_command() {
        let mut x = e("claude-code", "abc123", "api", "billing");
        x.worktree = "/w".into();
        let d = describe(&x);
        assert!(d.contains("session   claude-code:abc123"), "{d}");
        assert!(d.contains("track     billing"), "{d}");
        assert!(
            d.contains("reopen    foremain sessions open 'claude-code:abc123'"),
            "{d}"
        );
    }
}
