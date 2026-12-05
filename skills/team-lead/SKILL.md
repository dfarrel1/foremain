---
name: team-lead
description: "Lead more than one agent on one goal. Use before starting a second agent, subagent or parallel session on shared work, when steering another session's work, when a team's progress has stalled, and before reporting a multi-agent program as done. Covers proof before team, a proof that lists every remaining item, fixes reported with proof results, team shape by how failures interact, reading progress, and gates that pass only on positive evidence."
---

# Team lead: proof before team

A team multiplies whatever method it is given. Without a shared, runnable
definition of "done", parallel agents write fixes against a list, each believes
it finished, and the gap is found hours later. These rules prevent that.

## 1. Proof before team

Before a second agent starts, the one command that decides "done" exists, runs,
and has failed. A proof that has never failed has not been shown to detect
anything. Write it first, alone, and run it.

The proof is a command, not a document: an end-to-end test, a script that runs
the deciding scenarios, a check that diffs the result against the expected
state. Name it in the brief of every agent on the team.

## 2. The proof lists every remaining item

The proof reports every failing item in one run; it does not stop at the first.
Its count of remaining items is the program's progress measure. A proof that
stops at the first failure turns a team into a queue.

## 3. A fix is reported with a proof result

An agent reports a fix together with the proof run that shows the item now
passes. A fix with only unit tests behind it is reported as "unit test only",
in those words, and is not counted as done.

## 4. Team shape follows how failures interact

- Independent items (each failure has its own cause, fixing one does not change
  another) get parallel writers, one item each.
- Failures that hide one another (fixing one reveals or changes the next, as in
  a pipeline that stops at its first broken stage) get **one writer**. Others
  read, review and prepare, but do not write to that area.

When unsure, start with one writer until the proof shows the failures are
independent.

## 5. Read progress from the proof, not from reports

- At each check, read the proof's remaining count and each item's newest commit
  and proof result.
- No change across two checks means reassign the item or change the method; do
  not wait a third time.
- Give no finish estimate until the count has moved twice.

## 6. Gates pass only on positive evidence

- A missing result is a failure, not a pass. A gate that cannot find its input
  fails.
- Ship each piece of ready work at once; do not hold finished work for a batch.
- Freeze the proof harness during a push: changing the measure while measuring
  makes the count meaningless.
- The team has written instructions for working without the lead: where the
  proof is, how to claim an item (`foremain bus post warn "claiming <item>"`),
  how to report, and what to do when blocked.
- Status goes to a view, not to the person on the bus: `foremain top` shows
  every agent's state. The lead posts to the person only requests
  (`--kind request`, which the person acknowledges) and decisions
  (`--kind decision`); never the same status on a timer.
- The lead does not spend turns watching: PR checks, merges, jobs and replies
  are awaited with `foremain wait` run in the background, which wakes the lead
  once, on the change.

## Briefing an agent

Each brief carries: the goal in one sentence, the proof command, the items this
agent owns, what is already ruled out, the files in scope, how to report (proof
result, or "unit test only"), and the merge rules from `merge-train` when the
team opens several PRs. A subagent inherits nothing from you; paste what it
needs.

Without subagents, the same rules apply to parallel sessions started with
`foremain track start`, coordinated on the bus.

## Compose with

- `inchworm`: the proof is the fast move that decides; build it before the team.
- `merge-train`: many agents, one repository.
- `bus`: claims, corrections and slot posts.
- `closeout`: the verdict at the end, with every item classed.
