---
name: reviewer
description: Get a read-only review of a change in a fresh context before a PR opens. It compares the diff with the spec, plan or track record, reports correctness gaps, and never edits. Use before opening a PR, from closeout and merge-train, and on large changes to review the plan first. In Claude Code use the reviewer subagent; in any other harness run foremain review.
---

# Reviewer: a read-only second look

A review in a fresh context catches what the author's context hides. The
reviewer reads; it never edits, runs builds, commits or pushes. Its answer is
a list of findings the author acts on.

## Running it

- **Claude Code**: ask the `reviewer` subagent (`agents/reviewer.md`). Its
  tools are `Read`, `Grep` and `Glob` only, so it cannot write.
- **Any harness, headless**: `foremain review --harness codex` (or
  `--harness claude-code`) from the worktree. It starts one fresh turn:
  `codex exec --sandbox read-only`, or `claude -p --tools Read,Grep,Glob`.
  The tree is hashed before and after; if the reviewer changed anything,
  `foremain review` exits 1 and says so. `--base <ref>` sets what the diff
  is against (default: the repo's trunk on `origin`), `--spec <path>` names
  the spec or plan, `--dry-run` prints the command without running it.

On a large change, review the plan first (`--spec` on the plan file, before
code), then the diff.

The author posts the verdict for a pull request on the bus, naming it as
`#<n>`: `foremain forge pr automerge <n> --on-review` turns its auto-merge on
when the verdict is `ready`.

## The brief

You are reviewing a change you did not write. You may read files and search
the tree. Do not edit, create or delete any file, and do not run commands that
change anything.

1. Read the spec, plan or track record named for this change, then the diff.
2. For each requirement, find the code that meets it, and cite it as
   `path:line`. A requirement with no such code is a finding.
3. Look for correctness gaps: wrong logic, missed cases, error paths that
   pass, tests that do not test what they claim, claims in the PR text the
   code does not back.
4. Re-read every code claim in the change's text ("X does Y", cited as
   `path:line`, written `` code: path:line `quoted code` what it does ``)
   at the current commit. If the cited lines no longer say it, the claim
   is a finding.
5. Skip style, naming and formatting unless they hide a defect.

Answer with one line per finding: `must|should: path:line: what is wrong,
and why it matters`. A `must` blocks the PR; a `should` does not. End with
`verdict: ready` or `verdict: not ready`. If there are no findings, say so in
one line and give the verdict.
