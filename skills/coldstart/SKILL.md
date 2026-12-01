---
name: coldstart
description: "Make the next session resume unfinished work by itself. At close-out, when work is unfinished or a service was stopped, leave a cold-start marker with `foremain coldstart leave`; at the next session start a hook runs its start-up commands and hands its instructions to the new session, so the person never has to remember restart steps. Opt out with FOREMAIN_COLDSTART=off."
---

# Coldstart: a marker so the next session starts itself

If `FOREMAIN_COLDSTART=off` (or the older `AGENT_COLDSTART=off`) is set, stop
and say so.

A person returning after a break should not have to remember how to restart.
The `handoff` baton carries the state in a commit; the marker restarts local
services and tells the new session to read the baton.

## How it works

| Part | What it does |
|---|---|
| `foremain coldstart leave` | Reads a marker on stdin and stores it for this repo |
| `foremain coldstart show` / `clear` | Prints or removes the stored marker |
| `foremain coldstart check` | Run by the session-start hook (or by `foremain run`). No marker: returns at once. A marker: consumes it so it fires once, starts its `## Run` lines in the background, and hands `## Then` to the session |

The marker lives outside the repo, at
`${XDG_STATE_HOME}/foremain/coldstart/<first 12 hex of SHA-256 of the main worktree path>.md`.
Every worktree of one repository shares it. Write it only with
`foremain coldstart leave`.

A file inside a repo is never executed as a marker, so a cloned repo cannot run
commands at session start. If an older in-repo marker is found, `check` prints
one line saying how to move it, and runs nothing.

## Writing a marker

```markdown
# <one line: what is being resumed>

## Run
<start-up commands safe to run unattended: local services only>

## Then
1. Read the latest handoff baton: `git log -1 --grep 'handoff baton' track/<name>`.
2. <what the session does first, in order, as instructions to itself>
```

```bash
foremain coldstart leave < marker.md
```

- `## Run` holds only what is safe with nobody watching: starting local
  services. Never a send, a merge, a deploy, a delete, or anything that reaches
  people, devices or shared infrastructure. Those go in `## Then`, where the
  session does them with its own checks.
- `## Then` is written for the session, not the person.
- State belongs in the baton commit; the marker points at it.

## At the start of a session

When the session context reports a cold start, do the `## Then` steps before the
person's request, say in one line that you did, and read the run log it names.
If a step cannot finish, leave a new marker with `foremain coldstart leave`.

## Compose with

- `handoff`: the baton holds the state.
- `closeout`: a Not clean verdict, or anything stopped for the break, leaves a
  marker.
