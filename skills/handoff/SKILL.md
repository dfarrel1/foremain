---
name: handoff
description: "Capture in-flight session state (task list, active hypothesis, ruled-out paths, next step, work-in-progress files) in a `wip(<track>): handoff baton` commit, so a different session, of the same agent or another, can resume the track without re-deriving context. Use before a planned context clear, when stopping at a usage limit or a permission boundary, before leaving a worktree with uncommitted work, and when a hook nudges for a handoff."
---

# Handoff: a baton commit at a pause point

Run it when state is about to be lost: a usage limit, a halt at a permission
boundary, a planned context clear or compaction, leaving the worktree, or a
`handoff` nudge from the turn-end or compaction hook. Cost: one commit per
natural pause point, not per step.

## When not to

- The tree is clean and the last commit's body already says what is next.
- You are not on a `track/<name>` branch.
- Read-only inspection, or a one-line fix you are committing now.

## Check first

```bash
WT="$(git rev-parse --show-toplevel)"
BRANCH="$(git -C "$WT" rev-parse --abbrev-ref HEAD)"
case "$BRANCH" in track/*) TRACK="${BRANCH#track/}" ;; *) echo "no track branch; no baton"; exit 0 ;; esac
if git -C "$WT" diff --quiet && git -C "$WT" diff --cached --quiet; then
  git -C "$WT" log -1 --format=%B | grep -qiE 'next( step)?:' \
    && echo "clean tree, last commit says what is next: nothing to do" \
    || echo "clean tree, but the last commit has no 'Next:' line: amend it"
  exit 0
fi
git -C "$WT" status --short     # read this before staging anything
```

## The baton

````markdown
wip(<track>): handoff baton - <one line: where you are>

## Task snapshot
- [x] <done>
- [ ] <pending>

## Active hypothesis
Working on: <what you are attacking now>
Reason: <why you think this is the cause or the right approach>

## Ruled out
- Tried X; failed because Y. (<sha or "uncommitted">)

## Next concrete step
<one sentence: what the next session does first>

## WIP files
- <path>: <what is mid-edit>

## How to resume
foremain track start <track>        # re-enters the existing worktree
git log --grep="handoff baton" -1 --format=full
git diff HEAD

[track: <track>]
````

If the harness has no task list, write the snapshot from your own notes.

## Commit and push

Stage tracked changes and the work-in-progress files you name in the baton,
nothing else. Never `git add -A`: it picks up local secrets, scratch output and
other untracked files.

```bash
git -C "$WT" add -u                                   # tracked changes only
git -C "$WT" add -- <each new WIP file named in the baton>
git -C "$WT" commit -s -F <msgfile>
git -C "$WT" rev-parse --abbrev-ref --symbolic-full-name @{u} >/dev/null 2>&1 \
  && git -C "$WT" push                                # only when an upstream already exists
foremain track update "$TRACK" --note "handoff at $(git -C "$WT" rev-parse --short HEAD)"
```

Pushing only to an existing upstream means a baton never creates a remote
branch on its own; publishing a branch is a separate decision.

## What the next session does

```bash
foremain track start <track>                        # re-enter the worktree
git log --grep="handoff baton" -1 --format=full     # read the baton
git diff HEAD                                       # anything uncommitted
foremain track list --owner "$(foremain track whoami)"
```

Target: working again within two minutes.

## Nudge throttle

The turn-end nudge fires at most once per window
(`FOREMAIN_HANDOFF_STOP_THROTTLE_MIN`, default 30) while the track branch is
dirty. Its stamp lives under `${XDG_STATE_HOME}/foremain/`, not in the repo.

## Compose with

- `track`: the worktree the baton lives in.
- `coldstart`: the baton holds the state; the cold-start marker starts the next
  session on it.
