---
name: no-destructive-git-without-check
description: Never run reset --hard, force-push, branch -D, checkout ., restore ., clean -f, worktree remove --force or stash mutations without checking what they destroy
metadata:
  type: feedback
---

Do not run `git reset --hard`, `git push --force` (use `--force-with-lease`), `git branch -D`,
`git checkout .`, `git restore .` (without `--staged`), `git clean -f`, `git worktree remove --force`, or a
mutating `git stash` subcommand. The destructive-git guard refuses them; the habit should make the guard a
backstop.

**Why:** each can destroy uncommitted work without warning, and the stash is one ref shared by every worktree
and session, so a pop can take someone else's work.

**How to apply:** inspect first (`git status`, `git diff`). Keep work in progress uncommitted in your own
worktree, or commit a handoff baton. Before rewriting a branch, note its commit or tag it. Use the guard's
one-shot override (`FOREMAIN_ALLOW=<guard-id> <command>`) only after the person confirms.
