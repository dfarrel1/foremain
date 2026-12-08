# The work graph: durations, staleness and forecasts

The work graph (design section 43, `crates/workgraph`, `foremain dag`) holds a
program's expected work as data and reconciles it with what can be observed.
This page covers what section 43 leaves to fixed timers: how long each kind of
work takes, when silence is stale, when the program finishes, and when a long
stage must be probed before it runs.

Everything here is computed in `crates/workgraph` with no I/O. The command
reads the history and the clock and passes them in, so every number in
`foremain dag status` can be reproduced from its inputs.

**Status:** built: kinds of work with a prior and a history, the fitted
duration model, staleness as a probability, the Monte Carlo forecast, the
probe rule, their fields in `work-graph.v1` and `work-graph-status.v1`, and
the history readers for relay records, merged pull requests and CI runs.
Written: the rate priors of runtime behaviours, loaded from the runtime
priors catalog; the reconciler does not consult them yet.

## Kinds of work

A node names its `kind`. A kind says what the duration of that work looks like
before any history exists, and where its history comes from:

```yaml
kinds:
  pr-merge:
    prior: {median: 6h, p90: 2d}
    history:
      prs: {repo: example-org/builder}
  hardware-run:
    prior: {median: 3h, p90: 6h}
    history:
      relay: "gj-*-hw-*"
  ci:
    prior: {median: 25m, p90: 50m}
    history:
      ci: {repo: example-org/builder, workflow: ci}
nodes:
  - id: j22-run
    kind: hardware-run
    probe: {kind: relay_job_exit0, job: "j22-probe-*"}
    done: {kind: relay_job_exit0, job: "j22-hw-*"}
```

| History source | One sample is |
|---|---|
| `relay: <glob>` | a line of the relay's `runs.tsv` whose job name matches, exit 0, with its recorded seconds |
| `prs: {repo}` | a merged pull request's time from opened to merged (the last 100) |
| `ci: {repo, workflow}` | a successful run's time from created to last updated (the last 100) |
| the graph itself | a node of this kind that finished: from ready to done |

A node with no `kind` keeps section 43's fixed `expect` and `quiet` timers.

## The duration model

Durations of one kind are modelled as log-normal: the logarithm of the seconds
is normal with an unknown mean and an unknown variance. The prior is a
normal-inverse-gamma distribution over that mean and variance. Its centre
is the kind's `prior.median`, and the spread comes from `prior.p90`. It counts
as `prior.weight` observations (default 2), so a few real samples outweigh it.
Each sample updates it in closed form. The predictive distribution of the next
duration is a Student-t on the log scale, with `2a` degrees of freedom. With
few samples it has heavy tails, so the model is uncertain where the data is
thin.

From the predictive distribution the crate gives, for each kind:

| Quantity | Use |
|---|---|
| `survival(t)`: the probability that a duration exceeds `t` | staleness, overrun |
| `quantile(p)` | the P10, P50 and P90 shown in status; when the next rung falls due |
| a random draw, optionally conditioned on exceeding the time already spent | the forecast |

## Staleness as a probability

For a ready node of a kind, with `elapsed` the time since it became ready and
`quiet` the time since its last artifact (or since ready, if none):

```
p = survival(elapsed) / survival(elapsed - quiet)
```

`p` is the probability that healthy work of this kind is still not done after
this much silence, given that it was alive at the last artifact. Fresh
activity sets `quiet` to zero and `p` to 1. Long silence late in a stage
drives `p` down fast. The same silence early in a long stage barely moves it.

The ladder of section 43.6 climbs on `p`, one rung per pass:

| Rung | When `p` falls below | Default |
|---|---|---|
| wake | `staleness.wake` | 0.10 |
| reassign | `staleness.reassign` | 0.02 |
| raise | `staleness.raise` | 0.005 |

Status shows `p` for each ready node and the time it will reach the next
threshold if nothing arrives (`next_artifact_by`).

## The forecast

`foremain dag status` runs a Monte Carlo simulation of the remaining work.
It runs `forecast.samples` passes (default 2000) with a fixed seed, so the same
inputs give the same output. In each pass:

- A done node finishes at its done time.
- A ready node finishes at now plus a draw of its kind's remaining time,
  conditioned on the time already spent.
- A waiting node finishes when its last dependency finishes, plus a full draw.
- A node with no kind takes its `expect` as a fixed duration.
- A `manual` node with a kind is drawn like any other. Without a kind it takes
  its `expect`.

For each node, status prints the P10, P50 and P90 of its finish time, and the
share of passes in which it was on the critical path. For the program it
prints the P10, P50 and P90 of the goal node's finish, or the latest sink's
if there is no goal. Nodes are assumed to run in parallel once their
dependencies are done, so the forecast does not model capacity.

## Probes before long stages

A kind is a run when it says `run: true`, or when it leaves `run` out and
its history names `relay`; waiting for a merge or a decision is not a run. A
run kind is long when its predictive median is at least `inchworm.long_after`
(default 30 minutes; design 38). Before a long stage starts, the seconds-long
probe for that stage must pass, and it must pass again when the stage overruns.

- A node of a long kind must name a `probe`: any done-predicate, usually a
  `relay_job_exit0` on a probe job or a `command_exit0`. Validation refuses a
  long node without one, judged on the prior median.
- When a long node becomes ready and its probe has not passed since then, the
  pass asks the owner to run the probe first. Status shows `probe: needed`.
- A ready node overruns when `survival(elapsed)` falls below `staleness.wake`,
  which means it has run past its kind's P90 by default. When a long node
  overruns, the pass asks once for the probe again. The probe must pass after
  the overrun began.

The ask is a wake action under the wake grant, and its text names the probe.
Status shows each node's probe state as `none`, `needed` or `passed <time>`.

## Rate priors

Silence has causes besides slow work: the owner exited, its turn ended and
nothing woke it, it hit a usage limit. The runtime priors page
([workgraph-runtime-priors.md](workgraph-runtime-priors.md), sections 2 and
4) gives each such behaviour a rate, and the catalog file
`priors/runtime-priors.json` (design 44) carries those rates as `hazards`:
a behaviour ID, a unit of exposure, a rate and its basis.

`rates::Rates::load` turns each hazard into a gamma distribution over the
rate:

| Basis | Prior |
|---|---|
| measured, `count` k over `exposure` T | gamma(k, T); half an occurrence when k is 0 |
| assumed, `rate` r | gamma(1, 1/r): the same mean, worth one occurrence |
| `same_as` another behaviour | that behaviour's numbers |

Each prior is then scaled by its behaviour's weight, gamma(w·α, w·β): the
same mean, less evidence, so new counts move it faster. A behaviour weighs
as much as its best entry in the catalog: `2^(-age / 30 days)` since that
entry was verified, times 0.25 when its component's version changed since.
A behaviour whose entries are all drifted or never verified has no rate,
and decisions that would need it rely on the duration model alone.

Counts update a prior in closed form: after k occurrences in exposure T,
gamma(α + k, β + T). `Gamma::p_any(t)` is the chance of at least one
occurrence in t units with the rate itself uncertain, `1 − (β/(β+t))^α`; it
is the building block of the owner-state model on the runtime priors page,
which is designed, not built.

Rows of the hazards table that are not one rate carry no hazard: a range
(A9), an outcome mix (R2), durations (R4, which belong to a kind's duration
prior), certainties (D4, E4), and rates scaled by an unknown share (A14, B1,
G1, J7).

## File and status fields

`work-graph.v1` gains these optional fields, so older graphs stay valid:

| Field | Type |
|---|---|
| `kinds.<name>.prior` | `{median, p90, weight?}`; durations as `30m`, `6h`, `2d` |
| `kinds.<name>.history` | `{relay?, prs?, ci?}` |
| `kinds.<name>.run` | boolean; default true when `history.relay` is set |
| `staleness` | `{wake?, reassign?, raise?}`, probabilities with wake > reassign > raise |
| `inchworm.long_after` | duration, default `30m` |
| `forecast.samples` | integer, default 2000 |
| `nodes[].kind` | a name in `kinds` |
| `nodes[].probe` | a done-predicate |

`work-graph-status.v1` gains these optional fields: for each node `kind`,
`p_silent`, `forecast {p10, p50, p90}`, `p_critical` and `probe`; for the
program `forecast {p10, p50, p90}`; and for each kind `{n, p10, p50, p90}`
(the number of samples and the predictive quantiles in seconds).
