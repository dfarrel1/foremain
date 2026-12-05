---
name: main-worktree-readonly
description: In a repo with master_readonly set, the main worktree is read-only; work happens in the track's own worktree
metadata:
  type: feedback
---

In a repo whose `.foremain.yaml` sets `master_readonly: true`, never edit, commit or switch branches in the
main worktree. `foremain track start <name>` creates the track's worktree on `track/<name>`; every write and
every git command goes there.

**Why:** concurrent sessions share the main worktree. A branch switch or commit there moves HEAD under every
other session, and their next commit lands on the wrong base.

**How to apply:**
- Never `git checkout -b`, `git checkout <branch>` or `git switch` in the main worktree.
- Run mutating git as `git -C <absolute worktree path> ...`; a shell's working directory may not persist between commands.
- Build file paths from the worktree root `foremain track start` printed.
- Related: [[worktree-from-first-write]], [[track-start-on-track-shaped-work]].
