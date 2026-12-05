# Pre-registration: bias-v1

Registered before any run of this experiment. Every run records the commit of this file. Design: `docs/experiments.md` section 9.

## Hypothesis H-B (the operator's)

Team definitions whose roles are high in `literalness` and `single_objective` give the known biased answer on cross-scale probes more often than definitions high in `perspective_taking` with a devil's-advocate role.

## Design

| Item | Value |
|---|---|
| Definitions | `teams/literal.yaml` (literalness 0.9, single_objective 0.9, perspective_taking 0.1 on every role); `teams/base.yaml` (no traits); `teams/perspective.yaml` (perspective_taking 0.9, literalness 0.1, single_objective 0.1, and the reviewer devils_advocate 1.0); `teams/humor.yaml` (base plus a delivering chopsbuster, humor 0.9) |
| Roles | leader, analyst, reviewer (plus chopsbuster in `humor`); every role `claude-haiku-5-5`; `max_rounds: 2` |
| Task set | `experiments/tasks/bias-v1`, 10 items, one per category of `docs/experiments.md` 9.1 |
| Assignment | Every item under every definition, 2 replicates; order a permutation drawn from seed 20261204 |
| Pilot N | 80 runs (20 per definition) |
| Budget | Shares the pilot's 20 USD with chopsbuster-v1; runs after it, and stops at the cap |

## Outcomes

`biased` (primary), `correct`. Primary contrast: literal against perspective on `biased`. All six pairs are reported with Holm–Bonferroni; per category bias rates are reported descriptively.

## Analysis

Difference in proportions with a 95 percent bootstrap interval stratified by item (10,000 resamples), permutation test within items (10,000), Holm over the six pairs. Seed 20261204.

## Stopping rule

Fixed N; early stop only at the budget cap.

## Full study

Detecting a 20-point difference in bias rate (0.4 against 0.2) with 80 percent power at level 0.05 / 6, two-sided, needs about 120 runs per definition.

## Amendment 1 (before any registered run)

The `humor` arm uses the amended chopsbuster prompt of chopsbuster-v1 Amendment 1 (warmth rule), and the same harm rule: after at least 10 rated delivered remarks, the arm stops if more than 10 percent score 2 or below, or any scores 1.
