# The prediction seam

The work graph (design section 43, [workgraph.md](workgraph.md)) predicts how long each kind of work takes with one fitted model. The prediction seam is the place where a different model, or several combined, can answer the same question without any other code changing: one request shape, one response shape, one scorer. foremAIn builds the receiving side only. It trains nothing, serves nothing and stores no model.

**Status:** written: the request, response, snapshot and report formats, the fitted priors, the history's own quantiles and the recency-weighted priors as in-process predictors, the fallback rule, the bake-off and its stop rule (`crates/workgraph/src/predict.rs`, no I/O), with unit tests and a test on a frozen snapshot of this repository's own history (`crates/workgraph/tests/bake_off.rs`). Designed, not built: the `foremain predict` commands, predictors that run as a command, ensembles, and the forecast reading the selected predictor.

## 1. Scope

The seam is four things, and the list is closed.

| Part | What it is |
|---|---|
| Contract | A predictor takes a feature row and the history visible when the row started, and returns the duration at nine fixed probabilities, with the model's name and version |
| Predictors | The fitted priors, in process, always present. Any other model is a command that reads request lines and writes response lines. An ensemble is a predictor made of predictors |
| Bake-off | One offline run that scores every configured predictor on a frozen snapshot of history and says which to use |
| Fallback | A predictor that fails, is late or answers badly is replaced by the priors for that request, with a coded reason |

What foremAIn does not do, in this or any later slice:

- Train a model, schedule training or tune one. A model's author trains it however they like and hands over a command.
- Store features. The feature row is computed from the work graph and its history sources when it is needed.
- Learn online. A model changes when its author ships a new version of its command.
- Keep a model registry, host a model, or call a hosted one. A hosted model is reached by a command its author writes.
- Use a GPU, or carry a Python, R or ONNX runtime in the Rust workspace.
- Draw dashboards. The bake-off prints one report.

A model never decides when silent work is woken, reassigned or raised. The ladder of section 43.6 and the probe rule keep using the in-process fit, which is a closed-form function of the graph and its artifacts. The selected predictor feeds the forecast in `foremain dag status` and nothing else.

## 2. The contract

One task exists, `duration`: how long one work item of a kind takes, in seconds.

The **feature row** describes the item with what is known when it starts. Version 1 has four fields. A new feature is a new optional field in this row, so older predictors keep working.

```json
{"kind": "ci", "source": "ci", "started": 1796741837,
 "prior": {"median": 1500, "p90": 3000, "weight": 2.0}}
```

A **request** is one line: the row, the durations of the same kind that had finished before the row started (oldest first, the most recent 200), and the probabilities to answer at.

```json
{"v": 1, "id": 212, "task": "duration",
 "row": {"kind": "ci", "source": "ci", "started": 1796741837,
         "prior": {"median": 1500, "p90": 3000, "weight": 2.0}},
 "history": [{"ended": 1796738012, "secs": 584}, {"ended": 1796740466, "secs": 1731}],
 "levels": [0.01, 0.05, 0.1, 0.25, 0.5, 0.75, 0.9, 0.95, 0.99]}
```

A **response** is one line: the duration at each level, and which model answered.

```json
{"v": 1, "id": 212,
 "quantiles": [498, 541, 566, 640, 905, 1610, 2240, 2480, 3900],
 "model": {"name": "gbm", "version": "2026.12.1", "trained_through": 1796500000}}
```

The answer is a distribution, never a single number. Quantiles at fixed levels are the only representation, because every kind of model can produce them, an ensemble can average them level by level, and the scorer needs nothing else. From them the core derives what the work graph uses: the P10, P50 and P90 it shows, the probability that a duration exceeds a time (linear in the logarithm of the duration between levels), and draws for the forecast. Stall probability is not a second task: it is the ratio of two such exceedance probabilities ([workgraph.md](workgraph.md), "Staleness as a probability"), computed by the core from the same answer.

`trained_through` is for a model trained before it is asked: the end of its training data. A response is refused as `predict-leak` when that time is after the row started, so a model is never scored on outcomes it was trained on.

The four formats are published as `schemas/predict-request.v1.json`, `predict-response.v1.json`, `predict-snapshot.v1.json` and `predict-report.v1.json`.

## 3. Predictors

| Predictor | Runs | Status |
|---|---|---|
| `priors` | in process: the kind's prior updated by the request's history, the fit of [workgraph.md](workgraph.md) | written |
| `empirical` | in process: the history's own quantiles; with fewer than 10 samples, the priors' answer | written |
| `recent` | in process: the priors' fit with each sample weighed by its recency: the newest counts as one observation, and the weight halves every 10 samples back (`Recent::half_life`) | written |
| a command | its own process, any language | designed |
| an ensemble | in process, over other predictors | designed |

**A command.** A predictor is declared in the user configuration as an argument list and a time limit. Adding or replacing one changes configuration, not code:

```yaml
predict:
  use: priors
  backends:
    gbm: {command: [python3, models/gbm.py], timeout: 5s}
  ensembles:
    blend: {of: [priors, gbm], weights: equal}
```

foremAIn starts the command once per run of `foremain predict` or `foremain dag status`, writes one request per line to its standard input and reads one response per line from its standard output, matched by `id`. Its standard error goes to the log. A request that gets no line within the time limit is refused, the process is stopped, and the command is not started again in that run; the priors answer the rest. There are no retries.

**An ensemble** answers with the weighted mean of its members' quantiles at each level, taken on the logarithm of the seconds. `weights: equal` weighs members equally. `weights: by-score` weighs each member by the inverse of its quantile loss on the rows just before the scored ones, so the weights are never fitted on the rows that judge them. An ensemble has a name and is scored like any other predictor.

## 4. Fallback and refusals

Every caller holds the priors and asks through one function (`predict::answer`): it returns the selected predictor's distribution, or the priors' distribution and the reason. The reasons are codes:

| Code | When |
|---|---|
| `predict-backend-failed` | the command did not start, exited, or wrote a line that does not parse |
| `predict-backend-timeout` | no response within the time limit (designed, with commands) |
| `predict-bad-response` | wrong version, wrong `id`, wrong number of quantiles, or quantiles that are not finite, positive and non-decreasing |
| `predict-leak` | `trained_through` is after the row started |
| `predict-bad-snapshot` | a snapshot whose content does not match its id, or with rows out of order, of an undeclared kind or of no length |

A fallback is not an error of the command that asked: `foremain dag status` prints its forecast and names the predictor that answered and the code. The bake-off counts fallbacks per predictor and scores the priors' answer in their place, which is what use would have produced.

## 5. The bake-off

The bake-off answers one question: on history this predictor has not seen, does it beat the priors?

**Snapshot.** `predict-snapshot.v1` holds finished work items (kind, started, ended) and each kind's declared prior and history source. Its `id` is the SHA-256 of that content, rows sorted, and the report carries the id. A snapshot whose content does not match its id is refused. A snapshot is a file a person can commit, send or keep.

**Split.** Rows are ordered by when they finished. The latest 30% are scored. Each scored row is predicted from its own features and the rows of its kind that had finished before it started, so no answer sees its own outcome or a later one.

**Scores.** Per predictor, over all scored rows and per kind:

| Score | What it measures |
|---|---|
| quantile loss | mean pinball loss over the nine levels, on the logarithm of the seconds: a discrete form of the continuous ranked probability score, a proper scoring rule. Lower is better |
| P10 to P90 | share of outcomes inside that interval; 80% when calibrated |
| overrun | Brier score of "the item takes longer than its kind's declared P90", the event the probe rule acts on |
| calibration | share of outcomes at or below each level's quantile; equal to the level when calibrated |

The built-in predictors are deterministic, so the same snapshot gives the same report for them. A command's answers are its own; the report records each model's name and version beside its scores.

**Report.** `predict-report.v1`, and as text:

```
snapshot e038abf3e2e0
304 rows, the latest 92 scored

kind         predictor     rows      loss   P10-P90   overrun fallbacks
all          priors          92    0.3228       33%    0.0960         0
all          empirical       92    0.3329       28%    0.0960         0
all          recent          92    0.1894       82%    0.1036         0
ci           priors          60    0.2749       13%    0.0818         0
ci           empirical       60    0.2711       13%    0.0818         0
ci           recent          60    0.1043       80%    0.0935         0
pr-merge     priors          32    0.4128       69%    0.1226         0
pr-merge     empirical       32    0.4488       56%    0.1226         0
pr-merge     recent          32    0.3488       84%    0.1226         0

calibration: share of outcomes at or below each quantile
level         0.01  0.05  0.10  0.25  0.50  0.75  0.90  0.95  0.99
priors        0.00  0.00  0.00  0.00  0.00  0.21  0.33  0.36  0.65
empirical     0.00  0.00  0.00  0.00  0.00  0.21  0.28  0.41  0.78
recent        0.00  0.02  0.02  0.05  0.20  0.59  0.84  0.87  0.91

lowest loss by kind: ci recent; pr-merge recent
empirical: quantile loss +3.1% against the priors; not used: 10% needed
recent: quantile loss -41.3% against the priors; not used: its overrun score is worse than the priors'
use: priors
```

Measured: this report is the committed test's output on `crates/workgraph/tests/fixtures/predict-snapshot.json`, 114 merged pull requests and 190 successful CI runs of this repository from three and a half days, with the priors of the example in [workgraph.md](workgraph.md). The scored rows ran about three times as long as the earlier ones (the median CI run went from 590 to 1,692 seconds). The priors and `empirical` weigh all history equally, so no outcome fell below either one's median and the priors' P10 to P90 held 33% of outcomes where 80% is calibrated. `recent` follows the move: 82% inside its P10 to P90 and a quantile loss 41% below the priors'. It is not used because its overrun score, 0.1036 against the priors' 0.0960, fails rule 4. Its half-life of 10 samples is a setting, not a value fitted to this history.

## 6. The stop rule

`use: priors` stays, and nothing changes in use, unless a predictor passes all four on the scored rows:

1. At least 50 scored rows.
2. Quantile loss at least 10% below the priors'.
3. Between 70% and 90% of outcomes inside its P10 to P90.
4. An overrun score no worse than the priors'.

Among predictors that pass, the report names the one with the lowest loss. The report only says; a person sets `predict.use`. The four numbers are fields of the report (`rules`), so a report states the rule it applied.

## 7. Commands

Designed, not built. One command, three subcommands; each takes `--json`.

| Command | Does |
|---|---|
| `foremain predict snapshot <graph.yaml> [-o <file>]` | reads the graph's kinds and their history sources (the readers `foremain dag` uses) and writes a `predict-snapshot.v1` named by its id |
| `foremain predict bake-off <snapshot> [--only <name>...]` | scores the priors and every configured predictor; prints the report; exit 0 |
| `foremain predict check <name>` | sends one canned request to a configured predictor and prints its response or the refusal code; exit 1 when refused |

`foremain doctor` reports `predict.use` and whether each configured command is on the path. `foremain dag status` names the predictor behind its forecast.

## 8. Where it sits in the code

The seam uses the shared pieces every command uses and adds none of its own.

| Piece | The seam's use of it |
|---|---|
| Pure rules | the contract, the predictors that run in process, the ensemble arithmetic, the scorer and the stop rule are in `crates/workgraph/src/predict.rs`: no file, clock, process or network |
| `Ctx` and `foremain_sys::proc` | the command reads the snapshot and starts a predictor's process through them, with the time limit; no other code spawns a model |
| `UserConfig` | `predict` is one typed section of `user-config.v1` (`use`, `backends`, `ensembles`); there is no separate file and no environment variable |
| `Refusal` | each code in section 4 is one `Code` variant with a row in the errors page; `predict::Refused` converts into it |
| `Output` | `predict-report.v1` and `predict-snapshot.v1` implement `Versioned` and are emitted by the one `--json` emitter |
| Command table | `predict` is one `CommandSpec` row and one module with `command()` and `run(m, ctx, io)` |
| `log` | a predictor's standard error and every fallback are lines in the capped log |

## 9. What uses it, and what may later

In use, one thing: the forecast of `foremain dag status` draws each node's duration from the selected predictor's quantiles (designed; today it draws from the fit directly).

Two more questions have the same shape, a feature row in and a distribution out, with a record to score against. Neither is built or scheduled. Each would be a new `task` value with its own row and its own proper score, reusing the request line, the fallback and the bake-off.

| Candidate | Row | Answer | Scored on |
|---|---|---|---|
| Failure-mode ranking | a silent node and its last artifacts | a probability per failure mode in the catalog | log loss on raised nodes a person has labelled |
| Redaction second opinion | a string the redaction rules passed | the probability that it is a secret | Brier score on the held-out redaction set |

## 10. Slices

Each is one pull request.

| Slice | What | Status |
|---|---|---|
| 1 | Contract, `priors` and `empirical`, fallback, snapshot, bake-off, stop rule, schemas, the frozen snapshot test | written |
| 2 | `foremain predict snapshot` and `bake-off` | designed |
| 3 | Predictors as commands: the `predict` section of the user configuration, the process runner with its time limit, `foremain predict check`, the refusal codes in the errors page | designed |
| 4 | Ensembles: `equal` and `by-score` | designed |
| 5 | The forecast reads the selected predictor; `dag status` and `doctor` name it | designed |

Slices 2 to 4 change nothing in use. Slice 5 changes the forecast only when a person has set `predict.use` to a predictor the stop rule named.
