# Context policy

Every model call re-reads the session's whole context. A session that waits, relays or coordinates makes many small calls, so a large context costs most there and buys least. The policy keeps routine sessions small and gives large windows only to deep work, for as long as that work lasts. [Design 25.1](design.md) lists it among the orchestration mechanisms; this page is the whole policy and what each part runs on.

## The rules

| Session | Window | Ends or restarts |
|---|---|---|
| Coordinator, lead, reviewer, watcher, relay | Standard | Hands off near its ceiling (default 150,000 tokens): writes a resume note and restarts fresh from that note alone |
| Worker on deep work (large code changes, large reading, long reasoning) | 1M, only for that work | Scoped to one item; ends when the item ends |
| Worker on ordinary work | Standard | Scoped to one item; ends when the item ends |
| Small session that meets a big task | Stays standard | Delegates the task to a fresh worker and receives a summary |
| Large reading (many files, long logs, whole PR stacks) | Short-lived subagent | Returns a summary and ends |

## Commands

| Command | What it does | Status |
|---|---|---|
| `foremain sessions context` | Lists each live session: context of its latest call, calls in the last hour, routine share, role, ceiling; `!` past the ceiling | written |
| `foremain audit` | Splits the calls over 200,000 tokens by role, with how many were routine | written |
| `foremain sessions handoff <ref>` | Hands one session off: note, then a fresh session on the standard window | written |
| Keeper ceiling | With `context.keeper: handoff`, the keeper hands off a routine-role session past its role's ceiling | written |
| `foremain sessions spawn-worker` | Starts one worker for one item in a fresh tmux window | written |

### Roles and ceilings

A session's role is the first of:

1. the role in the ledger (`foremain sessions ledger record --role`);
2. the role its name gives (a tab name or a name the person set: coordinator, lead, reviewer, watcher, relay);
3. an inferred role: `routine` when at least 6 calls in the last hour were at least 70 percent routine and none edited a file, else `worker`.

A call is routine when its output is at most 1,000 tokens and it edits no file and runs no read, edit, build or test tool.

Every role except `worker` has a ceiling. In `~/.config/foremain/config.yaml`:

```yaml
context:
  ceiling: 150000      # the default ceiling of a routine role
  roles:
    relay: 100000      # one role's ceiling
  keeper: handoff      # the keeper hands off sessions past their ceiling; off unless set
```

### `foremain sessions handoff <ref>`

`<ref>` is a name in the harness registry (`claude --name`), an id prefix of at least 8 characters, or any reference `foremain sessions resolve` takes. The session must be a Claude Code session in a tmux pane on this computer.

1. It waits until the session is idle: not in a turn and not in a tool call. A session busy for the whole `--timeout` (default 10m) exits 3 with nothing sent.
2. It asks the session to write its resume note to `~/.local/state/foremain/handoff/<session id>.md` and stop. A note left there by an earlier handoff is renamed to `<session id>.md.prev` first.
3. When no note appears by the time the turn ends, it asks the session to reply with the note between a `BEGIN HANDOFF NOTE` line and an `END HANDOFF NOTE` line, using no tools, and writes that reply to the same path. A session whose tool calls fail still hands off.
4. With no note after both asks it exits 1 and restarts nothing.
5. It restarts the pane (`tmux respawn-pane`) with a launcher under `~/.local/state/foremain/sessions/launch/`: the same account (`CLAUDE_CONFIG_DIR`), folder, name and permission flags, the model without `[1m]` (or `--model`), a new session id, and the prompt `Resume from the handoff note at <path>: read it, then carry on with the next step it names.` The window keeps its name.
6. The ledger entry moves to the new session id, so role, owner and brief carry over, and the old entry is closed as handed off, so `foremain sessions restore` does not reopen it.

`--no-restart` writes the note only. `--dry-run` prints the note path, both asks and the launcher, and sends nothing.

### Keeper ceiling

With `context.keeper: handoff`, every 5 minutes the keeper (`foremain sessions keeper`) reads the `sessions context` rows and starts `foremain sessions handoff <id>` for each Claude Code session on this computer that is:

- past its role's ceiling (a worker has none, so the keeper never hands one off);
- of a role recorded in the ledger or given by its name, never an inferred one;
- idle and in no tool call;
- not handed off by the keeper in the last hour.

Each handoff runs in its own process; its output replaces `~/.local/state/foremain/sessions/keeper/handoff-<id>.log`, and the keeper log gets one line per handoff started.

### `foremain sessions spawn-worker`

```
foremain sessions spawn-worker <name> --brief <file> --account <acct> [--large] [--prompt <text>] [--cwd <dir>] [--owner <who>] [--dry-run]
```

Run it on the computer the worker should run on (`ssh <host> foremain sessions spawn-worker ...` for another). It opens window `<name>` in tmux session `work` (creating the session when needed) and runs, with `CLAUDE_CONFIG_DIR=$HOME/.claude-acct-<acct>`:

```
$HOME/.local/bin/claude --permission-mode bypassPermissions --model claude-opus-5-5 --name <name> --session-id <new id> "<prompt>"
```

- `--large` adds `[1m]` to the model: only for large code changes, large reading or long reasoning.
- The prompt defaults to `You are worker <name>. Read <brief> in full and act on it now. Your worker name is <name>.`
- One item per worker: a window of that name already in `work` is refused.
- The ledger records the new session as `worker`, with its brief, account, folder, owner and terminal `tmux:work:<name>`.
- `--dry-run` prints the launcher and the tmux commands and starts nothing.
