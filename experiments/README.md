# Experiments

Controlled experiments on teams of agents, run by `foremain lab`. Each directory holds one experiment: `experiment.yaml` (its arms, seed, task set, replicates, budget and metrics), the team definitions under `teams/`, the role prompts under `prompts/`, and the preregistration written before the first run. `tasks/` holds the versioned task sets the experiments name.

| Directory | Question |
|---|---|
| [bias-v1](bias-v1/) | Do teams whose roles are literal and single-minded give the known biased answer on cross-scale probes more often than teams built for perspective-taking? |
| [chopsbuster-v1](chopsbuster-v1/) | Does a team that receives a chopsbuster's tactful remarks differ in test results, rework, writing, cost or self-correction from the same team whose chopsbuster runs in shadow mode? |

`foremain lab plan <experiment.yaml>` prints the runs in execution order and makes no model calls; `foremain lab run --out <dir> <experiment.yaml>` runs them and writes the results and traces under `<dir>`; `foremain lab report <dir>` prints the comparison from those traces. The design, the metrics and the statistics are in [docs/experiments.md](../docs/experiments.md).
