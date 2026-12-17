# The actual layer, surprise and drift

The work graph (design section 43, [workgraph.md](workgraph.md)) is the plan:
what work exists, who owns it, what it waits for, and, per kind of work, a
fitted distribution of how long it takes. This page adds a second layer over
the same nodes, the **actual** layer, rebuilt on every refresh from artifacts
only, and compares the two.

Because the plan is a forecast, a difference is measured as **surprise**: how
unlikely the actual is under the plan's own distribution, in bits. Surprise
adds across nodes, has a known value when forecasts are right (1.44 bits per
node), and grows by itself while a node stays late. **Drift** is the mean
surprise of the program above that value, recorded every refresh and read as a
daily trend. Each class of difference has a remedy, done automatically where
the reconciler already holds the grant, otherwise put to a person. A class
that keeps recurring files a root-cause item, and the fix is judged by that
class's drift falling.

A person runs `foremain dag drift` and reads every current difference, worst
first, with its evidence and its remedy, without asking an agent to look.

**Status:** written: surprise per node, calibration per kind and drift with
its ledger in `foremain dag status` and `work-graph-status.v1`;
`drift.jsonl`, appended by every writing pass, and `foremain dag drift` with
the daily trend (`crates/workgraph/src/surprise.rs`, `work-graph-drift.v1`);
the actual layer's pull-request reader: opening time, head, required checks
from rulesets and branch protection, their results at the head, review
verdicts, CI at the last pushed heads, the pin files a pull request moves,
and the classes `ready_but_red`, `merged_over_block`, `red_twice` and
`refresh_unprobed` (`crates/workgraph/src/actual.rs`,
`crates/foremain/src/dag/read.rs`); `owner_down` for a stalled or stopped
session; `foremain dag order` with `claims.jsonl` and `order_unacked`;
`lead_down` for the graph's `lead` session; the order `red_twice` and
`refresh_unprobed` carry, given by the pass once per red head;
`foremain dag claim` and `claimed_not_verified` for `done`, `queued` and
`merged` claims; the merge-queue entry of each open pull request;
`untracked_order`; claims read from the bus; `foremain dag take`;
root-cause items; re-delivery of an unacknowledged order; reassignment
without a wake for a silent node whose owner is down; `released` and
`deployed` claims checked against the node's `release` and `deploy`
predicates. Designed, not built: a missing owner, the remedies beyond the
ladder and the other
numbers. The build
order is at the end of this page.

## One node, two layers

Both layers use the node ids of the graph file, plus the discovered nodes of
43.6. Each layer gives every node:

| Field | Planned layer | Actual layer |
|---|---|---|
| `stage` | the stage the claims put it at (below) | the stage the artifacts show |
| `owner` | the graph's owner, or the reassigned owner in `state.json` | the owner's session as observed: `working`, `waiting`, `idle`, `needs_you`, `down` or `missing`, and the time of its last artifact |
| `pr` | the pull request the node's predicate or `watch.prs` names | `state`, `head`, required checks at that head (`passed`, `failed` with names, `pending`, or `unknown` with the error), review verdicts at that head, CI at the last two pushed heads, the pin files it moves, merge-queue position |
| `duration` | the kind's predictive distribution (workgraph.md): `survival(t)`, quantiles | ready time, done time, last artifact time |
| `claims` | the claims recorded for the node | none: the actual layer never reads a claim |
| `verified` | none | `{at, how}` per field: when it was read and with what (`gh pr view acme/app#12`, `foremain top`, `runs.tsv`) |

CI at a pushed head comes from the workflow runs of the pull request's branch
(`actions/runs?branch=…&event=pull_request`), grouped by head sha, with the
names of the jobs that failed. A head counts once a job failed, or once every
run completed and one succeeded; a head whose runs were all cancelled says
nothing. The reader asks only when the head's own checks are not all green.
The merge-queue entry (position, GitHub's state of the entry, when it was
queued) is read for every open pull request from GraphQL
(`pullRequest.mergeQueueEntry`); a pull request can be queued with a
required check failed at its head. A repository without a merge queue has
no entry. A pin file is a file whose name ends `.ref`; the ref it moves to is the first
added line of its diff that is a hex sha. A token that can read a pull request
but not its checks fails the whole `gh pr view` query; the reader then reads
the rest without the checks, records why, and takes the head's failures from
its workflow runs.

A field that could not be read this refresh is `unknown` with the error, never
the last value carried forward silently. A node whose done-predicate could not
be read is **not verified**: it is counted on its own, with the time of its
last verification, and never counted as matching the plan. A pull request
that could not be read (not found, no access, the read budget spent) is
recorded with its error, and every claim on it is unknown, never `false`
(written).

### Stages

`waiting` < `ready` < `working` < `review` < `green` < `queued` < `merged` <
`released` < `deployed`. `done` is outside the order: it is the node's
done-predicate, and a `done` claim is compared with that predicate only.

| Stage | Actual layer, from artifacts |
|---|---|
| `waiting` | a dependency's done-predicate does not hold |
| `ready` | every dependency done, no artifact for the node since it became ready |
| `working` | an artifact for the node since it became ready (43.5) |
| `review` | its pull request is open and not every required check at the head passed |
| `green` | every required check at the head passed |
| `queued` | the pull request is in the merge queue |
| `merged` | merged |
| `released` | the node's `release` predicate holds: a tag, or a release record (written: the field, and the check of a `released` claim) |
| `deployed` | the node's `deploy` predicate holds: a relay job, a deploy record or a command that checks the running version (written: the field, and the check of a `deployed` claim) |

**Required checks** are read from two sources, in order: the repository's
rulesets for the base branch (`gh api repos/<repo>/rules/branches/<base>`,
rules of type `required_status_checks`), then classic branch protection as the
branch itself reports it (`gh api repos/<repo>/branches/<base>`, field
`protection.required_status_checks.contexts`), which needs only read access.
The union is the required set. A source that answers not found (GitHub's
answer when the token cannot read a private repository, or when the base
branch is gone) or with something that does not parse has failed, never
answered "none required". When neither source can be read, required
checks are `unknown` with the error and the node cannot reach `green`; an
empty answer from a readable source means none are required. A non-required
check that is red or running does not keep a node out of `green`, and a
required one that is missing does.

**Review verdicts.** A verdict is a GitHub review on a commit (`APPROVED`
is a `PASS`, `CHANGES_REQUESTED` a `BLOCK`), or a comment whose first line
is `<reviewer>: PASS at <sha>`, `<reviewer>: BLOCK at <sha>` or
`<reviewer>: PENDING at <sha>`, with the full 40-hex-digit sha; the reviewer
is the name before the colon, since lanes may share one forge account. A
verdict counts only for the sha it names; one naming an earlier head is
stale. `PENDING` is shown and is not a claim. Each reviewer's current claim
is that reviewer's own latest `PASS` or `BLOCK`, and each is checked; one
reviewer's newer verdict does not hide another's stale `PASS` (written).
A sha of 7 or more hex digits names the head it is a prefix of.

### Claims and orders

A claim is what a person or agent said about a node. It is never evidence for
the actual layer; it is what the actual layer is checked against.

| Claim | Recorded from |
|---|---|
| `owner <who>`, an order | `foremain dag order <file> <node> --to <owner>`, which also delivers it |
| `stage <stage>` | `foremain dag claim <file> <node> <stage>` (written); a bus message whose first line is `READY FOR REVIEW #<n> head <sha>` or `READY FOR REVIEW <owner/repo>#<n> head <sha>` (stage `green` at that head: lanes send it only after the head's CI is green, so a red or moved head makes the claim false) or `DONE <node>` (`done`), from the node's owner or a member of its lane (written). A number that more than one node's pull request has, without the repository, names none. Each message is recorded once in `claims.jsonl` with `read: bus <id>`: a message whose id is already there is not recorded again, so a bus offset that failed to advance re-reads without duplicating, and the failed offset write is reported in the pass |
| `verdict PASS\|BLOCK <sha>` | the review verdicts above |

Claims are kept in `claims.jsonl` in the program's state folder, one line each
with the node, the claim, who made it, when, and where it was read. Each
node in the status carries its latest stage claim and `verified`: `true` or
`false` as the artifacts show, absent for a stage the pass does not check
and whenever the read the check needs failed (the pull request, its
required checks, its checks at the head unless a run showed a required one
failed, or its merge-queue entry) or the done-predicate was not read as
holding or not holding this pass (written).
A `done` claim is checked against the done-predicate, a `green` claim
against the required checks at the head it names, a `queued` claim
against the merge-queue entry (or the merge), and a `merged` claim against
the pull request's state (written); the other stages are recorded and
shown.

An order is delivered by the wake path of 43.6: typed into a live session's
pane or posted to it, posted for a lane, or raised as an ask to a person. Its
line in `claims.jsonl` holds the node, `to`, `at`, `by`, the text and what
delivery reported; a failed delivery is recorded and is not an unacknowledged
order: the order reached nobody, so the remedy did not take and it moves to
one card to `escalate_to` per order (`raise` grant), or a suggestion on every
pass without it (written). It is **acknowledged** when an artifact for the node follows delivery:
a bus message from the owner naming the node, a commit, a pull-request event
(written). An owner's session leaving `idle` after delivery is designed, not
built: it is not kept between passes yet. Each node in the status carries its
latest order, `acked_at` and `unacked`.

## Surprise

Surprise is `−log₂ p`, where `p` is the probability the plan gave to what the
artifacts show. One bit is a coin flip; 4.3 bits is "slower than 19 of 20 of
its kind"; 10 bits is one in a thousand.

### Timing, from the duration model

For a node with a kind, using that kind's predictive distribution:

| Node | Surprise | Class |
|---|---|---|
| done after duration `y` (ready to done) | `−log₂ survival(y)` | `slow` |
| ready or later, not done, open for `t` | `−log₂ survival(t)` | `overdue` |
| ready or later, silent: `p` as in workgraph.md | `−log₂ p` | `silent` |

An open node takes the larger of `overdue` and `silent`. Both grow while
nothing changes, so an open difference gets larger without anyone
re-estimating it.

If forecasts are calibrated, `survival(y)` of each finished duration is
uniform between 0 and 1, and the expected surprise of a finished node is
`1/ln 2 ≈ 1.44` bits. A node still open at age `t` is expected to finish with
exactly `−log₂ survival(t) + 1.44` bits, because given that it is still open
`survival(y) / survival(t)` is uniform too. So each node's **excess**, its
surprise beyond what a calibrated forecast expects, is `bits − 1.44` for a
finished node and `bits` for an open one. Excess is the zero-based measure
drift averages. A node that finished faster than typical has negative excess.

The node's start is when its dependencies were done, or when the reconciler
first saw the graph. When the start is the first sighting and the node's
pull request was opened earlier, the opening time is the start. A finished
node with neither is not scored, since its true duration is unknown.

A node without a kind has no distribution; it scores only through the fixed
classes below, and `silent` at the rung it has reached.

### Classes with no duration

Differences that are not a timing take fixed bits, anchored to the ladder's
thresholds in the graph (`staleness`, defaults 0.10, 0.02, 0.005):

| Class | Holds when | Bits | Remedy |
|---|---|---|---|
| `order_unacked` | open, an order was delivered and no artifact for the node followed within `ack_within` (`defaults.ack_within`, default 2 min) (written) | wake (3.3) | re-deliver once and require the ack; still none: card to `escalate_to` (written) |
| `owner_down` | open, and the owner's session is `down`: stalled or stopped in the session view (written); or `missing` (designed: a session absent from this host's view may live on another) | reassign (5.6) | once silent, the ladder skips the wake for a `down` owner and reassigns by the claim rule when granted (the old owner is told on the bus); no live worker, or no reassignment allowed: card (written) |
| `unowned` | ready or later, and the owner is `unassigned` or names no session, lane or person that exists | reassign (5.6) | the claim rule; no eligible worker: card |
| `ready_but_red` | open, and a reviewer's current claim is a `PASS` naming sha H, and the head is not H or a required check at H failed (written); or a `stage green` claim's head is not the pull request's head or a required check at it has not passed (written) | reassign (5.6) | card to the claimant and the reviewer, naming the failed checks |
| `claimed_not_verified` | open, and its latest claim is `done` while the done-predicate does not hold, `queued` while the pull request is neither queued nor merged, or `merged` while it is not merged; or, open or done, `released` or `deployed` while the node's `release` or `deploy` predicate does not hold (written) | reassign (5.6) | card to the claimant |
| `refresh_unprobed` | open, the pull request moves a pin file, and a check failed at the latest pushed head with a result: the target was not run through the gates before the commit (written) | wake (3.3) | order to the owner: assemble, render and the security checks at the target ref before the next commit |
| `red_twice` | open, and a check failed at each of the last two pushed heads with a result; each failure is named and the required ones marked (written) | reassign (5.6) | order to the owner: no push until every required check has run locally, together, against the target |
| `merged_over_block` | merged while a `BLOCK` named the merged head with no `PASS` after it, or, on a pull request that has verdicts, with no `PASS` naming the merged head (written) | raise (7.6) | files its root-cause item at once (one opening, not three), raised to `escalate_to` as a card (written) |
| `lead_down` | the session the graph's `lead: session:<name>` names is stalled or stopped in the session view; counted once for the program as `lead:<name>`, not per node, and the ledger's `lead` is 1 (written) | raise (7.6) | one ask to `escalate_to` while it stays down, a new one after it comes back and falls again; never typed into a shell |
| `untracked_order` | the latest order or claim for a node id in `claims.jsonl` names an id that is neither in the graph nor discovered; counted once per id as `untracked:<id>`, not per node, and the ledger's `untracked` counts them (written) | wake (3.3) | a suggestion on every pass: add the node with an owner and a done-test, or drop the order (written); a card (designed) |

The bits are `−log₂` of the threshold, so they follow the graph's own
`staleness` settings. The table is versioned; its version is recorded with
every drift line, and history is recomputed when it changes.

A node with more than one difference takes the largest. One node contributes
at most 20 bits (one in a million), so one stuck node cannot hide the rest.

### Calibration

A surprise means something only when the forecast behind it is calibrated.
For each kind, from its own samples, leaving each sample out of the fit that
scores it:

| Number | Meaning |
|---|---|
| `coverage` | share of samples inside the P10 to P90 interval; 0.80 when calibrated |
| `sharpness` | P90 over P10 of the current fit; smaller is sharper |

A kind with at least 10 samples and coverage between 0.70 and 0.90 is
calibrated. Surprise on a node of any other kind is marked `provisional`. On
foremain's own history the fitted priors held 33% inside P10 to P90
([predict.md](predict.md)), so most kinds start provisional; that is the
first thing drift shows.

## Drift

```
drift = mean over counted nodes of excess, with each node's bits capped at 20
```

Counted nodes are those ready or later with a surprise: open ones, and those
done within the window (7 days). Zero means the program behaves as forecast;
a positive number is bits per node beyond that. Nothing counted is zero.

Every status carries the parts, which add up to the whole: the excess per
class, the three most surprising nodes, the count of provisional nodes, and a
ledger that must balance:

`counted + unscored + waiting + not_verified + done_before_window = nodes + lead + untracked`

`lead` is 1 while the graph's lead session is down, and is counted with the
nodes; otherwise 0.

`unscored` is a node with nothing to score: no kind and no difference, or a
finished node whose start is unknown. `not_verified` is an open node whose
done-predicate could not be read this pass. Neither is counted as matching.

The text status prints drift and the ledger under the summary line, the
excess per class, and every counted node at or above the wake threshold's
bits (3.3 by default), worst first, as a count: "slower than 19 of 20 of its
kind".

Drift is never shown alone. Beside it are coverage and sharpness per kind,
because each can be improved by spoiling another: widening every forecast
lowers drift and passes coverage, and fails sharpness.

### The trend

Every writing pass (`foremain dag reconcile`, and the keeper's pass) appends
one line to `drift.jsonl` beside `audit.jsonl`: the time, drift, the excess
per class, the counts, and the bits table's version. Lines of another table
version are left out of the trend. The
daily value is the mean of that day's lines (UTC), so refreshing more often
does not change it. `foremain dag drift --days <n>` prints the daily series,
its mean, and the natural limits of an individuals chart (mean ± 2.66 × the
mean day-to-day change). A day outside the limits, or eight days in a row on
one side of the mean, is a change; a day inside the limits is not. A
root-cause fix worked when its class's daily drift steps below the old lower
limit and stays there.

## Remedies and root-cause items

Automatic remedies are the actions the reconciler already holds under its
grants:

| Remedy | Grant | Verified by |
|---|---|---|
| wake | `wake` | the owner's session leaves `idle`, or an artifact, within `ack_within` |
| re-deliver an order (written): an order unacknowledged past `ack_within` is delivered again once by the wake path and recorded as an order whose `remedy` is `redeliver@<first delivery>`; a re-delivery unacknowledged too raises one card to `escalate_to` (`raise` grant); without the grants, a suggestion | `wake` | an acknowledgement within `ack_within` |
| the order of `red_twice` or `refresh_unprobed` (written): given to the owner once per latest red head, by the wake path, and recorded in `claims.jsonl` as an order whose `remedy` is `<classes>@<sha>`; without the grant, a suggestion | `wake` | an acknowledgement within `ack_within` (`order_unacked` otherwise), and the next pushed head green |
| reassign | `reassign` | the new owner's acknowledgement |
| card | always | a person answers or the difference closes |

A remedy that did not take is recorded as such, and the difference moves to a
card. The reconciler never merges, pushes, deletes or restarts a session.

A person can take over any node: `foremain dag take <file> <node>` records
them as the owner, stops the automatic remedies for that node, and shows who
took it (written). The take is a line in `claims.jsonl`; from the next pass
the node's owner is the taker, the probe, the remedy orders and the ladder
(wake, reassign, raise) skip it, and its surprise is still measured. The
status carries `taken`, and `dag drift --node` prints it.

**Root-cause items** (written). A difference opens when an id is listed
under a class it was not listed under the pass before. When one class has
opened 3 or more differences in 7 days, and no open root-cause item exists
for it, the reconciler files one in `state.json` (`rootcause`, one per
class) and raises it once to `escalate_to` (a suggestion on every pass
without the raise grant): the class and the ids that opened it. It asks for
a durable fix to the mechanism, not to the instances.
`foremain dag rootcause close <file> <class> --fix <ref>` records the fix as
a line in `claims.jsonl`, and the next pass closes the item. `foremain dag
drift` shows each item with its baseline, the class's daily share of drift
(`excess / counted`) over the 7 days before it was filed, with its limits;
once closed, the class's daily drift since the fix, and whether it worked:
every day since the fix below the baseline's lower limit. It reopens when
the class opens 3 differences in 7 days after the fix.

## The other numbers

| Metric | Per day | From |
|---|---|---|
| Throughput | nodes merged, released, deployed, and done | stage changes in the actual layer |
| Outcomes | nodes whose done-predicate holds (the done-tests), never a count of pull requests or commits | `done` |
| Capacity | owners `working`, `waiting` (with what each waits on), `idle`, `down` | the owner field |
| Efficiency | median wait from `ready` to the first artifact; median time from `green` to `merged`; CI minutes per merge | stage changes; `gh run list` |

## Files and commands

Under `${XDG_STATE_HOME}/foremain/dag/<program>/`, beside `state.json`:

| File | Holds |
|---|---|
| `claims.jsonl` | claims, orders, takes and root-cause fixes |
| `drift.jsonl` | one line per refresh |

`work-graph-status.v1` gains, all optional: per node `surprise {bits,
excess, class, provisional}` and `pr {pr, state, opened_at, head, base,
required, required_error, failed, pending, verdicts, heads, heads_error, pins,
checks_error}`; per kind `calibration {coverage, sharpness,
calibrated}`; per program `drift {bits, mean_bits, by_class, top,
provisional, ledger, window, listed_from, table_version}`.

| Command | Does |
|---|---|
| `foremain dag status <file> [--json]` | as today, with surprise per node and drift |
| `foremain dag drift <file> [--json] [--node <id>] [--days <n>]` | the differences worst first with evidence, drift and its parts, each kind's calibration, the daily trend with its limits and signals; exit 0 when nothing differs, 2 when something does. `--node` explains one node: what the plan said, what was read, since when, the owner, its surprise. Written; each pull-request difference prints its remedy, and carrying the remedies out comes with step 5 |
| `foremain dag order <file> <node> [--to <owner>] [--text <text>]` | deliver an order by the wake path and record it with what delivery reported; `--to` defaults to the node's current owner; exit 1 when delivery failed (written) |
| `foremain dag claim <file> <node> <stage>` | record a stage claim by the person running it in `claims.jsonl` and the audit log; refused for a node the graph lacks or a word that is not a stage (written) |
| `foremain dag take <file> <node>` | the person running it takes a node over; refused for a node the graph lacks (written) |
| `foremain dag rootcause close <file> <class> --fix <ref>` | close a class's open root-cause item with its fix; refused when the class has none (written) |

The graph file gains two optional node predicates, `release` and `deploy`, and
optional `ack_within` and `window` under `defaults`. Older graphs stay valid.

## Build order

Each step is one pull request with its end-to-end test against real
repositories:

1. This page.
2. Surprise per node, calibration per kind and drift in the status, from what
   the reconciler already reads; `drift.jsonl` and `foremain dag drift` with
   the trend (written).
3. The actual layer for pull requests: opening time, required checks,
   verdicts; `ready_but_red`, `merged_over_block` (written). CI at the
   pushed heads and pin moves; `red_twice`, `refresh_unprobed`; the merge
   queue (written).
4. Owner liveness, orders and acknowledgement: `owner_down` for a stalled or
   stopped session, `dag order` and `order_unacked`, `lead_down`, `dag claim`
   and `claimed_not_verified`, claims read from the bus (written).
5. Remedies, `dag take` and root-cause items (written).
6. The other numbers.
