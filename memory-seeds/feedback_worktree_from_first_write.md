---
name: worktree-from-first-write
description: Write files inside the track's worktree from the first write; never write to main-worktree paths and copy them across
metadata:
  type: feedback
---

Author files inside the track's worktree from the first write. Never write to a main-worktree path and then
copy the file into the worktree.

**Why:** the main-worktree copy stays behind as untracked dirt that another session's commit can sweep up,
and the two copies drift.

**How to apply:** build every absolute path from the worktree root. If you wrote into the main worktree, move
(not copy) the file into the track's worktree and confirm the main worktree is clean. Related:
[[main-worktree-readonly]].
