---
name: merge-train
description: "Keep many agents' pull requests to one repository from conflicting with each other. Use when more than two sessions or subagents are opening PRs to the same repo at once, when a lead plans a fan-out that will produce several PRs, when PRs start reporting conflicts after a merge, and before pushing a branch that changes a file other open PRs also change. Covers the four causes of serial conflicts, the merge slot for shared-core changes, stacks, and `foremain pr overlap`."
---

# Merge train: parallel PRs without a conflict pile-up

When several agents push to one repository, the usual failure is not a bad
change. One merge moves a shared line, every other open PR then conflicts with
trunk, and the rebases queue behind the slowest agent.

## The four causes

| Cause | What it looks like | Rule |
|---|---|---|
| Shared derived text: counts, totals, a "last updated" line, a generated index | Every PR edits the same README line | **Feature PRs never edit derived text.** One owner regenerates it in its own PR after each merge wave, or CI generates it |
| Two changes to the shared core at once: a spec, a schema, a parser everything uses | Many files in many directories conflict together | **One merge slot for the core.** One PR holds it from ready to merged; the next rebases onto trunk when it merges, and only then fans out |
| A stack left on a squashed base | Every PR in a chain conflicts after the first merges | **Rebase the next PR as soon as its base merges**, and say so on the bus |
| Additive work that touches core it does not need | A data-only PR conflicts because it also changed library code | **Keep additive PRs additive**: data, docs, tests in their own directory. If they need a core change, they wait for the slot PR that brings it |

## The merge slot

1. A PR that changes the shared core claims the slot before it is ready:
   `foremain bus post warn "MERGE SLOT: <repo>#<n> <what>"`.
2. While it holds the slot, other core changes build on a branch cut from the
   slot holder's branch, never from a stale trunk.
3. When it merges, its owner posts `foremain bus post info "SLOT FREE: <repo>#<n>"`.
   The next claimant rebases at once, runs its tests, then claims the slot.
4. The order is the order of claims. Where versions are numbered, claim the
   number and the slot together, so number order equals merge order.

Wait for a PR in the shell, never by polling in turns: run
`foremain wait pr <n> checks` or `foremain wait pr <n> merged` as a background
command. It exits once, with `PASS`, the failing check, or the merge commit.

## The overlap check

Run before every push and in any sweep that merges PRs:

```bash
foremain pr overlap [<repo dir>] [<branch>]
```

It reports each open PR that no longer merges with trunk, each open PR that
changes a file your branch also changes, and, with no branch, files that several
open PRs change. Files in `FOREMAIN_PR_OVERLAP_IGNORE` (default `README.md`, for
the derived-text owner) are skipped. `--json` gives the same as data.

An overlap is not a stop. It tells you which session to talk to before both of
you merge, or that your branch should wait for, or build on, the other.

## For a lead that merges others' PRs

- Merge core-slot PRs first, then stacks in order, then additive PRs.
- After each merge, run `foremain pr overlap` and tell each owner whose PR now
  conflicts, by PR number, in the same sweep (`--to track:<name>` on the bus).
- When conflicts recur on one file, that file is a shared hot spot: put it under
  one of the four rules instead of rebasing again.
- Run the reviewer on each PR before it opens.
- No session watches a PR to merge it. Where the forge has a merge queue, the
  lane turns auto-merge on when it opens the PR: `foremain forge pr automerge
  <n>` where no review is required, or `foremain forge pr automerge <n>
  --on-review` as a background command, which waits for an approving review on
  the head commit or a bus message naming `#<n>` with `verdict: ready`.

Sources: Graydon Hoare's "not rocket science rule" (trunk always passes its
tests) and merge queues.
