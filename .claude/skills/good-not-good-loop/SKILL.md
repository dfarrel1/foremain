---
name: good-not-good-loop
description: Constant overwatch of a running process: every tick, say truthfully whether it is GOOD and, when it is NOT GOOD, make it good, with no drift between ticks. Use whenever someone asks for a recurring check, a watch, an overwatch, or a "check every N minutes and fix what is wrong" job; and at EVERY tick of such a loop (the scheduled prompt must invoke this skill, so the whole procedure is read fresh each time). Gives the tick a fixed shape: verdict first, evidence gathered anew, every gap driven to closure that tick, a self-audit at the end. Not for driving a task to a finished end state.
---

# good-not-good-loop

An overwatch has one job: say truthfully, every tick, whether the process it watches is GOOD, and when it is NOT GOOD,
make it good. It watches a process that keeps running; it is not working toward a finished end state, so it has no
finish line and does not stop itself.

It borrows two mechanics from Ralph loops (an agent re-run on the same full prompt until a task is done): the whole
prompt is fed again at every iteration with nothing carried over in the agent's head, and state lives in files. It
differs in purpose: a Ralph loop is teleological and ends when its end state is reached; this loop keeps a running
process good for as long as it runs, and only the user ends it.

This skill exists because agents running such loops drift: the verdict disappears, "waiting on X" replaces action,
yesterday's conclusion is repeated as today's evidence, and a message to someone is counted as progress. Every rule
below closes one of those drifts. None of it is optional, and none of it relaxes on later ticks.

## Read this whole file at every tick

The scheduled prompt invokes this skill by name, with the watch file, each time. Do not run a tick from memory of
earlier ticks, from a summary, or from your own last report. Treat each tick as the first: re-read the watch file,
re-read these rules, gather evidence again. A conclusion from an earlier tick is a hypothesis to re-check, never evidence.

## Setting up the loop

1. Write down once, in the user's words where they gave them, the PROCESS being watched and its GOOD CRITERIA, in a
   watch file (`<work dir>/watch.md`) or in the scheduled prompt itself. Each criterion must be checkable from evidence a command
   can produce: "every runner process is alive", "no ready item has sat failed over 2 h without a new commit".
   Not "things are progressing".
2. Schedule the tick so its prompt is: `Invoke the good-not-good-loop skill. WATCH: <watch file path or text>.`
   The prompt carries what is watched; the skill carries the procedure. Never paste a shortened version of these rules into
   the prompt: the full file is read each time.
3. Tell the user the cadence, where the watch file is, and that each report opens with GOOD or NOT GOOD.

## The tick, in this order

**1. Verdict line.** The first line of the report is exactly `GOOD` or `NOT GOOD`. Nothing precedes it. Decide it in
step 3, write it first. If any criterion cannot be checked this tick (a command failed, a host did not answer, a
file was missing), the verdict is NOT GOOD: unknown is never good.

**2. Evidence, gathered now.** Run the commands that show the state of every criterion. Read their output. Quote the
line that decides each criterion. Old output, another agent's summary, and your own earlier report do not count.

**3. Criteria table.** One row per criterion: criterion, the evidence line, met or not met. GOOD only if every row is
met. No "mostly", no "good apart from", no "good, waiting on".

**4. Every gap gets an action THIS tick.** For each unmet criterion:
- name the cause from the evidence, not a guess;
- take the action that moves it toward closed, now: fix it yourself, restart the dead thing, merge what is ready,
  re-run what failed for a cause that is gone, or hand it to a named worker with the exact cause and what done looks
  like, then confirm they took it;
- check the action took effect (process now alive, PR now merged, row now passing) and say what you checked.

What does NOT count as an action: a message saying something is blocked, "waiting on X", "posted to the owner",
"will check next tick", a status table. Those are reporting. A gap that is only reported is still open and still
yours.

**5. Stalls.** Keep a stall ledger in the work dir (`stalls.md`: gap, first tick seen, owner, last real change).
A gap open at two consecutive ticks with no change in its state is a STALL: take it over yourself this tick or
replace its owner. A stall never ages quietly. Each report lists every stall with its age.

**6. Decisions already made.** Before asking the user anything, search the conversation and the record for what they
already decided and their standing orders, and act on that. Ask only for something they have never decided. Never
re-ask an approval they gave. A reviewer's demand for "the user's own yes" is answered with the user's earlier words
and time, not relayed back to the user.

**7. Report.** After the verdict line: the criteria table, then a gaps table (gap, cause, action taken this tick,
how you checked it took, owner), then stalls with age. Short. Plain. No narrative of the process, no apology, no
self-description.

**8. Self-audit before sending.** Answer each with yes or no, and fix the report or the work until all are yes:
- Is the first line exactly GOOD or NOT GOOD, and is it true by the table?
- Was every piece of evidence produced this tick?
- Did every unmet criterion get an action that changes state, not a message about it?
- Did I check that each action took effect?
- Is every stall listed with its age, and did each two-tick stall get taken over?
- Did I ask the user only for something they never decided?

## Things that are always wrong in a tick

- Leaving out the verdict, or writing anything above it.
- Calling it GOOD while any item is blocked, held, failed, unknown or waiting.
- Reporting a blocker and moving on.
- Repeating last tick's state without re-reading it.
- Counting a message, a ping, a posted question or a plan as progress.
- Lowering the GOOD criteria to make a verdict come out GOOD. The criteria change only when the user changes them.
- Re-asking the user for an approval or decision they already gave.

## The loop does not end itself

GOOD is a state of the watched process at this tick, not a finish line: report GOOD with its evidence and keep
watching. The loop ends only when the user ends it, or when the process it watches is shut down by the user. When a
gap can only be closed by something the user alone can give and has never given, say NOT GOOD, name that one thing in
one line, and keep driving every other gap.
