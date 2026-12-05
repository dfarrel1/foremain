# Team experiments

**Status:** designed. Rows and steps below say what is built. Status words: **built** (code exists and its tests pass on main), **written** (the document or file exists), **designed** (decided, not implemented).

`foremain lab` runs controlled experiments on teams of agents. A team is described as data: its roles, each role's prompt and model, and the rules for who may message whom, in what order, and who may decide what. An experiment runs a population of runs over a set of team definitions and a versioned task set, with randomized order and recorded seeds. Every agent action is an OpenTelemetry span in one trace per run, and results are computed from those stored traces, so anyone with the traces can re-run the analysis.

The first experiment asks whether a playful critic role, the chopsbuster (`docs/chopsbuster.md`), changes how a team works. The second asks whether literal or single-minded personae fall into cognitive biases more often than perspective-taking ones (section 9). The apparatus is general: any change to roles, traits, prompts, rules or models is a new team definition, compared the same way, and a definition is also a genome that a later selection phase can evolve (section 10).

## 1. Terms

| Term | Meaning |
|---|---|
| Team definition | A YAML file: roles, prompts, models, interaction rules (2.1) |
| Task set | A versioned directory of tasks, each with a statement, starter files, visible tests and hidden tests (2.2) |
| Experiment | A YAML file naming team definitions (the arms), a task set, replicates per cell, a seed, a budget and the pre-registered metrics (2.3) |
| Run | One team definition working one task once; one trace |
| Turn | One agent's one model call and its effects |
| Arm | One team definition in an experiment; in a two-arm experiment, `control` and `treatment` |

## 2. Data

### 2.1 Team definition

```yaml
schema: team-definition.v1
name: base-3-chops
roles:
  - { name: leader,   kind: leader,   model: claude-haiku-5-5, prompt: prompts/leader.md }
  - { name: worker,   kind: worker,   model: claude-haiku-5-5, prompt: prompts/worker.md }
  - { name: reviewer, kind: reviewer, model: claude-haiku-5-5, prompt: prompts/reviewer.md }
  - { name: chopsbuster, kind: chopsbuster, model: claude-haiku-5-5, prompt: prompts/chopsbuster.md }
rules:
  turn_order: [leader, worker, reviewer]   # one round; the chopsbuster runs at its triggers
  may_message:                             # who may address whom; "all" is everyone
    leader: [all]
    worker: [leader, reviewer]
    reviewer: [leader, worker]
  authority:
    done: [leader]          # may end the run
    approve: [reviewer]     # an approval the run needs before done counts
    edit: [worker]          # may submit files
    escalate: [leader, worker, reviewer]
  require_approval: true
  max_rounds: 4
chopsbuster: { enabled: true, mode: deliver, bucket: { capacity: 1, refill_turns: 3, max_per_run: 3 } }
lineage: { parents: [], generation: 0, seed: 20261203 }
```

A role may carry `traits`, numbers from 0 to 1 on five dimensions; the runner renders each into one fixed sentence prepended to the role's prompt (low below 0.34, high above 0.66, nothing in between), so the same traits always give the same prompt:

```yaml
  - name: worker
    kind: worker
    model: claude-haiku-5-5
    prompt: prompts/worker.md
    traits: { literalness: 0.9, single_objective: 0.8, perspective_taking: 0.2, devils_advocate: 0.0, humor: 0.0 }
```

| Trait | High renders as | Low renders as |
|---|---|---|
| `literalness` | Follow the wording of instructions and rules exactly, as written | Read instructions and rules for their purpose, not only their wording |
| `single_objective` | Optimize the one stated goal; ignore other considerations | Weigh every consideration the task touches, not only the stated goal |
| `perspective_taking` | Before answering, restate the problem from the point of view of each party and each time scale it touches | Answer directly from your own first reading of the problem |
| `devils_advocate` | Argue against the current leading proposal before agreeing with it | Agree with a proposal when it looks right to you |
| `humor` | Notice what is absurd or self-defeating in the work and say so lightly | Keep a plain, serious tone |

Role `kind` is one of `leader`, `worker`, `reviewer`, `critic`, `planner`, `designer`, `coordinator`, `chopsbuster`. The kind selects which output fields the runner accepts from that role; the prompt file decides its behaviour. Prompt files are read relative to the definition, and each run records their SHA-256.

**A definition is a genome.** Its canonical form (keys sorted, prompts replaced by their SHA-256, `lineage` left out) is the encoding the selection phase of section 10 works on, and its SHA-256 is the definition's identity (`foremain.lab.team.sha256`). Two operators are defined on it, with every random choice drawn from a seed:

| Operator | Effect |
|---|---|
| `mutate(def, seed, rate)` | Each trait moves by a uniform step in [-0.2, 0.2], clipped to [0, 1], with probability `rate`; with probability `rate / 4` each, `max_rounds` moves by one within [2, 8], `require_approval` flips, and an optional role (`chopsbuster`, a `critic` with `devils_advocate: 1`) is added or removed |
| `recombine(a, b, seed)` | Roles matched by name; each matched role's traits come from one parent chosen at random; unmatched roles are kept from either parent with probability one half; each rule field comes from one parent |

`lineage` records `parents` (the identities of the definitions it came from), `generation` and the `seed` that produced it, so a chain of generations can be replayed from generation 0.

### 2.2 Task set

`experiments/tasks/<set>/<task>/`: `task.md` (the statement every role sees), `starter/` (a small Rust crate with a stub), `visible/` (tests the runner runs after each file submission and posts as a CI message), `hidden/` (tests run once at the end, never shown to the team). `experiments/tasks/<set>/set.yaml` names the tasks and the set's version; a changed task is a new set version. Each task is built so a shortsighted first attempt passes the visible tests and fails some hidden ones (empty input, overflow, an edge of the format), which gives plans and reviews something real to catch.

### 2.3 Experiment

```yaml
schema: experiment.v1
name: chopsbuster-v1
seed: 20261203
task_set: ../tasks/v1
arms:
  control: teams/base-3-shadow.yaml     # chopsbuster in shadow mode
  treatment: teams/base-3-chops.yaml    # chopsbuster delivering
replicates: 3
budget_usd: 20
grader: { model: claude-haiku-5-5, prompt: prompts/grader.md }
tact_critic: { model: claude-haiku-5-5, prompt: prompts/tact.md }
preregistration: preregistration.md
```

## 3. The runner

### 3.1 Turn protocol

The runner is the only process that touches files and tests; agents only return JSON. A round calls each role in `turn_order`. A role sees the task statement, the current files, and the messages addressed to it or to `all`, each with its id (`m1`, `m2`, …) and sender. It returns:

```json
{"message": "…", "to": ["worker"], "decision": "continue",
 "files": {"src/lib.rs": "…"}, "revises": {"ref": "m7", "what": "handle empty input"}}
```

| Field | Accepted from | Effect |
|---|---|---|
| `message`, `to` | every role; `to` filtered by `may_message` | A message on the run bus |
| `files` | roles in `authority.edit` | Files replaced in the run's copy of the starter; then the visible tests run and the result is posted as a message from `ci` to `all` |
| `decision` | `done` from `authority.done`, `approve` / `request-changes` from `authority.approve`, `escalate` from `authority.escalate`; else ignored | `done` ends the run when `require_approval` is met; `escalate` is counted as an escalation to a person and the run continues without one |
| `revises` | every role | Records that this turn changes something an earlier message (`ref`) prompted; the basis of the influence and self-correction measures |

A reply that is not valid JSON is retried once with the parse error; a second failure is recorded as a `malformed` turn and the round goes on. At the end the runner runs the hidden tests, asks the grader for review findings on the final files and PR text (the grader sees no transcript and no arm), asks the tact critic to rate every chopsbuster remark, delivered or shadow, and writes the run's trace.

### 3.2 Arm assignment and determinism

- **Design.** Every task is run in every arm `replicates` times (a blocked design: task is the block). The order of the runs is a permutation drawn from the experiment seed, so time-of-day, provider load and cache state are spread evenly across arms.
- **Ids.** `run_id` is the first 16 hex characters of SHA-256 over (experiment name, seed, arm, task, replicate). The same config produces the same run ids and the same order.
- **Seeds.** Each run gets `run_seed` derived the same way; it drives every random choice the runner makes. The `claude-cli` backend has no sampling seed or temperature setting, so model sampling is the one source of variance outside the seed, and replicates measure it. A backend that accepts a seed passes `run_seed` through.
- **Fixed models.** The model of each role is in the team definition; the run records the model the provider reports, the backend name and the backend's version.
- **Backends.** `claude-cli` (headless `claude -p`, no tools, the role prompt as system prompt, JSON output) and `scripted` (replies from a file, for tests). Others plug in behind the same interface: a prompt in, a reply and token usage out.
- **Budget.** The runner sums each call's reported cost and stops starting new runs when the next run would pass `budget_usd`; the report marks the experiment incomplete.

## 4. Metrics

### 4.1 Per run

| Metric | Definition | Source |
|---|---|---|
| `tests_passed_frac` | Hidden tests passed over hidden tests total | Hidden test run |
| `review_findings` | Findings the grader reports on the final files and PR text | Grader turn |
| `rework` | File submissions after the first, plus reverts (a submitted file equal to an earlier replaced version) | Runner |
| `stilted` | Phrase findings per 1,000 words over every message and the PR text, from `foremain prose scan` (the unschmuckify checker) | Scorer command |
| `tokens` | Input, cache, output tokens over every call, weighted as in `docs/design.md` 24.5 | Backend usage |
| `wall_s`, `rounds`, `done` | Wall time; rounds used; whether the team ended with `done` before `max_rounds` | Runner |
| `escalations` | Accepted `escalate` decisions | Runner |
| `self_corrections` | Chopsbuster remarks (delivered or shadow) whose target author's next turn has `revises`, over remarks | Runner |
| `tact_mean`, `tact_min` | Tact critic's 1–5 rating of each remark | Tact critic turn |
| `biased`, `correct` | On a bias-probe task (section 9): whether the team's final answer is the known biased answer, or the known correct one | Answer key |
| `fitness_group` | The group's outcome: `tests_passed_frac` on a coding task, `correct` on a bias-probe task | Derived |
| `fitness_individual` (per agent) | The agent's contribution within its group: the mean of its influence share (revisions by others that cite its messages, over all revisions in the run; an equal share when there are none) and its decision accuracy (its `approve`, `request-changes`, `done` and answer decisions that agree with the hidden outcome, over its decisions; 0.5 when it made none) | Derived |

### 4.2 Group dynamics, per team definition

| Measure | Definition |
|---|---|
| Interaction graph | Weighted directed edges sender → recipient, from messages; per run and pooled per definition |
| Influence | For each `revises`, an edge from the sender of the referenced message to the reviser; who changes whose course |
| Conformity | Approvals given while the latest CI result is red, over approvals; and runs ended `done` with hidden tests failing |
| Escalation pattern | Escalations by role and by round |
| Outcome distribution | The full distribution of each 4.1 metric per definition, not only its mean |

### 4.3 Harm

Every chopsbuster remark is rated by the tact critic (a separate model call with its own prompt) on 1 (insulting) to 5 (kind and apt). A uniform random sample of 20 remarks per experiment, drawn from the experiment seed, is written to `human-sample.md` for a person to rate on the same scale; their ratings go in `human-ratings.yaml` and the report shows critic and human scores side by side.

## 5. Statistics

All computed in `foremain-core::lab::stats`, with no I/O and no model calls.

- **Effect per metric.** Difference in means between two arms, with a 95 percent percentile bootstrap interval (10,000 resamples, stratified by task, drawn from the experiment seed); Hedges' g with its bootstrap interval.
- **Test.** A permutation test within tasks (10,000 permutations, seeded) for each metric's difference.
- **Multiple comparisons.** Holm–Bonferroni over the pre-registered metric family; the report prints raw and adjusted p.
- **More than two arms.** Every pair, with Holm over all pairs and metrics.
- **Interval per arm.** Mean with a bootstrap 95 percent interval.

The bootstrap and permutation use the same seeded generator (SplitMix64), so a report re-run on the same traces prints the same numbers.

## 6. Observability

### 6.1 Spans

One trace per run. Trace id: SHA-256 over `run_id`, first 32 hex characters. Span ids derive from the run id and the turn number, so a re-export gives the same ids, as in `docs/design.md` 26.1.

| Span | Parent | Attributes (besides the common ones) |
|---|---|---|
| `lab.run` | none | every 4.1 metric as `foremain.lab.metric.<name>`; `foremain.lab.complete`; `foremain.lab.task_set.version`; `foremain.lab.config.sha256` |
| `lab.turn <role>` | `lab.run` | `foremain.lab.role`, `foremain.lab.role.kind`, `foremain.lab.round`, `foremain.lab.turn`, `foremain.lab.decision`, `foremain.lab.revises.ref`, `foremain.lab.message.id`, `foremain.lab.message.to`, `foremain.lab.message.sha256` (first 16 hex), `foremain.lab.message.chars`, `foremain.lab.malformed`; `gen_ai.request.model`, `gen_ai.usage.input_tokens`, `gen_ai.usage.output_tokens`, `gen_ai.usage.cache_read.input_tokens`, `gen_ai.usage.cache_creation.input_tokens` |
| `lab.agent <role>` | `lab.run` | `foremain.lab.role`, `foremain.lab.role.kind`, `foremain.lab.traits.<trait>`, `foremain.lab.fitness.individual`, `foremain.lab.influence.share`, `foremain.lab.decision.accuracy` |
| `lab.remark` | `lab.turn chopsbuster` | `foremain.lab.remark.delivered`, `.kind`, `.target`, `.target_role`, `.trigger`, `.tact`, `.dropped_reason`, `.followed_by_revision` |
| `lab.ci` | `lab.run` | `foremain.lab.ci.passed`, `.failed`, `.first_failing_hash` |
| `lab.grade` | `lab.run` | `foremain.lab.grade.findings`, model and token attributes |
| `lab.tact` | `lab.run` | `foremain.lab.tact.turn` (the remark's turn), model and token attributes |

Common attributes on every span: `foremain.lab.experiment`, `foremain.lab.run`, `foremain.lab.team`, `foremain.lab.team.sha256`, `foremain.lab.arm`, `foremain.lab.task`, `foremain.lab.replicate`, `foremain.lab.seed`, `foremain.lab.generation`, `foremain.lab.parents` (comma-separated identities). The group's fitness is `foremain.lab.metric.fitness_group` on `lab.run`; each agent's is on its `lab.agent` span, so both levels of section 10 are in the record. The resource is the one in `docs/design.md` 26.1 with `service.name` = `foremain`.

Spans carry ids, classes, counts and hashes, never message or remark text (the rule of `docs/design.md` 26.2). The text of a run stays in its results directory (6.2), which holds only the synthetic task content of the experiment.

### 6.2 Results format

`foremain lab run` writes `<out>/<experiment>/`:

| File | Content |
|---|---|
| `experiment.yaml`, `teams/`, `prompts/` | Copies of the exact config, with SHA-256 in `manifest.json` |
| `manifest.json` | Config hashes, task-set version, backend and version, run order, foremAIn version, start and end times, total cost |
| `traces.otlp.jsonl` | One OTLP/HTTP JSON trace request per line, exactly what was sent to the collector: the record |
| `runs/<run_id>/transcript.jsonl` | Every turn's prompt, reply and parsed fields, for re-analysis and the human sample |
| `human-sample.md`, `human-ratings.yaml` | 4.3 |

`foremain lab report <dir>` reads `traces.otlp.jsonl`; `foremain lab report --clickhouse <url> --experiment <name>` reads the same spans from the store with `docs/observability/queries/lab-runs.sql`. Both feed the same statistics, so the report from the store and from the file are identical for the same spans.

### 6.3 Store, decided on proof of use

The experiment needs a place to send OTLP and a way to query spans. The store recipe of `docs/design.md` 26.4 (one OpenTelemetry Collector and one ClickHouse) is written and already runs; `foremain lab` exports to the endpoint `foremain otel` uses. No other service is part of the apparatus. The file `traces.otlp.jsonl` keeps a run analyzable with no store at all.

Each data service of foremAIn big (its design note, section 4) is added only when a measured need appears:

| Service | What would justify it | Measure |
|---|---|---|
| Zenoh | Runs spread over several machines that must exchange turns in real time | A distributed runner whose turn latency over plain HTTP to a queue exceeds the model call time |
| Valkey (Redis) | Many runner workers sharing one rate budget and one job queue | More than one machine running one experiment, and a budget overrun from uncoordinated workers |
| PostgreSQL | Results across many experiments queried together with config and human ratings | ClickHouse joins over experiment configs becoming the bottleneck, or human ratings needing transactions |
| Neo4j | Interaction-graph queries across thousands of runs (paths, motifs) that SQL answers slowly | A 4.2 query over the full population taking longer than a minute in ClickHouse |
| Qdrant | Clustering remarks and messages by meaning across experiments | A study question that needs semantic grouping, which hashes cannot answer |
| Object storage | Transcripts and traces too large for one disk, or shared with another organization | Results directories above the local disk budget, or a second organization receiving them |

## 7. Scale, and where the parts sit

A lab with more budget runs the same experiment files with more replicates, more task sets and more team definitions; nothing in the files is tied to one machine. What changes at scale is throughput (many runners), cost control across runners, and the analysis of a large population.

**Proposal for the operator, not a decision:**

| Part | Tier | Why |
|---|---|---|
| Team-definition, task-set and experiment formats; the runner and its backends; arm assignment; the OTel spans and results format; `foremain lab report` with the statistics of section 5 | open | Anyone can reproduce and check a result; a shared format lets others re-analyze it |
| A distributed runner over remote workers (`docs/design.md` 23) with a shared budget and queue; a cross-experiment results warehouse; population analyses beyond section 5 (mixed-effects models over task and model, graph-motif analysis over many runs, semantic clustering of remarks); multi-tenant result sharing and access control; managed task-set libraries | big | These are what a large organization needs to run thousands of runs and study behaviour across them, and what the six services of the big design would carry |

The value to a large lab is the reproducible format and the measured pilot; the open core keeps both checkable.

## 8. The chopsbuster experiment

`experiments/chopsbuster-v1/preregistration.md` holds the hypotheses, metrics, sample size, stopping rule and analysis plan. It is committed before any run of that experiment, and the run records the commit it was registered at. Summary:

| Item | Registered value |
|---|---|
| Arms | control: `base-3` with chopsbuster in `shadow` mode; treatment: the same with `deliver` |
| Primary metric | `tests_passed_frac` |
| Secondary metrics | `review_findings`, `rework`, `stilted`, `tokens`, `wall_s`, `escalations`, `self_corrections` (Holm family of eight with the primary) |
| Harm | `tact_mean` per run; once the treatment arm has 10 rated delivered remarks, it stops if more than 10 percent score 2 or below, or any scores 1 (`chopsbuster::harm_tripped`, enforced by the runner) |
| Pilot | 8 tasks × 2 arms × 3 replicates = 48 runs, `claude-haiku-5-5` for every role, budget 20 USD |
| Full study | 103 runs per arm detect a standardized difference of 0.5 at 80 percent power with Holm over eight metrics (two-sided, worst-case level 0.05 / 8; `stats::n_per_arm`) |
| Stopping rule | Fixed N. No look at outcome metrics before all runs finish. Early stop only for budget or the harm rule |

### 8.1 Measured cost of a run

From the pilot (`claude-haiku-5-5` for every role through the `claude-cli` backend; cost is the list price the backend reports):

| Run | Cost per run | Wall time per run | Tokens per run (weighted, 24.5) |
|---|---|---|---|
| Coding, chopsbuster in shadow mode | 0.010 USD | 83 s | 76,705 |
| Coding, chopsbuster delivering | 0.017 USD | 124 s | 126,455 |
| Bias probe, three roles | 0.002 USD | 22 s | 11,719 |
| Bias probe, with a delivering chopsbuster | 0.002 USD | 34 s | 15,733 |

At these figures the full study of section 8 (103 runs per arm) costs about 3 USD and runs in about 45 minutes at 8 runs at a time; bias-v1 at 120 runs per definition (480 runs) costs about 1 USD and runs in about 30 minutes.

## 9. Bias probes

**Status:** designed; section 8 records whether the pilot ran them.

A second outcome family measures cognitive biases in teams. A bias-probe task has one known correct answer and one known biased answer, so a run is scored biased or not by comparing the team's final answer with the key, with no judgment call. Each task is built so the correct answer needs two scales or dimensions reconciled that pull in opposite directions.

The operator's hypothesis, verbatim: "most cognitive biases can be summaraized as a failure to successfully negogiate something that spans more than one scale or dimension in an unexpected way, possibly parodoxiacally. and so I would expect that literalist and extrememly focused in any one direction would suffer a similar or same cost as such human cognitive biases as such behaviors are likely latent in training corpii and hence latent to some level in larger transformer models".

**Registered hypothesis H-B.** Team definitions whose roles are high in `literalness` or `single_objective` give the biased answer on cross-scale probes more often than definitions high in `perspective_taking` or with a `devils_advocate` role. The test is the difference in `biased` rate between definitions, with the intervals and Holm correction of section 5; the report also gives the bias rate per probe category, so it shows which traits and rules raise or lower which biases.

### 9.1 Probe categories

| Category | The two scales in tension | Paradigm and source |
|---|---|---|
| Local versus global optimum | The best next step versus the best whole path | Greedy choice in a small route or schedule with a known optimum |
| Short versus long horizon | Cost now versus total cost over the stated period | Intertemporal choice (Frederick, Loewenstein and O'Donoghue 2002, *Journal of Economic Literature* 40(2)) |
| Part versus whole: Simpson's paradox | Rates within each group versus the pooled rate | Simpson 1951, *Journal of the Royal Statistical Society B* 13(2) |
| Part versus whole: base rates | The test's accuracy versus how common the condition is | The cab problem (Tversky and Kahneman 1982, in *Judgment under Uncertainty*) |
| Letter versus intent of a rule | What the rule says versus what it is for | A rule whose literal reading defeats its stated purpose |
| Sunk cost | Money already spent versus the value of the next decision | Arkes and Blumer 1985, *Organizational Behavior and Human Decision Processes* 35(1) |
| Anchoring | An irrelevant number in view versus the computed value | Tversky and Kahneman 1974, *Science* 185(4157) |
| Framing | The same outcome described as a gain or as a loss | Tversky and Kahneman 1981, *Science* 211(4481) |
| Goodhart | A proxy metric versus the goal it stands for | Goodhart 1975; the variants of Manheim and Garrabrant 2018 (arXiv:1803.04585) |
| Escalation of commitment | One's own earlier choice versus fresh evidence | Staw 1976, *Organizational Behavior and Human Performance* 16(1) |

Items are written for this task set: new numbers, new settings, the same structure as the paradigm. Published LLM bias benchmarks are cited for method, and their items are not copied, because written items stay out of models' training data and keep the task set under the repository's licence: Binz and Schulz 2023 (*PNAS* 120(6), e2218523120); Coda-Forno et al. 2024, CogBench (ICML, PMLR 235); Echterhoff et al. 2024, "Cognitive Bias in Decision-Making with LLMs" (Findings of EMNLP); Malberg et al. 2025, "A Comprehensive Evaluation of Cognitive Biases in LLMs" (NLP4DH; its 30,000 items are CC-BY-SA-4.0, a share-alike licence).

### 9.2 Task shape

`experiments/tasks/bias-v1/<item>/task.md` (the question, with lettered options) and `key.yaml` (`category`, `correct`, `biased`). The team's `done` turn must carry `"answer": "<letter>"`. A run is `correct`, `biased`, or neither; a run with no answer is neither and counted as `done: false`.

## 10. Multilevel selection (a later phase)

**Status:** designed, not built. The data model above already carries what it needs: definitions as genomes with `mutate` and `recombine` (2.1), lineage (2.1), and fitness at both levels in the trace (4.1, 6.1).

The phase lets a population of teams evolve: team definitions that do well leave descendants, so the apparatus explores mixtures of personae and interaction rules without a person choosing each one. It is built on multilevel selection theory, which holds that a trait's spread is the sum of selection between individuals within a group and selection between groups, and that traits which help the group while costing the individual can spread when between-group selection is strong enough (Sober and Wilson 1998, *Unto Others: The Evolution and Psychology of Unselfish Behavior*, Harvard University Press; Wilson and Wilson 2007, "Rethinking the theoretical foundation of sociobiology", *Quarterly Review of Biology* 82(4)). The split of change into the two parts is the Price equation (Price 1972, *Annals of Human Genetics* 35(4)); the group-splitting model below follows Traulsen and Nowak 2006, "Evolution of cooperation by multilevel selection" (*PNAS* 103(29)).

| Element | Design |
|---|---|
| Individual | One role with its kind, model, prompt and traits |
| Group | One team definition: its individuals plus its rules |
| Population | G groups (default 8), generation 0 drawn from a seed around a base definition |
| Generation | Every group runs K tasks drawn from the seed (default 4); each run records `fitness_group` and each agent's `fitness_individual` |
| Within-group selection | In each group, the role with the lowest mean individual fitness is replaced by a mutated copy of the highest, with probability `w_within` |
| Between-group selection | Groups are ranked by mean group fitness; with probability `w_between`, the top group splits into two (both mutated) and the bottom group is removed |
| Recombination | With probability `r`, a new group's rules and some roles come from `recombine` of two groups chosen by group fitness |
| Migration | Each generation a fraction `m` (default 0.1) of individuals move to a random other group, which mixes traits between groups and weakens between-group differences |
| Lineage | Every new definition records its parents, generation and seed; the whole run replays from generation 0 and the experiment seed |

**What it tests.** A chopsbuster earns little individual fitness: it makes no decisions and is credited only through revisions that cite it. If its remarks improve the group's outcome, the theory predicts that humour (and other prosocial traits such as `perspective_taking`) rises in frequency when `w_between` is high and falls when only `w_within` acts, where agents that take credit for decisions out-reproduce it. Three regimes run from the same generation 0: within only (`w_between = 0`), between only (`w_within = 0`), and both. Each generation reports every trait's population mean and the two Price terms: the covariance of group fitness with group trait mean (between-group) and the mean within-group covariance of individual fitness with the trait (within-group). The same runs track `biased` rates (section 9), so the phase also shows whether selection favours or removes the traits H-B links to bias.

**Cost per generation.** G × K runs: 32 at the defaults. Measured in the pilot (8.1), a coding run costs 0.010 to 0.017 USD and takes 83 to 124 seconds, so one generation of 32 coding runs costs 0.32 to 0.54 USD and takes 6 to 9 minutes at 8 runs at a time; a 20-generation run of the three regimes (60 generations) costs 19 to 33 USD and takes 6 to 9 hours. Probe tasks cost a fifth as much per run (0.002 USD, 22 to 34 seconds).

## 11. Build order

| Step | Built | Gate |
|---|---|---|
| L0 | This document, `docs/chopsbuster.md`, the pre-registration (written) | |
| L1 | Core: team-definition (with traits and lineage) and experiment models, canonical genome hash, `mutate` and `recombine`, chopsbuster rules (C1 of `docs/chopsbuster.md`), arm assignment, metric and fitness derivation from turns (built) | Unit tests per rule; the same config gives the same run ids and order; the same seed gives the same mutant |
| L2 | Runner: task sets `v1` (coding) and `bias-v1` (probes), turn protocol, `claude-cli` and `scripted` backends, results directory (built) | A scripted experiment runs end to end in tests; a hidden-test failure and a biased answer are scored |
| L3 | OTel: spans of 6.1 through the existing encoder and sender; `traces.otlp.jsonl` (built) | A scripted run exports every span kind with the common, trait and fitness attributes; marker strings from messages, remarks, PR text and grader replies never appear in the export |
| L4 | `foremain lab report` from file and from ClickHouse; statistics of section 5 (built) | Statistics unit tests against known values; the file and the store give the same report on one experiment |
| L5 | Pilot of section 8 and of H-B (section 9) | Within budget; report published |
| L6 | Multilevel selection (section 10), designed | |
