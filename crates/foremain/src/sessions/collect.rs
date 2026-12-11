//! This computer's sessions, from every source (design 4.1 and 10):
//!
//! 1. Claude Code's own registry, `~/.claude/sessions/<pid>.json`, live by
//!    pid, with each transcript's tail for the last prompt and reply;
//! 2. `claude agents --json`, when `sessions.claude_agents` is on;
//! 3. foremAIn's session registry, for every other harness (Codex, pi,
//!    Hermes, ...), with the harness's transcript where a reader exists.

use foremain_adapters::{Harness, HarnessExt, TranscriptDir};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use foremain_adapters::transcripts::{self, Transcript};
use foremain_core::session::{SessionRecord, SessionState};
use foremain_core::session_view::{self, LabelFacts, Row};
use foremain_core::time::Timestamp;
use foremain_sys::fsx::mtime;
use serde_json::Value;

use super::ctx::{Ctx, account_name};

/// Bytes read from the end of a transcript for the last prompt and reply.
pub const TAIL_BYTES: u64 = 2_000_000;

/// A registry entry of another harness counts as live this long after its
/// last event, unless it closed (the registry has no process id).
pub const REGISTRY_LIVE_SECS: i64 = 12 * 3600;

/// A working entry whose last event is older than this is shown idle: its
/// session most likely died mid-turn.
pub const REGISTRY_WORKING_SECS: i64 = 600;

/// Read the tail of a transcript: `(text, partial)`.
pub fn read_tail(p: &Path, max: u64) -> Option<(String, bool)> {
    let mut f = fs::File::open(p).ok()?;
    let len = f.metadata().ok()?.len();
    let start = len.saturating_sub(max);
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut buf = Vec::new();
    f.take(max).read_to_end(&mut buf).ok()?;
    Some((String::from_utf8_lossy(&buf).into_owned(), start > 0))
}

/// `h`'s session files on this computer by session id: under the
/// transcript directory its spec names
/// ([`foremain_adapters::HarnessExt::transcript_dir`]) in
/// each of its configuration directories ([`Ctx::transcript_config_dirs`]),
/// the first found winning. Empty for a harness foremAIn has no reader for.
fn transcripts_of(ctx: &Ctx, h: Harness) -> BTreeMap<String, PathBuf> {
    fn walk(dir: &Path, t: &TranscriptDir, depth: u8, out: &mut BTreeMap<String, PathBuf>) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if depth < t.depth.1 && p.is_dir() {
                walk(&p, t, depth + 1, out);
            } else if depth >= t.depth.0
                && let Some(id) = p
                    .file_name()
                    .and_then(|n| n.to_str())
                    .and_then(t.session_id)
            {
                out.entry(id.to_owned()).or_insert(p);
            }
        }
    }
    let mut out = BTreeMap::new();
    let Some(t) = foremain_adapters::spec(h).transcript_dir else {
        return out;
    };
    for dir in ctx.transcript_config_dirs(h) {
        if let Some(root) = h.transcript_dir(&dir) {
            walk(&root, &t, 0, &mut out);
        }
    }
    out
}

/// Claude Code transcripts by session id: `<config dir>/projects/*/<id>.jsonl`
/// in every account's config directory ([`Ctx::claude_dirs`]).
pub fn claude_transcripts(ctx: &Ctx) -> BTreeMap<String, PathBuf> {
    transcripts_of(ctx, Harness::ClaudeCode)
}

/// Codex rollout files by session id, under `~/.codex/sessions/`.
pub fn codex_transcripts(ctx: &Ctx) -> BTreeMap<String, PathBuf> {
    transcripts_of(ctx, Harness::Codex)
}

/// pi session files by session id, under pi's agent directory
/// (`PI_CODING_AGENT_DIR`, else `~/.pi/agent`) `sessions/<slug>/`.
pub fn pi_transcripts(ctx: &Ctx) -> BTreeMap<String, PathBuf> {
    transcripts_of(ctx, Harness::Pi)
}

/// Session files by harness and session id, for the harnesses asked for.
#[derive(Debug, Default)]
pub struct Transcripts(BTreeMap<Harness, BTreeMap<String, PathBuf>>);

impl Transcripts {
    /// The session files of each of `harnesses` on this computer.
    pub fn find(ctx: &Ctx, harnesses: impl IntoIterator<Item = Harness>) -> Self {
        Self(
            harnesses
                .into_iter()
                .map(|h| (h, transcripts_of(ctx, h)))
                .collect(),
        )
    }

    /// The session files of every harness foremAIn has a reader for.
    pub fn all(ctx: &Ctx) -> Self {
        Self::find(ctx, Harness::ALL)
    }

    /// `h`'s session file for `session_id`.
    pub fn get(&self, h: Harness, session_id: &str) -> Option<&PathBuf> {
        self.0.get(&h)?.get(session_id)
    }

    /// The session file for `session_id` of the harness named `harness`;
    /// `None` for a name with no adapter.
    pub fn named(&self, harness: &str, session_id: &str) -> Option<&PathBuf> {
        Harness::parse(harness).and_then(|h| self.get(h, session_id))
    }
}

/// Read a transcript's tail with the harness's reader; nothing for a
/// harness foremAIn has no reader for (design 4.5), never another
/// harness's reader.
pub fn tail_of(harness: &str, p: &Path) -> Transcript {
    use foremain_adapters::TranscriptKind;
    let Some(kind) = Harness::parse(harness).and_then(Harness::transcript) else {
        return Transcript::default();
    };
    let Some((text, partial)) = read_tail(p, TAIL_BYTES) else {
        return Transcript::default();
    };
    match kind {
        TranscriptKind::Codex => transcripts::codex(&text),
        TranscriptKind::Pi => transcripts::pi(&text, partial),
        TranscriptKind::Claude => transcripts::claude(&text, partial),
    }
}

/// One entry of Claude Code's own registry.
#[derive(Debug, Clone, Default)]
pub struct ClaudeEntry {
    /// Session id.
    pub session_id: String,
    /// Process id.
    pub pid: Option<i64>,
    /// Working directory.
    pub cwd: String,
    /// Its name.
    pub name: Option<String>,
    /// `user` when a person set the name.
    pub name_source: Option<String>,
    /// `busy`, `waiting`, `idle`, `shell`.
    pub status: Option<String>,
    /// What it waits for.
    pub waiting_for: Option<String>,
    /// Last update, Unix milliseconds.
    pub updated_at: i64,
    /// The account whose config directory registered it.
    pub account: Option<String>,
}

fn entry_of(d: &Value) -> Option<ClaudeEntry> {
    let s = |k: &str| d.get(k).and_then(Value::as_str).map(str::to_owned);
    Some(ClaudeEntry {
        session_id: s("sessionId").filter(|x| !x.is_empty())?,
        pid: d.get("pid").and_then(Value::as_i64),
        cwd: s("cwd").unwrap_or_default(),
        name: s("name"),
        name_source: s("nameSource"),
        status: s("status"),
        waiting_for: s("waitingFor"),
        updated_at: d
            .get("updatedAt")
            .or_else(|| d.get("startedAt"))
            .and_then(Value::as_i64)
            .unwrap_or(0),
        account: None,
    })
}

/// Live entries of Claude Code's registry (and `claude agents --json`).
/// A registry shared by several config directories is read once. Each
/// session's account is the one named by its process's `CLAUDE_CONFIG_DIR`
/// (unset: `default`); when that environment cannot be read, the first
/// config directory whose registry holds the session.
///
/// An entry last written before this computer started is not live even when
/// its process id is: after a restart the id belongs to another process.
pub fn claude_live(ctx: &Ctx) -> BTreeMap<String, ClaudeEntry> {
    let mut out = BTreeMap::new();
    let mut registries = BTreeSet::new();
    let booted = ctx.probe.booted_ms();
    for (account, dir) in ctx.claude_dirs() {
        let reg = dir.join("sessions");
        if !registries.insert(fs::canonicalize(&reg).unwrap_or_else(|_| reg.clone())) {
            continue;
        }
        let Ok(rd) = fs::read_dir(&reg) else {
            continue;
        };
        let mut files: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .collect();
        files.sort();
        for p in files {
            let Some(mut e) = fs::read_to_string(&p)
                .ok()
                .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                .as_ref()
                .and_then(entry_of)
            else {
                continue;
            };
            let before_boot = booted.is_some_and(|b| e.updated_at > 0 && e.updated_at < b);
            if let Some(pid) = e.pid.filter(|pid| !before_boot && ctx.probe.alive(*pid))
                && !out.contains_key(&e.session_id)
            {
                e.account = Some(match ctx.probe.config_dir(pid) {
                    Some(d) if d.is_empty() => "default".to_owned(),
                    Some(d) => account_name(Path::new(&d), &ctx.home),
                    None => account.clone(),
                });
                out.insert(e.session_id.clone(), e);
            }
        }
    }
    if ctx.config.claude_agents
        && let Some(text) = ctx.probe.claude_agents()
        && let Ok(Value::Array(list)) = serde_json::from_str::<Value>(&text)
    {
        for d in &list {
            if let Some(e) = entry_of(d)
                && e.pid.is_none_or(|pid| ctx.probe.alive(pid))
            {
                out.entry(e.session_id.clone()).or_insert(e);
            }
        }
    }
    out
}

/// The host app that started a session (`t3code`), from its foremAIn
/// registry entry's `native.host`, which the hooks write (design 5.3).
fn host_of(ctx: &Ctx, harness: &str, session_id: &str) -> Option<String> {
    let name = foremain_core::session::file_name(harness, session_id)?;
    let rec: SessionRecord =
        serde_json::from_slice(&fs::read(ctx.registry().join(name)).ok()?).ok()?;
    rec.native.get("host").cloned()
}

/// The label `top` shows, with the host app that started the session.
fn with_host(label: String, host: Option<&str>) -> String {
    match host {
        Some(h) => format!("{label} · {h}"),
        None => label,
    }
}

/// foremAIn registry entries of harnesses other than Claude Code that are
/// still live: not closed, an event within [`REGISTRY_LIVE_SECS`].
pub fn registry_live(ctx: &Ctx) -> Vec<SessionRecord> {
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(ctx.registry()) else {
        return out;
    };
    let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    files.sort();
    for p in files {
        if p.extension().is_none_or(|x| x != "json") {
            continue;
        }
        let Some(rec) = fs::read(&p)
            .ok()
            .and_then(|b| serde_json::from_slice::<SessionRecord>(&b).ok())
        else {
            continue;
        };
        let last = foremain_core::session::parse_rfc3339(&rec.last_activity).unwrap_or(0);
        if rec.harness != "claude-code"
            && rec.state != SessionState::Closed
            && ctx.now - last <= REGISTRY_LIVE_SECS
        {
            out.push(rec);
        }
    }
    out
}

/// The branch checked out in `dir` when `dir` is in a linked worktree (its
/// `.git` file names its git folder, whose `HEAD` names the branch). None in
/// a main checkout: sessions share one, so its branch is no session's own.
pub fn worktree_branch(dir: &Path) -> Option<String> {
    let top = dir.ancestors().find(|d| d.join(".git").exists())?;
    let t = fs::read_to_string(top.join(".git")).ok()?;
    let g = PathBuf::from(t.trim().strip_prefix("gitdir:")?.trim());
    let git = if g.is_absolute() { g } else { top.join(g) };
    let head = fs::read_to_string(git.join("HEAD")).ok()?;
    head.trim()
        .strip_prefix("ref: refs/heads/")
        .map(str::to_owned)
}

/// The ledger entries and open asks of this computer's sessions, by
/// session id, for what each waits on (design 27.4).
struct Declared {
    entries: BTreeMap<String, foremain_core::continuity::Entry>,
    asks: BTreeMap<String, Vec<String>>,
}

impl Declared {
    fn read(ctx: &Ctx) -> Declared {
        let entries = super::ledger::load_all(ctx)
            .into_iter()
            .map(|e| (e.session_id.clone(), e))
            .collect();
        let mut asks: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut skipped = Vec::new();
        for l in super::asks::load_all(&ctx.asks(), &super::lens_asks(ctx), &mut skipped) {
            if l.ask.status == foremain_core::ask::AskStatus::Open {
                asks.entry(l.ask.session_id.clone())
                    .or_default()
                    .push(l.ask.title);
            }
        }
        Declared { entries, asks }
    }

    /// What `sid` waits on, from its transcript's open work and what it
    /// declared, and the open work it holds.
    fn waits(
        &self,
        sid: &str,
        t: &Transcript,
        cwd: &str,
        now: i64,
    ) -> (Vec<session_view::Wait>, Option<String>) {
        use transcripts::PendingKind;
        let mut w: Vec<session_view::Wait> = t
            .pending
            .iter()
            .map(|p| {
                let kind = match p.kind {
                    PendingKind::Task => "task",
                    PendingKind::Monitor => "monitor",
                    PendingKind::Wake => "wake",
                };
                session_view::started_wait(kind, &p.what, p.until, now)
            })
            .collect();
        let (more, holds) = session_view::declared(
            self.entries.get(sid),
            self.asks.get(sid).map_or(&[][..], Vec::as_slice),
            cwd,
            worktree_branch(Path::new(cwd)).as_deref(),
        );
        w.extend(more);
        (w, holds)
    }
}

/// Every session on this computer, as `top` shows them.
#[allow(clippy::similar_names, clippy::too_many_lines)]
pub fn snapshot(ctx: &Ctx) -> Vec<Row> {
    let declared = Declared::read(ctx);
    let names = ctx.tab_names();
    let stats = ctx.probe.stats();
    let tx = Transcripts::all(ctx);
    let mut rows = Vec::new();
    for (sid, e) in claude_live(ctx) {
        let path = tx.get(Harness::ClaudeCode, &sid);
        let t = path.map_or_default(|p| tail_of("claude-code", p));
        let active = path
            .and_then(|p| mtime(p))
            .unwrap_or_else(|| e.updated_at.div_euclid(1000));
        let tab = names.get(&sid).cloned();
        let (label, named) = session_view::label(&LabelFacts {
            tab_name: tab.as_deref(),
            name: e.name.as_deref(),
            name_from_user: e.name_source.as_deref() == Some("user"),
            title: t.title.as_deref(),
            cwd: &e.cwd,
            last_prompt: &t.last_prompt,
        });
        let spoke = if t.spoke > 0 { t.spoke } else { active };
        let state =
            session_view::classify(e.status.as_deref(), ctx.now, active, spoke, &t.last_said);
        let (cpu, rss) = e
            .pid
            .and_then(|p| stats.get(&p).copied())
            .unwrap_or((0.0, 0));
        let (waits, holds) = declared.waits(&sid, &t, &e.cwd, ctx.now);
        let label = with_host(label, host_of(ctx, "claude-code", &sid).as_deref());
        rows.push(Row {
            machine: ctx.machine.clone(),
            harness: "claude-code".into(),
            session_id: sid,
            label,
            state,
            named,
            cwd: e.cwd,
            repo: None,
            active,
            spoke,
            last_prompt: session_view::clip(&t.last_prompt, 400).to_owned(),
            last_said: session_view::clip(&t.last_said, 1200).to_owned(),
            pid: e.pid,
            cpu,
            rss,
            waiting_for: e.waiting_for,
            account: e.account,
            tab,
            note: None,
            waits,
            holds,
        });
    }
    for rec in registry_live(ctx) {
        let last = foremain_core::session::parse_rfc3339(&rec.last_activity).unwrap_or(0);
        let path = tx.named(&rec.harness, &rec.session_id);
        let t = path.map_or_default(|p| tail_of(&rec.harness, p));
        let active = path.and_then(|p| mtime(p)).unwrap_or(0).max(last);
        let status = match rec.state {
            SessionState::Working if ctx.now - last <= REGISTRY_WORKING_SECS => "busy",
            _ => "idle",
        };
        let cwd = rec
            .worktree
            .clone()
            .or_else(|| rec.repo.clone())
            .or_else(|| t.first_cwd.clone())
            .unwrap_or_default();
        let tab = names.get(&rec.session_id).cloned();
        let (label, named) = session_view::label(&LabelFacts {
            tab_name: tab.as_deref(),
            name: rec.track.as_deref(),
            name_from_user: false,
            title: t.title.as_deref(),
            cwd: &cwd,
            last_prompt: &t.last_prompt,
        });
        let spoke = if t.spoke > 0 { t.spoke } else { last };
        let (waits, holds) = declared.waits(&rec.session_id, &t, &cwd, ctx.now);
        let label = with_host(label, rec.native.get("host").map(String::as_str));
        rows.push(Row {
            machine: ctx.machine.clone(),
            harness: rec.harness.clone(),
            session_id: rec.session_id.clone(),
            label,
            state: session_view::classify(Some(status), ctx.now, active, spoke, &t.last_said),
            named,
            cwd,
            repo: rec.repo.clone(),
            active,
            spoke,
            last_prompt: session_view::clip(&t.last_prompt, 400).to_owned(),
            last_said: session_view::clip(&t.last_said, 1200).to_owned(),
            pid: None,
            cpu: 0.0,
            rss: 0,
            waiting_for: None,
            account: Harness::parse(&rec.harness)
                .and_then(HarnessExt::session_account)
                .map(str::to_owned),
            tab,
            note: None,
            waits,
            holds,
        });
    }
    rows
}

/// Parse an ISO timestamp to Unix seconds (0 when it does not parse).
pub fn iso_secs(s: Option<&str>) -> i64 {
    s.and_then(Timestamp::parse).map_or(0, |t| t.unix)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branch_from_head_only_in_a_linked_worktree() {
        let d = tempfile::tempdir().unwrap();
        let main = d.path().join("repo");
        fs::create_dir_all(main.join(".git/worktrees/wt")).unwrap();
        fs::create_dir_all(main.join("sub")).unwrap();
        fs::write(main.join(".git/HEAD"), "ref: refs/heads/track/y\n").unwrap();
        assert_eq!(
            worktree_branch(&main.join("sub")),
            None,
            "a main checkout's branch is no session's own"
        );
        let wt = d.path().join("wt");
        fs::create_dir_all(wt.join("sub")).unwrap();
        fs::write(
            wt.join(".git"),
            format!("gitdir: {}\n", main.join(".git/worktrees/wt").display()),
        )
        .unwrap();
        fs::write(
            main.join(".git/worktrees/wt/HEAD"),
            "ref: refs/heads/track/x\n",
        )
        .unwrap();
        assert_eq!(worktree_branch(&wt.join("sub")).as_deref(), Some("track/x"));
        fs::write(main.join(".git/worktrees/wt/HEAD"), "0123abcd\n").unwrap();
        assert_eq!(worktree_branch(&wt), None, "detached");
        assert_eq!(worktree_branch(&d.path().join("elsewhere")), None);
    }

    struct Booted(i64);
    impl crate::sessions::ctx::Probe for Booted {
        fn alive(&self, _: i64) -> bool {
            true
        }
        fn stats(&self) -> BTreeMap<i64, (f64, u64)> {
            BTreeMap::new()
        }
        fn command_lines(&self) -> String {
            String::new()
        }
        fn claude_agents(&self) -> Option<String> {
            None
        }
        fn booted_ms(&self) -> Option<i64> {
            Some(self.0)
        }
        fn config_dir(&self, _: i64) -> Option<String> {
            None
        }
    }

    /// After a restart a registry file's process id can belong to another
    /// process; an entry written before the boot is not live.
    #[test]
    fn a_registry_entry_from_before_the_boot_is_not_live() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().to_path_buf();
        let reg = home.join(".claude/sessions");
        fs::create_dir_all(&reg).unwrap();
        fs::write(
            reg.join("100.json"),
            r#"{"pid":100,"sessionId":"before","cwd":"/w","startedAt":1000}"#,
        )
        .unwrap();
        fs::write(
            reg.join("200.json"),
            r#"{"pid":200,"sessionId":"after","cwd":"/w","startedAt":1000,"updatedAt":5000}"#,
        )
        .unwrap();
        let ctx = Ctx {
            home: home.clone(),
            state: home.join("state"),
            env: foremain_bus::Env::from_pairs([("HOME", home.display().to_string())]),
            now: 6,
            machine: "host-a".into(),
            config: crate::sessions::ctx::SessionsConfig::default(),
            probe: Box::new(Booted(4000)),
            user_config: std::sync::OnceLock::new(),
        };
        let live: Vec<String> = claude_live(&ctx).into_keys().collect();
        assert_eq!(live, ["after"]);
    }

    /// Each harness's session files are found at the depth it writes them,
    /// in each of its configuration directories, the first found winning.
    #[test]
    fn transcripts_are_found_where_each_harness_writes_them() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().to_path_buf();
        let codex_id = "0193a1b2-c3d4-7e8f-9a0b-1c2d3e4f5a6b";
        let files = [
            ".claude/projects/p/s1.jsonl".to_owned(),
            ".claude/projects/top.jsonl".to_owned(),
            ".claude/projects/p/deeper/s2.jsonl".to_owned(),
            ".claude/projects/p/notes.txt".to_owned(),
            ".claude-acct-b/projects/q/s1.jsonl".to_owned(),
            ".claude-acct-b/projects/q/s3.jsonl".to_owned(),
            format!(".codex/sessions/2026/12/01/rollout-2026-12-01T10-00-00-{codex_id}.jsonl"),
            ".pi/agent/sessions/slug/2026-11-12T10-00-00-000Z_0198abcd-1111.jsonl".to_owned(),
            ".pi/agent/sessions/top_0198abcd-2222.jsonl".to_owned(),
        ];
        for f in &files {
            let p = home.join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, "{}\n").unwrap();
        }
        let ctx = Ctx {
            home: home.clone(),
            state: home.join("state"),
            env: foremain_bus::Env::from_pairs([("HOME", home.display().to_string())]),
            now: 0,
            machine: "host-a".into(),
            config: crate::sessions::ctx::SessionsConfig::default(),
            probe: Box::new(Booted(0)),
            user_config: std::sync::OnceLock::new(),
        };
        let claude = claude_transcripts(&ctx);
        assert_eq!(claude.keys().collect::<Vec<_>>(), ["s1", "s3"]);
        assert_eq!(claude["s1"], home.join(".claude/projects/p/s1.jsonl"));
        let codex = codex_transcripts(&ctx);
        assert_eq!(codex.keys().collect::<Vec<_>>(), [codex_id]);
        let pi = pi_transcripts(&ctx);
        assert_eq!(pi.keys().collect::<Vec<_>>(), ["0198abcd-1111"]);

        let tx = Transcripts::all(&ctx);
        assert!(tx.named("codex", codex_id).is_some());
        assert!(tx.named("pi", "0198abcd-1111").is_some());
        assert!(tx.get(Harness::ClaudeCode, "s3").is_some());
        assert_eq!(tx.named("codex", "s1"), None);
        assert_eq!(tx.named("gemini", "s1"), None);
        assert_eq!(tx.named("nonsense", "s1"), None);
        let only_claude = Transcripts::find(&ctx, [Harness::ClaudeCode]);
        assert_eq!(only_claude.named("codex", codex_id), None);
    }

    /// A harness with no reader gets nothing, never another harness's
    /// reading of its file.
    #[test]
    fn only_harnesses_with_a_reader_read_their_transcript() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("t.jsonl");
        fs::write(
            &p,
            "{\"type\":\"user\",\"message\":{\"content\":\"hello there\"},\"cwd\":\"/w\"}\n",
        )
        .unwrap();
        assert_eq!(tail_of("claude-code", &p).last_prompt, "hello there");
        for h in ["gemini", "antigravity", "hermes", "cursor", "nonsense"] {
            assert_eq!(tail_of(h, &p), Transcript::default(), "{h}");
        }
    }
}
