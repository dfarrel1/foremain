# Session fixtures (phase 6 parity)

`home/` is a home directory with Claude Code's session registry (`.claude/sessions/<pid>.json`), transcripts (`.claude/projects/<dir>/<id>.jsonl`), tab names, Codex rollout files (`.codex/sessions/...`) and one foremAIn registry entry for a live Codex session (`state/foremain/sessions/`). The file shapes are those Claude Code 2.1 and Codex CLI 0.167 write; the content is synthetic.

`home/fixture.json` holds the fixed clock (`now`), the pids that count as running (`alive`) and each transcript's modification time (`mtimes`). Tests copy `home/` to a temporary directory and set those times before reading it.

| Session | What it covers |
|---|---|
| `...0001` | Working (registry `busy`); a person named it; sidechain, meta, tool-result, `/clear` and "being continued" lines are not prompts |
| `...0002` | Waiting on a permission: needs a person; automatic name, so the label is the last prompt |
| `...0003` | Idle; named by a tab name |
| `...0004` | Idle for 3 hours, unnamed: folds |
| `...0005` | Registry `shell`, a hook write 20 s ago, no exchange for 2 hours: not working |
| `...0006` | Last reply says it hit a usage limit: stopped |
| `...0007` | In a worktree, writing now and spoke a minute ago: working; labelled by the worktree |
| `...0008` | Process gone, finished, `acceptEdits` recorded: found by scan |
| `...0009` | Transcript only, `bypassPermissions`, a custom title: found by scan |
| `...0010` | Older than a day: not found by scan |
| `...0011` | Too small for scan; no permission mode recorded |
| `999.json` | A registry file that is not JSON: skipped |
| Codex `0193a1b2-c3d4-...` | Live, from foremAIn's registry: shown by `top` |
| Codex `0193a1b2-dead-...` | Dead: found by scan; reopened with its approval and sandbox policy |

`golden/` is what today's `session-top` and `session-recover` report over `home/` with the same clock and process table: `top.json` (`session-top --json`, selected fields), `scan.json` (`session-recover scan --json`) and `open.json` (the resume line and directory of each launcher `session-recover open` writes, for every combination of `--skip-permissions` and kick). Today's tools read only Claude Code, so the Codex rows are checked by the tests directly.

## Regenerating

Both scripts below run outside the tree (`python3`, no dependencies). `make_fixtures.py <out>` writes `home/`; `make_golden.py <home> <directory holding today's session-top and session-recover> <out>` loads the two tools as modules, fixes `time.time`, the live-pid check, the computer name and the process listing, and writes `golden/`.

```python
"""Write the phase 6 session fixtures (synthetic content, real shapes)."""
import json, os, sys, datetime
OUT = sys.argv[1]
NOW = 1_800_000_000
W = "/srv/src/example.com/acme/widgets"
G = "/srv/src/example.com/acme/gadgets"
def iso(t): return datetime.datetime.fromtimestamp(t, datetime.UTC).strftime("%Y-%m-%dT%H:%M:%S.000Z")
def enc(p): return "".join(c if c.isalnum() else "-" for c in p)
sid = lambda n: f"aaaaaaaa-0000-4000-8000-{n:012d}"
mt = {}
def w(rel, text, mtime=None):
    p = os.path.join(OUT, rel); os.makedirs(os.path.dirname(p), exist_ok=True)
    open(p, "w").write(text)
    if mtime is not None: mt[rel] = mtime
def first(s, mode="default"): return json.dumps({"type": "permission-mode", "permissionMode": mode, "sessionId": s})
def user(s, text, t, cwd, mode=None, **kw):
    d = {"parentUuid": None, "isSidechain": False, "type": "user", "message": {"role": "user", "content": text},
         "uuid": f"u-{t}", "timestamp": iso(t), "cwd": cwd, "sessionId": s, "version": "2.1.332", "gitBranch": "main"}
    if mode: d["permissionMode"] = mode
    d.update(kw); return json.dumps(d)
def asst(s, text, t, cwd):
    return json.dumps({"parentUuid": f"u-{t}", "isSidechain": False, "type": "assistant", "timestamp": iso(t), "cwd": cwd, "sessionId": s,
        "message": {"id": f"msg_{t}", "type": "message", "role": "assistant", "model": "claude-x",
                    "content": [{"type": "thinking", "thinking": "...", "signature": "x"}, {"type": "text", "text": text}]}, "uuid": f"a-{t}"})
def tool_use(s, t, cwd):
    return json.dumps({"type": "assistant", "isSidechain": False, "timestamp": iso(t), "cwd": cwd, "sessionId": s,
        "message": {"role": "assistant", "content": [{"type": "tool_use", "id": "toolu_1", "name": "Bash", "input": {"command": "cargo test"}}]}})
def tool_result(s, t, cwd):
    return json.dumps({"type": "user", "isSidechain": False, "timestamp": iso(t), "cwd": cwd, "sessionId": s,
        "message": {"role": "user", "content": [{"type": "tool_result", "tool_use_id": "toolu_1", "content": "ok"}]}})
def reg(pid, s, cwd, status, name, source="derived", **kw):
    d = {"pid": pid, "sessionId": s, "cwd": cwd, "startedAt": (NOW - 86400) * 1000, "procStart": "Thu Jan 14 08:00:00 2027",
         "version": "2.1.332", "peerProtocol": 1, "peerFeatures": [], "kind": "interactive", "entrypoint": "cli",
         "pidDomain": "host", "asksForConvertedSkills": False, "messagingSocketPath": f"/tmp/claude-sock-{pid}",
         "name": name, "nameSource": source, "nameSince": (NOW - 86400) * 1000, "status": status,
         "updatedAt": (NOW - 60) * 1000, "statusUpdatedAt": (NOW - 60) * 1000}
    d.update(kw)
    w(f".claude/sessions/{pid}.json", json.dumps(d))
pad = lambda s, t, cwd: "\n".join(tool_use(s, t, cwd) for _ in range(140))
def tx(s, cwd, lines, mtime): w(f".claude/projects/{enc(cwd)}/{s}.jsonl", "\n".join(lines) + "\n", mtime)

# A: busy, a person named it.
s = sid(1); reg(101, s, W, "busy", "api-refactor", "user")
tx(s, W, [first(s), user(s, "This session is being continued from a previous conversation.", NOW-900, W),
          user(s, "<command-name>/clear</command-name>", NOW-800, W),
          user(s, "refactor   the API client\nand keep the tests green", NOW-300, W, "acceptEdits"),
          tool_use(s, NOW-290, W), tool_result(s, NOW-280, W),
          json.dumps({"type": "user", "isSidechain": True, "message": {"role": "user", "content": "subagent prompt"}, "timestamp": iso(NOW-270), "sessionId": s}),
          json.dumps({"type": "user", "isMeta": True, "message": {"role": "user", "content": "meta line"}, "timestamp": iso(NOW-260), "sessionId": s}),
          asst(s, "Refactored the client; 42 tests pass.", NOW-240, W)], NOW-200)
# B: waiting on a permission.
s = sid(2); reg(102, s, W, "waiting", "widgets-3f", waitingFor="permission prompt")
tx(s, W, [first(s), user(s, "push the release branch", NOW-500, W), asst(s, "Ready to push; approve the command.", NOW-480, W)], NOW-470)
# C: idle, named by a tab name.
s = sid(3); reg(103, s, W, "idle", "widgets-a1")
tx(s, W, [first(s), user(s, "draft the release notes", NOW-700, W), asst(s, "Drafted docs/release.md.", NOW-650, W)], NOW-640)
# D: idle for 3 hours, unnamed: folds.
s = sid(4); reg(104, s, G, "idle", "gadgets-07")
tx(s, G, [first(s), user(s, "look at the flaky test", NOW-10800, G), asst(s, "It was a timing race; fixed.", NOW-10740, G)], NOW-10740)
# E: "shell" with a hook write 20 s ago but no exchange for 2 h: not working.
s = sid(5); reg(105, s, W, "shell", "widgets-5e")
tx(s, W, [first(s), user(s, "start the dev server", NOW-7200, W), asst(s, "Dev server running in the background.", NOW-7190, W)], NOW-20)
# F: stopped at a usage limit.
s = sid(6); reg(106, s, G, "idle", "gadgets-0b")
tx(s, G, [first(s), user(s, "continue the migration", NOW-1300, G), asst(s, "You've hit your usage limit · resets 5pm (UTC)", NOW-1200, G)], NOW-1200)
# G: in a worktree, writing now and spoke a minute ago: working.
s = sid(7); wt = W + "/.claude/worktrees/fix-login"; reg(107, s, wt, "idle", "widgets-9c")
tx(s, wt, [first(s), user(s, "fix the login redirect", NOW-100, wt), asst(s, "Found it; patching the redirect.", NOW-60, wt)], NOW-30)
# H: process gone; finished; acceptEdits.
s = sid(8); reg(108, s, W, "idle", "widgets-d2")
tx(s, W, [first(s), user(s, "merge the docs PR", NOW-3700, W, "acceptEdits"), pad(s, NOW-3690, W),
          asst(s, "All merged; the session is clean.", NOW-3650, W)], NOW-3600)
# I: transcript only, bypassPermissions, titled.
s = sid(9)
tx(s, G, [first(s, "bypassPermissions"), user(s, "write the gadget docs", NOW-7300, G, "bypassPermissions"), pad(s, NOW-7290, G),
          asst(s, "Half done: the API section remains.", NOW-7250, G),
          json.dumps({"type": "custom-title", "customTitle": "Gadget docs", "sessionId": s})], NOW-7200)
# J: older than a day.
s = sid(10)
tx(s, W, [first(s), user(s, "old work", NOW-259300, W), pad(s, NOW-259290, W), asst(s, "Done.", NOW-259250, W)], NOW-259200)
# K: too small for scan, no permission recorded.
s = sid(11)
tx(s, W, [user(s, "tiny", NOW-700, W), asst(s, "ok", NOW-650, W)], NOW-600)
# A broken registry file.
w(".claude/sessions/999.json", "{not json")
w(".claude/session-recover/tab-names.json", json.dumps({sid(3): "release prep"}))
# Codex: a live session in foremAIn's registry, and a dead one.
cid = "0193a1b2-c3d4-7e8f-9a0b-1c2d3e4f5a6b"
def codex_lines(cid, cwd, t0, prompt, reply, extra=0):
    L = [json.dumps({"timestamp": iso(t0), "type": "session_meta", "payload": {"id": cid, "timestamp": iso(t0), "cwd": cwd, "originator": "codex_cli_rs", "cli_version": "0.167.0", "instructions": None}}),
         json.dumps({"timestamp": iso(t0+1), "type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "<environment_context>\n  <cwd>" + cwd + "</cwd>\n</environment_context>"}]}}),
         json.dumps({"timestamp": iso(t0+2), "type": "turn_context", "payload": {"cwd": cwd, "approval_policy": "on-request", "sandbox_policy": {"mode": "workspace-write", "network_access": False}, "model": "gpt-x", "summary": "auto"}}),
         json.dumps({"timestamp": iso(t0+3), "type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": prompt}]}}),
         json.dumps({"timestamp": iso(t0+4), "type": "event_msg", "payload": {"type": "user_message", "message": prompt, "kind": "plain"}})]
    L += [json.dumps({"timestamp": iso(t0+5), "type": "response_item", "payload": {"type": "function_call", "name": "shell", "arguments": "{\"command\":[\"ls\"]}", "call_id": "c1"}})] * extra
    L.append(json.dumps({"timestamp": iso(t0+9), "type": "response_item", "payload": {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": reply}]}}))
    return "\n".join(L) + "\n"
w(f".codex/sessions/2027/01/15/rollout-2027-01-15T07-59-00-{cid}.jsonl", codex_lines(cid, G, NOW-60, "add a test for the parser", "Added tests/parser.rs."), NOW-50)
did = "0193a1b2-dead-7e8f-9a0b-1c2d3e4f5a6b"
w(f".codex/sessions/2027/01/15/rollout-2027-01-15T07-30-00-{did}.jsonl", codex_lines(did, W, NOW-1800, "bump the lockfile", "Lockfile bumped; nothing is lost.", 200), NOW-1790)
w("state/foremain/sessions/codex-" + cid + ".json", json.dumps({"schema_version": 1, "harness": "codex", "session_id": cid, "state": "working",
  "repo": G, "worktree": G, "last_event": "prompt.submit", "started_at": iso(NOW-60)[:19] + "Z", "last_activity": iso(NOW-30)[:19] + "Z"}, indent=2))
json.dump({"now": NOW, "alive": [101, 102, 103, 104, 105, 106, 107], "mtimes": mt}, open(os.path.join(OUT, "fixture.json"), "w"), indent=1, sort_keys=True)
```

```python
"""Run today's session-top and session-recover over the fixture home with a
fixed clock and process table; write what they report as golden files."""
import importlib.machinery, importlib.util, json, os, shutil, sys, tempfile, io, contextlib
FIX, BIN, OUT = sys.argv[1], sys.argv[2], sys.argv[3]
meta = json.load(open(os.path.join(FIX, "fixture.json")))
NOW, ALIVE = meta["now"], set(meta["alive"])
tmp = tempfile.mkdtemp()
home = os.path.join(tmp, "home")
shutil.copytree(FIX, home, symlinks=True)
for rel, t in meta["mtimes"].items():
    os.utime(os.path.join(home, rel), (t, t))
os.environ["HOME"] = home
os.environ.pop("CLAUDE_CODE_SESSION_ID", None)
def load(name):
    loader = importlib.machinery.SourceFileLoader(name.replace("-", "_"), os.path.join(BIN, name))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    m = importlib.util.module_from_spec(spec); loader.exec_module(m); return m
import time
time.time = lambda: float(NOW)
top = load("session-top")
top.pid_alive = lambda pid: int(pid) in ALIVE
top.machine_name = lambda: "host-a"
top.ps_stats = lambda: {}
rows = top.snapshot()
keep = ["sessionId", "session", "state", "named", "machine", "cwd", "lastPrompt", "lastSaid", "active", "spoke"]
rows = sorted(({k: (int(r[k]) if k in ("active", "spoke") else r[k]) for k in keep} for r in rows), key=lambda r: r["sessionId"])
os.makedirs(OUT, exist_ok=True)
json.dump(rows, open(os.path.join(OUT, "top.json"), "w"), indent=1, sort_keys=True, ensure_ascii=False)
rec = load("session-recover")
rec.pid_alive = lambda pid: str(pid).isdigit() and int(pid) in ALIVE
class R:  # no running `claude --resume` processes
    stdout = ""
rec.subprocess.run = lambda *a, **k: R()
class A: hours = 24.0; json = True
buf = io.StringIO()
with contextlib.redirect_stdout(buf):
    rec.cmd_scan(A())
scan = json.loads(buf.getvalue())
keep = ["id", "title", "cwd", "prompts", "last_prompt", "last_said", "permission_mode", "looks_finished", "mtime"]
scan = [{k: (int(r[k]) if k == "mtime" else r[k]) for k in keep} for r in scan]
json.dump(scan, open(os.path.join(OUT, "scan.json"), "w"), indent=1, sort_keys=True, ensure_ascii=False)
opens = {}
for skip in (False, True):
    for kick in (False, True):
        lines = [f"aaaaaaaa-0000-4000-8000-{n:012d}|tab-{n}|{'kick' if kick else '-'}" for n in (1, 8, 9, 11)]
        with contextlib.redirect_stdout(io.StringIO()):
            specs = rec.plan_open(lines, "/fixture/kickoff.txt", skip=skip, allow_kick=True)
        for script, name in specs:
            cmd = next(l for l in open(script).read().splitlines() if l.startswith("claude "))
            cd = next(l for l in open(script).read().splitlines() if l.startswith("cd "))
            opens[f"{name}|skip={str(skip).lower()}|kick={str(kick).lower()}"] = {"cmd": cmd, "cd": cd}
json.dump(opens, open(os.path.join(OUT, "open.json"), "w"), indent=1, sort_keys=True)
shutil.rmtree(tmp)
print(len(rows), "top rows;", len(scan), "scan rows;", len(opens), "open plans")
```
