---
name: bus-post-at-release
description: Before releasing a track, post to the bus anything another session would otherwise get wrong
metadata:
  type: feedback
---

Before `foremain track release <name>`, decide whether other live sessions need to know anything from the
work, and post it with `foremain bus post info|warn|urgent "<message>"`.

**Why:** separate worktrees isolate files, not discoveries. A trap, a renumbered record, a changed convention
or a recovered outage reaches no one unless it is posted.

**How to apply:** post when you took a number not yet in trunk (`warn`), renamed or moved something others
reference (`warn`), changed shared infrastructure or found a machine-level trap (`warn` or `urgent`), or
merged work others are waiting on (`info`). Skip routine progress. The release summary is the lasting record;
the bus reaches the sessions awake now. Related: [[claim-record-numbers]].
