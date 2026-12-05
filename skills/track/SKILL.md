---
name: track
description: "Work on a piece of work in its own git worktree, on its own track/<name> branch, with a track record that says who holds it. Use at the start of any session that may write files or commit in a repo that carries .foremain.yaml, before starting work on an issue, when resuming paused work, when leaving a worktree, and when asked which track or directory the session is in. Commands foremain issue take, foremain track start, status, stop, pickup, commit and release."
---

# Track: one worktree per piece of work

A track is one piece of work: a record in the repo's `tracker_dir` (default
`.foremain/tracks/<name>.yaml`), a branch `track/<name>`, and a worktree where
that branch is checked out. The main checkout stays on trunk. In a repo with
`master_readonly: true` in `.foremain.yaml`, the main-checkout guard refuses
writes and mutating git there, so start a track before the first edit.

## Work on an issue: take it first

An issue has one holder. Before any work on an issue, take it:

```bash
foremain issue take 42 --eta "Friday"   # assigns it to your person, comments, posts a claim, starts track issue-42
```

It prints the worktree; work there. If someone else holds it, the command
exits 1 and names them: do not start. Ask them to release it, or pick a free
issue with `foremain issue list --free`. `foremain issue check 42` answers
the same question without taking; `foremain issue release 42 --note "<why>"`
gives it back. A pull request that closes the issue releases it.

## Commands

| Command | Effect |
|---|---|
| `foremain track start <name> [--issue <n>] [--harness <h>]` | With `--issue`, refuses first when someone else holds the issue. Creates the worktree on `track/<name>` from the remote trunk, copies the files listed in `.worktreeinclude`, picks up the record inside it, runs the repo's `check:` once and records `baseline: pass\|fail` with the commit, then launches the agent there |
| `foremain track start --autonomous <name>` | The same, plus copies the repo's `autonomous_allowlist` into the worktree's local harness settings so the session runs without permission prompts. Refuses when the repo declares no allowlist; never overwrites an existing local settings file. The harness's deny rules still apply; a permission denial is a reason to stop |
| `foremain track status` | Operating directory, branch, track, dirty flag, autonomous flag |
| `foremain track stop` | Leaves the worktree for the main checkout; the track is paused, not released |
| `foremain track pickup <name>` / `update <name>` | Claim a record, or change its status, notes or paths, without a worktree |
| `foremain track list [--owner <handle>]` | Who holds what |
| `foremain track release <name>` | Releases with a one-paragraph summary. Refuses until the branch is merged on some remote; `--allow-unmerged "<reason>"` records why it was not |
| `foremain track update <name> --done-when "<item>" --evidence "<evidence>"` | Records what "done" means and the proof of each item: `ran: <command> -> <output>`, `test: <name>`, `read: <path>:<line>` or `` code: <path>:<line> `<code>` <what it does> ``. Release refuses while an item has no evidence that holds |

Already inside a running session? Run `foremain track start <name>` from the
main checkout; it prints the worktree path. From then on, use that absolute path
for every file operation and run git as `git -C <worktree>`. Many harnesses do
not keep a shell's working directory between calls, so do not rely on `cd`.

## Baseline

The baseline recorded at start says whether `check:` passed before any change.
A failure after your edits on a passing baseline is yours; a failure on a
failing baseline was there already. Say which in your report.

## Dirty state

- `start` branches from the remote trunk, so uncommitted changes in the main
  checkout do not follow you into the worktree. Do not stash them: the stash
  is shared by every worktree of the repo, and the destructive-git guard
  refuses it in marker repos.
- `stop` marks the record `paused` and leaves the worktree as it is,
  uncommitted changes included. Commit, or run the `handoff` skill, before
  you pause work you may not come back to soon.

## Committing

Every commit on `track/<name>` carries the trailer `[track: <name>]`.

```bash
foremain track commit <name> --paths <file>[,<file>] -m "fix(scope): subject"   # commits exactly these paths (new files too), adds the trailer
git -C <worktree> commit -s -F <msgfile>                            # by hand: msgfile ends with [track: <name>]
```

## Finishing

Open a PR from `track/<name>`. When it is merged, run
`foremain track release <name>`, then `foremain worktree reap` (dry run; it
removes only worktrees whose branch is proven merged, with `--apply`).

## Compose with

- `handoff`: the baton for a pause inside a track.
- `bus`: the bus reads your track from the `track/<name>` branch, so post from
  inside the worktree.
- `closeout`: runs at `track release`.
