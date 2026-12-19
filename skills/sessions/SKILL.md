---
name: sessions
description: "Find and reopen agent sessions that died when the computer restarted, lost power, or the terminal or editor holding them closed, for any supported harness. Sorts finished sessions from ones mid-work, writes a review page for the finished ones, and reopens the rest in named terminal tabs with their original harness and permission mode. Also covers the live session view, the optional background keeper and the optional Overwatch session. Use when the person says sessions were lost, killed or closed, or need reopening after a restart or crash."
---

# Sessions: get lost sessions running again

Run every command yourself; do not hand the person commands to paste.

## 1. Find the dead sessions

```bash
foremain sessions scan --hours 24      # widen --hours if the outage was longer
```

It lists every session, of every harness whose session store foremAIn reads,
that was active in the window and has no live process, and skips the session
running the scan. For each: id, harness, project directory, title, last
activity, the last prompt, the last thing the session said, and a "looks
finished" hint.

## 2. Sort them

Read each row's last prompt and last words; the hint only matches phrases such
as "closed out clean". Judge from the text.

| Class | Signs | What happens |
|---|---|---|
| Finished | closed out, parked, waiting only on a decision from the person | review page, not reopened |
| Mid-work | PRs it was driving, workers running, waiting on CI, a question it had just asked | reopened |

If the person gave a number ("about five were done"), check your split against
it and say where it differs.

## 3. Review page for the finished ones

One page: a summary table (session id, subject, last activity, state, waiting on
the person), then per session **Completed / Not done / Waiting on you**, built
from its last message, with real names (PRs, files, hosts). Publish it as an
HTML page where the harness can publish one; otherwise write it as Markdown and
give its path.

## 4. Reopen the rest

One spec per line, `<session-id>|<tab name>|<kick or ->`, on stdin:

```bash
foremain sessions open --kick <<'EOF'
<id>|release 1.0 push|kick
<id>|billing refactor|-
EOF
```

- **Tab name**: two to five words saying what the session is doing. The tool
  keeps the name even when the harness tries to retitle the tab;
  `foremain sessions name <id> "<tab name>"` names one opened another way.
- **kick**: sends a restart prompt (the computer restarted; check PRs, CI,
  worktrees, background jobs and restart notes; restart workers; continue). It
  takes effect only with `open --kick`; without it a `kick` line resumes idle and
  the tool says so. Use it only for sessions the person asked to restart. `-`
  resumes the session idle.
- **Harness and permissions**: each session resumes in its original harness,
  from its project directory, staggered a few seconds apart, in the permission
  mode it last recorded, or the harness default when none is recorded.
  Permission-skipping flags are never added unless asked with
  `--skip-permissions`.
- **Terminal**: `--terminal iterm|wezterm|tmux`, else `sessions.terminal` in the
  user config, else iTerm2 or WezTerm on macOS and tmux elsewhere.
- **Check first**: `--dry-run` prints the plan and each launcher script and
  opens nothing. Claude Code and Codex sessions reopen today; an id may be
  written `codex:<id>` to name the harness.

The tool also enforces:

- **Clean environment.** Each reopened session starts without the parent
  harness's session variables, because a session started inside another can
  inherit settings that turn off transcript saving.
- **One process per session.** `open` skips a session that is already running.
  To move a session to another terminal, close its old tab first, and only when
  it is idle (no turn in progress, no workers or background jobs).

## 5. Report

One short reply: the review page link or path, which sessions were reopened
(and which were restarted with the prompt), and any that could not be reopened
and why.

## Live view

`foremain top` shows every session and job on this computer and on the
other computers named in `sessions.machines` in the user config, grouped as
needs you, working, stuck or stopped, and waiting, one aligned line each:
computer, project, a short name, what it is doing, time since its last
exchange. Below them, each account's usage limits and each bus's health.
Stopped means the session's account has a used-up limit now, read from the
account itself. `foremain top --once` prints one frame as text. It makes no
model calls.
`foremain asks` is the queue of questions sessions raised for a person: a
session raises one with `foremain asks raise "<question>" -o "*<recommended>" -o "<other>"`,
the person answers with `foremain asks answer <id> <number or text>`, and the
answer arrives with that session's next prompt. `foremain map` prints the
repository's tracks, sessions, open asks and recent bus messages.

## Keeper and Overwatch (both off by default)

| Command | Effect |
|---|---|
| `foremain sessions keeper install\|uninstall\|status` | A launchd agent (macOS) or systemd user unit (Linux) that keeps tab names, reopens Overwatch only while it is enabled, and publishes this computer's session summaries when `sessions.bus` is set. `install` and `uninstall` show what they would do; add `--apply` to do it |
| `foremain sessions publish` | Posts session summaries to the bus, only when they changed. Prompt and reply text are included only with `sessions.publish_text: true` |
| `foremain sessions overwatch enable\|disable\|status [--harness <h>]` | Overwatch: one supervising session showing the needs-you queue and work maps across sessions. While enabled, the keeper restarts it if it stops; disabled, it is never restarted |

Overwatch runs with the harness's default permissions and its own directory
under `${XDG_STATE_HOME}/foremain/overwatch`.

### Stalls a supervisor must catch

A supervisor that checks work on a timer misses the stalls that cost the most time.

| Stall | Why a timed check misses it | The rule |
|---|---|---|
| A check every N minutes, waiting for "no progress for N minutes" | A stall that starts just after a check waits up to 2N before anyone acts | While a live operation runs, watch its output files every 5 minutes or less, and act when a posted result has gone unread or a posted go has gone unused for 3 to 5 minutes |
| The scheduled check fires only when the supervising session is idle | A busy supervisor runs its checks late or not at all | Run the watch in a session or background process that stays idle, never in the session doing the work |
| Two sessions each waiting for the other | Both are correctly "waiting", so nothing looks broken | Address every go, approval and match to the runner's own session and to its track, so a successor session gets it too. When a runner waits more than 5 minutes, read the screen of the session it waits on |
| The source a runner builds from changes mid-run | Nothing stalls; the next step fails on a stale tree | Freeze the source for the run with a file the merge tooling and the runner both refuse on. A hold that lives only in a message is not a hold |
| A retry overwrites a file a reviewer is reading | The reviewer judges the old content and stops the run for nothing | Each attempt writes a new file name (`_rev2`, `_rev3`); a posted file never changes |
| Two runners for one operation | The stale one can take a go meant for the other | The runner that holds the operation's lock runs it. Any other stops issuing steps; check that it has no step running and nothing unsaved before it is closed |
