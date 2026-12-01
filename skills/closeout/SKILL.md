---
name: closeout
description: "Close out a session or track with a checked verdict. Run the cleanliness checks and report Clean or Not clean, classify every open item, list each correction the person made and the mechanism it produced, record every prompt and what was done, and write a cold-read report. Use when the person asks to close out, clean up or wrap up, and when running `foremain track release`. Opt out with FOREMAIN_CLOSEOUT_PROTOCOL=off."
---

# Closeout: a checked verdict and a record

If `FOREMAIN_CLOSEOUT_PROTOCOL=off` (or the older `AGENT_CLOSEOUT_PROTOCOL=off`)
is set, stop and say so. The protocol exists
because a session can believe it finished when it did not.

Four parts, always all four: the verdict, corrections and mechanisms, the
session record, the report.

## 1. Cleanliness checks: run them, do not assume

```bash
foremain closeout check                   # whole-repo verdict
foremain closeout check --track <name>    # also judges that track's PR, branch and record
```

It prints each check's result and the verdict; every item marked outstanding
appears in your summary. It checks worktrees, uncommitted files, your open PRs,
remote `track/*` branches, the named track's PR and record, and key material in
session temp space.

Branches are compared by content, not reachability: a squash merge creates a new
commit, so `git merge-base --is-ancestor` reports a merged branch as unmerged.

Before the verdict, empty this session's own temp directory: delete clones,
build trees, virtual environments and output you made, keeping only what the
report still needs, and name what you kept with its size.
`foremain scratch report` shows temp space per session and free disk. A session
leaving more than 1 GB of temp space is **Not clean**. Reuse one working
directory during a session instead of a new copy per attempt.

The verdict is exactly one of:

- **Clean**: worktrees reaped, nothing uncommitted, every PR merged, the work on
  trunk, and no open item classed URGENT or OPEN.
- **Not clean**: name what is outstanding and why.

| Common leftover | Handling |
|---|---|
| A worktree for merged work | `foremain worktree reap`, then `--apply` |
| A one-off script written around a blocker | Delete it once the blocker is fixed |
| Key material, certificate bundles, archives in temp space | Remove |
| Commits on `track/<name>` missing `[track: <name>]` | Amend; push with `--force-with-lease` |

### Open items: classify every one

Every open item has one scope, one class, an owner, and how it resolves.

| Scope | Meaning |
|---|---|
| **This session** | Created, touched or owed by this session's work |
| **Outside this session** | Pre-existing or someone else's; seen during the checks |

| Class | Meaning | Effect on the verdict |
|---|---|---|
| **URGENT** | Needs a person now, or something breaks or stays broken | Listed first; **Not clean** |
| **OPEN** | Unresolved work this session owns that nothing else tracks | **Not clean** |
| **ASSIGNED** | Open, with a named owner and a tracked home (PR, issue, track record) | Compatible with **Clean** |
| **BY DESIGN** | Left open by the planned sequence at this stage (a soak, a phase gate); say what resolves it | Compatible with **Clean** |

- A Clean verdict never appears beside an OPEN or URGENT item.
- "Resolves by" is something a reader can look up: a PR number, an issue, a track
  name, a command. Never "later".
- Before settling for OPEN, run the `loose-end` skill: a filed item has an owner
  and becomes ASSIGNED.
- Items that are not this session's are ASSIGNED to their owner. OPEN and URGENT
  are only ever this session's; a truly urgent outside item is escalated to its
  owner and recorded as ASSIGNED with that escalation named.
- Two tables, **This session** first, columns Class, Item, Owner, Resolves by. An
  empty group is one line ("Outside this session: none").
- An item that cannot be classified is OPEN.

## 2. Corrections become mechanisms

List each correction the person made during the session and the mechanism it
produced, so the same mistake is caught by something other than memory:

| Correction | Mechanism |
|---|---|
| <what was wrong, in one line> | hook, lint or CI check, instruction-file line, memory entry, loose end (with its number), or "none" and the reason |

Prefer a mechanism that runs (a check, a guard) over one that has to be read
(an instruction line). This practice is borrowed from Mitchell Hashimoto's
"harness engineering", OpenAI's harness-engineering write-up and Every's
compound engineering loop.

## 3. Session record

Every prompt from the person, in order. Paraphrase prompts over 20 words. A
five-word paraphrase of what each turn produced. Include the turns where the
person corrected course: this is a record, not a highlight reel.

| # | Asked | Did (5 words) |
|---|---|---|

## 4. Cold-read report

Write a report a person who was not in the session can follow. Where the
harness can publish an HTML page, start from `report-template.html` beside this
file: copy it to the session's temp directory, replace every capitalized
placeholder, delete unused rows, and publish it; do not hand-write a new page.
Otherwise write Markdown. Both have the same shape, in this order:

1. **Verdict**: Clean or Not clean, two sentences, three or four facts with
   numbers.
2. **Open items**: the two tables from part 1, URGENT first.
3. **What changed**: at most about eight rows of area, change (PR, file, host),
   how it was verified.
4. **Corrections and mechanisms**: the table from part 2. Omit if none.
5. **Session record**: the table from part 3 (collapsed in HTML).
6. One line listing the checks that were run.

Content rules:

- Anchor on real names: files, PR numbers, record IDs, commands, hosts. A reader
  can look those up; invented shorthand cannot be looked up.
- Do not coin vocabulary, and do not over-abstract: "the config change" with no
  file or key is as useless as jargon.
- Tables over prose. No process narration, no self-description.
- Where a record ID appears, add a clause saying what it is.

## 5. Leave a cold start when anything is unfinished

If the verdict is Not clean, or a service was stopped for the break, leave a
marker with `foremain coldstart leave` before ending (see `coldstart`). Never
hand the person restart steps.

## Compose with

- `foremain track release <name>`: records the track's outcome; this skill checks
  the repo. Do both.
- The reviewer (the `reviewer` skill, or the harness's reviewer agent) runs before
  a PR opens.
