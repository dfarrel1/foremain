---
name: track-start-on-track-shaped-work
description: When a task is track-shaped (several commits, a PR, shared docs), run foremain track start before the first write without being asked
metadata:
  type: feedback
---

Run `foremain track start <name>` before the first write when the task is track-shaped, without waiting to
be told.

Track-shaped means any of: more than one commit; a pull request will be opened; an edit to an instruction
file, a decision record, a design doc, an index file or a track record; a long-running job; work that may
span sessions. "Land the PR for X", "fix Y end to end", "build Z" and "refactor M" are track-shaped.

**Why:** starting costs seconds; skipping it means edits in the main worktree, refused by the guards or swept
into another session's commit.

**How to apply:** name the track for the work (`fix-login-timeout`, `bump-parser-1.9`), start it, work, open
the pull request, and `foremain track release <name>` after it merges. If unsure, start one. Related:
[[main-worktree-readonly]].
