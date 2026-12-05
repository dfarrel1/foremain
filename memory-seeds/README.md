# Memory seeds

Feedback memories that back foremAIn's guards at the habit layer. They are not loaded by themselves:
`foremain memory seed` copies the missing ones into the harness's memory directory for the current
repository and adds one index line per file to its `MEMORY.md`. A file already there is never overwritten.

| File | Rule |
|---|---|
| `feedback_main_worktree_readonly.md` | the main worktree is read-only in repos that set `master_readonly` |
| `feedback_worktree_from_first_write.md` | write inside the track's worktree from the first write |
| `feedback_track_start_on_track_shaped_work.md` | `foremain track start` before the first write on track-shaped work |
| `feedback_bus_post_at_release.md` | post what others need before `foremain track release` |
| `feedback_claim_record_numbers.md` | claim a record number on the bus before writing it |
| `feedback_handoff_at_pause_points.md` | leave a handoff baton at natural pause points |
| `feedback_no_destructive_git_without_check.md` | no destructive git without checking what it destroys |
| `feedback_pr_title_scope_lowercase.md` | one lowercase Conventional Commits scope |
