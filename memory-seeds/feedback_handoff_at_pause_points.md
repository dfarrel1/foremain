---
name: handoff-at-pause-points
description: Leave a handoff baton at natural pause points without waiting for a hook to suggest it
metadata:
  type: feedback
---

Leave a handoff baton whenever state that lives only in the session is about to be lost: before a long
background task, before clearing or compacting context, before leaving the track's worktree, at a permission
halt, and at any "done for now" moment.

**Why:** one extra commit per pause; the next session resumes in minutes instead of reconstructing context.

**How to apply:** on a `track/<name>` branch with uncommitted work, write the `wip(<track>): handoff baton`
commit the handoff skill describes. On a clean tree whose last commit says what is next, there is nothing to
do. Related: [[main-worktree-readonly]].
