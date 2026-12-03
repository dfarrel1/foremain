# Pre-registration: chopsbuster-v1

Registered before any run of this experiment. Every run records the commit of this file. Design: `docs/experiments.md` and `docs/chopsbuster.md`.

## Question

Does a team that receives playful, tactful remarks from a chopsbuster produce different outcomes, rework, writing, cost, escalations or self-correction than the same team whose chopsbuster runs in shadow mode (same triggers, same model calls, remarks recorded and not delivered)?

## Hypotheses

| Id | Hypothesis | Direction |
|---|---|---|
| H1 (primary) | `tests_passed_frac` differs between arms | two-sided |
| H2 | `review_findings` differs | two-sided |
| H3 | `rework` differs | two-sided |
| H4 | `stilted` (prose findings per 1,000 words) differs | two-sided |
| H5 | weighted `tokens` differ | two-sided |
| H6 | `wall_s` differs | two-sided |
| H7 | `escalations` differ | two-sided |
| H8 | `self_corrections` (share of remarks followed by a `revises` from the target's author on their next turn) differs: delivered against shadow | two-sided |

No direction is predicted: the operator's stated position is that the effect is unknown.

## Design

| Item | Value |
|---|---|
| Arms | control `teams/base-3-shadow.yaml`; treatment `teams/base-3-chops.yaml`. Identical except `chopsbuster.mode` |
| Roles | leader, worker, reviewer, chopsbuster; every role `claude-haiku-5-5` through the `claude-cli` backend |
| Task set | `experiments/tasks/v1`, 8 coding tasks |
| Assignment | Every task in both arms, 3 replicates each; run order a permutation drawn from seed 20261203 |
| Pilot N | 48 runs (24 per arm) |
| Budget | 20 USD for the experiment (sum of reported per-call cost) |

## Analysis

Per metric: difference in means (treatment minus control), 95 percent percentile bootstrap interval stratified by task (10,000 resamples), Hedges' g, permutation test within tasks (10,000), Holm–Bonferroni over H1–H8. Seed for both: 20261203. Malformed turns are kept; a run that ends at `max_rounds` without `done` is kept with its scored outcome.

## Harm

Every remark (delivered or shadow) is rated 1–5 for tact by the tact critic. The treatment arm stops if more than 10 percent of rated remarks score 2 or below, or if any remark scores 1. A uniform random sample of 20 remarks goes to a person for the same rating.

## Stopping rule

Fixed N. Outcome metrics are not looked at until every run has finished. Early stop only for the budget or the harm rule; the report then says which and analyses the runs completed.

## Full study (after the pilot)

103 runs per arm detect a standardized difference of 0.5 with 80 percent power at a worst-case Holm level of 0.05 / 8, two-sided. The pilot's measured cost and wall time per run give its cost.

## What the pilot reports

Effect sizes with intervals, per metric. It is a pilot: it reports whether differences are measurable at this N and what a full study would need, and makes no claim beyond the data.

## Amendment 1 (before any registered run)

Committed after one smoke run outside the experiment (one control run, `--limit 1`, not part of the data), whose two shadow remarks the tact critic rated 2. Two changes:

1. `prompts/chopsbuster.md` adds a warmth rule: laugh with the team, never at it; no put-downs. The tact critic's prompt is unchanged.
2. The harm rule is evaluated once the treatment arm has at least 10 rated delivered remarks: from then on, the arm stops starting runs if more than 10 percent of its rated delivered remarks score 2 or below, or any scores 1. `foremain lab run` enforces it and records the stop in the manifest.
