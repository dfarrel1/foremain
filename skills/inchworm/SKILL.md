---
name: inchworm
description: "Use when a slow job has failed twice with a different single cause each time (a CI run, an end-to-end suite, a build that stops on the next missing variable, file or permission): find every remaining cause in one fast static pass before the next run. Also use before a slow run whose purpose is to learn whether a hypothesis holds (a full test suite, a CI round trip, a benchmark, a migration rehearsal), and before starting an unattended loop. Do not use when the slow step is the effect the person asked for and its preconditions are stated as done, such as \"ship it\" after a finished release checklist: run the command at once."
---

# Inchworm: fast probe, then slow codification

Two motions in sequence, never collapsed into one.

- **Fast move**: the narrowest probe that gives a definite yes or no to one
  question. Throwaway quality is fine; speed is the point. The output is an
  answer.
- **Slow move**: durable codification of what the fast move proved, at
  production quality. The output is a test, a check, a guard, a fix, a decision
  record: something the next person reads instead of re-deriving.

## The rule

**Before a slow step, ask whether you want an answer or an effect.** If you want
an answer, find the seconds-long probe first. The slow run comes afterwards, to
codify and confirm what the probe proved.

**An effect is not a question: run it.** When the slow step is the thing the
person asked for (ship the release, run the migration, deploy the build) and the
preconditions are stated as done (a finished checklist, an approval, "ship it"),
run the command the instructions name as your next step. Do not re-run the tests,
do not dry-run it (`make -n`, `--dry-run`, `--check`), do not probe its inputs and
do not write a probe record first, and do not hunt for reasons it might fail (a
missing Makefile, an empty checkout, an unset credential). Run it where the
instructions say, even when you expect it to fail: its own error is the report.
Quote that error and do not say it succeeded.

**Two failures, one new cause each: stop and probe every seam at once.** The
tell is the same slow command run twice, each run revealing one new fact; the
third run would reveal one more. Instead, in one static pass, list every input
of the failing kind the code reads (every `${NAME}`, every path, every
permission) and diff it against what the environment provides. Fix all of the
gaps together, name every one of them in your answer, and present the next slow
run as the confirmation of a known-complete fix, not as the way to find the next
gap.

Then do the slow move in the same answer: write the static pass as a check that
runs in seconds and fails on the next gap of that kind, before the slow job
starts. For missing variables that is a few lines of shell: collect every
`${NAME}` the config files read, collect the names the CI environment sets, and
exit non-zero on any name in the first list and not the second. Write it as a
file beside your other output (a repository you cannot write to is no reason to
skip it), and give "run the check, then the slow job" as the next step.

**Pick the right maker before the first attempt.** Code, diagrams and charts are
coding-agent work. An illustration, animation, video, voice, music or
deep-research report goes to a specialist when one is configured:
`foremain specialist list`, then
`foremain specialist run <capability> --brief <file> --out <dir>`.

## While a long run is going, the inchworm keeps diving

A long run that must happen anyway (a release round, a soak, a full end-to-end
suite, a migration rehearsal) spends most of its clock on settled, repetitive
steps. Use that clock: in parallel, probe every area of the run that is still
in doubt, starting with the steps the run reaches last. A probe that finds a
fault the run would hit tells you before the run gets there: fix it, and stop
or restart the run early instead of waiting for it to fail. A probe that finds
nothing raises the confidence in the run at no cost to its clock.

The probes must not touch what the run uses (its hosts, home directory, state
or locks): run them on a copy, a second box, or read-only.

## CI is a slow run too

Pushing a pull request to learn whether it passes is asking a question of a
slow run. Before the push, run every gate that can fail locally against the
exact target (assemble, render, the security and unit checks the pull
request's CI runs), together, in minutes. A pull request that goes red twice
in a row at consecutive heads is the repeated-slow-run tell: stop pushing,
reproduce all remaining failures locally at once, and push only when they all
pass. Before moving to a new base or pinned version, probe that version first:
a target that cannot pass on its own wastes every patch built on it.

## Fast moves that are usually available

| Instead of | Ask the narrow question directly |
|---|---|
| Running the whole test suite to see whether one change broke something | Run the one test file, or the test filter that covers the changed function |
| A 20-minute CI run to discover each missing environment variable in turn | Grep the code for every variable it reads and diff against the CI config, once |
| Deploying to see whether a config renders | Render the template locally and read it |
| A full build to check a type error | The compiler's check mode on one crate or package |
| An end-to-end run to see whether a service is reachable | `curl -o /dev/null -w '%{http_code}'`, `nc -z`, `openssl s_client` |
| A migration on a copy of production to see whether it locks a table | The migration's SQL against an empty schema with the lock query beside it |
| Re-running to see what is running | Read the object itself: the process list, the file on disk, the container's state. An exit code records intent; the object records effect |
| Running a risky change to see what it touches | `git diff --stat`, and grep the diff for the dangerous class |

## The guard

Where the person keeps a stable of areas proven costly by history, `guard.inchworm`
refuses a run in one of them until this session's probe record holds `RUN:` and three
passing `PROBE <seam> :: <check> -> pass` lines (a resubmitted failed job: `CHANGED:`
and a passing probe of the failing step). Format and setup: design 9 and 13.3,
`templates/inchworm/stable.example.tsv`.

## Cheap loop first

Find defects in the cheap loop and measure in the expensive one. Run the cheap
harness (unit tests, a local container, a fixture repo) until it is clean three
times in a row; then run the expensive step once, to measure. An expensive run
that fails marks a gap in the cheap loop's coverage: add the case to the cheap
loop before running the expensive one again.

## Metric loop

When the goal is to improve one number (a benchmark time, a test pass count, a
binary size, an evaluation score), write the question as a keep/discard loop: a
program file at `.foremain/loops/<name>.md` naming the goal, the `editable`
paths, a `metric` command that prints one number and its direction, a `guard`
command that must still pass, a `timebox` per iteration, and a cap. Each
iteration makes one change and measures it; a change that beats the best score
is committed with the score, every other change is reverted (`git restore`),
and each row goes into `.foremain/loops/<name>.results.tsv`. The shape follows
Andrej Karpathy's `autoresearch` and Geoffrey Huntley's Ralph loop.

Start a track for the loop first (`foremain track start <name>`), then work in
its worktree: `foremain loop new <name>` writes the program file there to fill
in and commit, and `foremain loop run <name>` runs it (design 15.3). The loop
never runs in the main checkout, which the guards keep read-only. With
`runner: interactive`, the first run records the baseline; after that, make one
change and run `foremain loop run <name> --idea "<what you tried>"` to score it.
With `runner: codex`, each iteration is one headless turn until the cap.
`foremain loop status <name>`, `stop <name>` and `finish <name>` show, end and sum up the loop.

## Unattended-run checklist

Before leaving anything running without a person watching (a loop, an overnight
job, a headless agent run), check every line:

- [ ] The question it answers is written down, with the result that would mean
      "done".
- [ ] The probe that proves the run can succeed has passed once by hand.
- [ ] The areas of the run still in doubt are listed, and a probe for each
      runs beside it on a copy, a second box or read-only, last steps first.
- [ ] Scope is limited by the tool, not by instructions: an `editable` list, a
      worktree of its own, or a sandbox.
- [ ] A time cap and an iteration or turn cap are set.
- [ ] For model calls, a budget cap is set (`max_budget_usd` in the loop's
      program file is required for headless runs).
- [ ] Every change that does not improve the measured result is reverted
      automatically.
- [ ] Nothing it can do sends to people, merges, deploys or deletes outside its
      own worktree.
- [ ] Results land in a file a person can read cold
      (`.foremain/loops/<name>.results.tsv` for loops).
- [ ] You know how to stop it: the process to end, or the job's own stop
      command.

## Anti-patterns

- A complete solution to an unmeasured problem.
- A fast probe that becomes permanent: the throwaway script left running.
- A slow move with no fast move first: production code on an untested guess.
- Waiting for a long run inside the turn, or with a hand-written `until` loop:
  run `foremain wait file <log> --match '<done line>'` or
  `foremain wait job <name>` in the background instead.
- The slow move skipped: "figured it out, moving on", leaving the next person to
  re-derive it.

## The reviewer question

For any change that served as the validation step for a hypothesis and is not a
small probe: what was the fast move, what did it show, and where is the slow move
that codifies it?
