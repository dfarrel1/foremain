---
name: inchworm-review
description: "The daily inchworm doctrine review: a model run with judgment over the last 24 hours of records (token report, job records, bus, merged pull requests, session transcripts) that asks 'answer or effect?' of every long run and every repeated attempt, names the habits it finds with the session and the cost, lands an enforced fix or a tracked item with an owner for each, and reports to the person unasked. Use when `foremain review inchworm` runs it, when asked for the inchworm review or 'what did we waste yesterday', and on any multi-day program once every 24 hours."
---

# Inchworm review: the doctrine applied to a day of records

Inchworm is a doctrine, not a rule set. Whether a long run was the effect (the
deploy, the release, the timed measurement) or a run used to learn one fact is
a judgment, and a habit forms when nobody makes that judgment. So the doctrine
is applied once a day, over the day's records, by a model with judgment, to
find wasteful habits before they become endemic. A script can count; a
deterministic report is one of this review's inputs, never the review.

Read the `inchworm` skill first. The question is always the same: **answer or
effect?**

## Running it

`foremain review inchworm` does the whole run: it collects the bundle of the
last 24 hours (`--hours` to change it), picks the account with the most room
below its ceiling, runs this skill headless with a turn cap and a wall-clock
cap, checks that the page and its Markdown were written, and posts the page's
path on the bus. `--dry-run` collects the bundle and prints the prompt without
a model run. The keeper starts it once a day when `review.inchworm.at` is set
in foremAIn's config. A session asked for the review interactively runs
`foremain review inchworm --dry-run` for the bundle and then does the review
itself.

## Inputs

The bundle has one section per source the config declares. Typical ones:

| Source | What to look for in it |
|---|---|
| Token report (`otel`: the saved queries of `foremain otel report`) | Sessions with the largest weighted tokens; overhead share; hours idle at a usage limit; contexts over 200k; commands over 60 seconds repeated within 30 minutes |
| A no-model script report of the same morning (`file`) | Its failing thresholds are leads, not findings |
| Job records (`jobs`: a runner's per-job result files) | The same job name submitted again; the same failing step and reason more than once |
| Bus history (`bus`) | Lanes asking the same question twice; claims that sat; "waiting for" posts |
| Merged pull requests (`command`) | What actually closed: the denominator for every cost |
| The program's own count (`command`: a gate, a rows table) | Rows that moved, rows that sat "in part" |
| Session transcripts (`transcripts`) | Long shell calls (tagged WAIT when they are a loop that sleeps or polls), the same command repeated, idle gaps |

A source marked `SOURCE FAILED` is a finding: the review could not see that
category, so it makes no "none" claim about it.

## What to find

For every long run and every repeated attempt in the bundle, ask: did the
session want an answer or an effect? Then look for these habits. The list is a
starting point; the doctrine is the test, so name a habit that is not here when
the records show one.

| Habit | The tell in the records |
|---|---|
| Identical resubmission | The same job, step and reason failing twice or more with nothing changed between |
| A whole run to learn one fact | A 30-to-60-minute run that ended at one refusal a static scan, a rendered template, `nc` or one task alone would have shown |
| Fix-run-fail with one new cause per run | Three runs of one command, each failing on a different single cause |
| Waiting inside a model turn | Long WAIT calls: a session polling a file, a job or the bus in a foreground loop, re-reading its whole context each turn |
| Idle sessions | Long gaps with no record while the session holds a lane, a lock or a claim |
| Rows sitting "in part" | The program's count unchanged while new work opened |
| More lanes than the accounts carry | Hours at a usage-limit menu |
| A long run with no probes beside it | A run of an hour or more that must happen anyway, with areas still in doubt (a step never run before, a new input, a changed host) and no parallel probe of them in the records while it ran; worst when it failed late on one of those areas |
| A pull request pushed red twice in a row without a local reproduction | Two consecutive heads of one pull request failing CI, with no record of the failing gates run locally against the exact target between the pushes; worst when the base or pinned version could not pass on its own |
| Over-application | A probe ritual on creative or ad hoc work, or a gate refusing an effect run: the doctrine also fails when applied where it does not belong |

For each habit found, write:

- **Session and track**: the id prefix, the machine, the lane name.
- **Cost**: minutes or hours, and tokens if the token report shows them.
  Measured from the records, never estimated from memory.
- **The fast move that was available**: the specific probe, in one line.
- **Is it a habit?** Once is an incident; the same shape in two sessions or on
  two days is a habit. Compare with the previous review in the output folder.

## What to do about each habit

The review does not end at a report. For each habit, one of:

1. **An enforced fix**: a hook, a gate, a guard, a runner refusal, a check in a
   script that every session passes through. Make it when it is small and
   reversible, has an off switch and fails open. Before adding a mechanism
   that runs for every session on a machine, probe it against other sessions'
   commands. Open it as a pull request; do not merge it unattended.
2. **A tracked item with an owner**: when the fix is larger, or belongs to
   another session's work. Post it on the bus to that owner
   (`foremain bus post info --to <owner> "<item>"`), with the records that
   show it, and list it in the report with where it is tracked. If another
   session already owns the fix, name that session and do not build a second
   one.
3. **A doctrine edit for the person**: a change to the `inchworm` skill or the
   instruction files is proposed in the report, never written unasked.

## Name your own waste first

If the session running the review, or the review's own machinery, wasted time,
that is the first row.

## The report

Write two files to the output folder, named by the UTC date:

- `<date>.md`: plain text, for the bus and for the next day's review to
  compare against. Its first line is the title; its second line is
  `Top habit: <one sentence>`, which the bus line quotes.
- `<date>.html`: the same content as one short page for the person.
  Self-contained, no external assets, light and dark. In this order:
  1. One line: the day's cost of habits found, against what merged.
  2. **Habits**: a table with columns Habit · Session · Cost · Fast move
     available · Fix (enforced, with its pull request or path; or tracked, with
     owner and where).
  3. **Answered by probe**: runs that were rightly avoided or rightly short.
  4. **What closed**: merged pull requests and the program's count, now
     against 24 hours ago.
  5. **Doctrine edits proposed**: only if any.
  6. **Inputs**: each source and whether it was read; a failed source is named.

Rules for the page: real names (session ids, job names, pull request numbers,
commands), no invented shorthand, no self-praise, no padding, nothing about
being careful. Tables over prose.

## Delivery

The person gets the review without asking. A headless run cannot publish to an
artifact or web host, so delivery is two steps:

1. `foremain review inchworm` posts one bus line, to `review.inchworm.notify_to`
   when set: the page's path and the top habit.
2. The coordinator (an interactive session with publishing tools) publishes
   the page and puts the link where the person reads the day's status. A
   session running this skill interactively publishes it itself and posts the
   link.

## Limits of an unattended run

Every line of the `inchworm` skill's unattended-run checklist applies: the run
has a turn cap and a time cap, writes only its output folder, posts to the bus,
opens pull requests, and never merges, deploys, deletes outside its output
folder or messages a person directly.
