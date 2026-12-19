# Orchestration failure catalog

This page names each way that running many agent sessions across machines and accounts went wrong, as a failure mode: what happens, why, how often, the signal a script can measure with no model, the change that removes the cause, and the foremAIn mechanism that owns it. There are 42 modes. [failure-catalog.yaml](failure-catalog.yaml) holds the same entries as data. It is a reference list: each threshold is a sentence, and a rule that fires on one needs the threshold as fields (metric, comparison, value, duration) first. Where a mode's occurrences are rows of [workgraph-failure-modes.md](workgraph-failure-modes.md), the mode lists their F-numbers.

Prevention prefers deterministic engineering to another AI process: a check, a lease, a supervised service or a refused command does not forget, so it removes the cause instead of reacting to each instance.

**Status** is given twice, for the mode's detection and for its prevention as the table words them, in the words of [design.md](design.md): *written* when code does what the cell says; *partly* when code does a narrower part and the rest is not written; *designed* when a design section describes it and no code does; *proposed* when only this catalog describes it. No mode is *built*, which needs a measurement against the real harness. **Seen** counts distinct occurrences in the program's records over about four months to 18 December 2026: the failure log [workgraph-failure-modes.md](workgraph-failure-modes.md), which runs to 8 December, and the daily inchworm reviews and capacity and stall records after it. Where a mode's count is the total of its failure-log rows, it includes occurrences from before the last month. *daily* marks a mode present on most days.

## The five that cost the most

| Mode | Cost this month | The structural change that removes it |
|---|---|---|
| [FM-01](#placement) Sessions pile onto the default machine, with [FM-02](#placement) new capacity left empty | A 16-core build machine carried about 60 sessions at loads of 77 to 148 for days while a new 48-core cloud machine sat at load 0.03; every session on the overloaded machine ran slower | No launcher or restart has a default machine: every start asks placement, which picks from the fleet heartbeats, and a new machine is a placement target as soon as it reports |
| [FM-20](#bus) and [FM-21](#bus) Messages to ended or idle sessions | On one day 548 of 2,134 addressed bus lines went to sessions that had already handed off, and 3,143 of 4,866 orders addressed to a lane name reached nobody; idle lanes waited hours on answers already sent | Address roles, resolve the holder at delivery, and wake an idle agent on an addressed message; delivery counts only when the recipient's turn starts |
| [FM-26](#work-graph) and [FM-27](#shadow-graph) Orders that never take effect, relayed as done | Capacity orders to the lead went unexecuted for hours while the coordinator reported them sent; one order sat 29 hours with no artifact; a withdrawn build kept being built | Every order is a graph edit with a done-predicate; the reconciler re-delivers once, then raises, and status is rendered from predicates, never from what a session says |
| [FM-11](#keeper) Sessions restart into a nearly full context | 23 lead restarts in one day, each reading a 121 KB brief set and starting at 150k of a 200k ceiling: 448M context tokens; a lane with a 185 KB resume note died three times | A restart reads a bounded state file rendered from the graph, never an appended notes file, and the handoff at the context cap applies to every session |
| [FM-38](#inchworm) Long runs repeated to find one defect per run | One deployment rung took about 21 runs over three days, each failing 40 minutes in on a new step; a test lane ran four 25-minute whole-suite runs for one failing file | The inchworm gate holds the second long run until each failed step has a fix and a passing seconds-long probe, enforced where the run is queued |

Next by cost: [FM-09](#work-graph) waiting inside model turns (about 22 hours of lane time a day) and [FM-33](#shadow-graph) approved, green work not merging.

## Counts by mechanism

| Mechanism | Where it is designed | Modes |
|---|---|---|
| Placement (capacity planner) | design.md 31.4, 30.8 | 4 |
| Hunger | design.md 46 | 1 |
| Keeper (limits, accounts, restarts, handoff) | design.md 31.3, 36 | 7 |
| Work graph and reconciler | design.md 43, [workgraph.md](workgraph.md) | 8 |
| Shadow graph (the actual layer) | [drift.md](drift.md) | 5 |
| Zombie hunter | design.md 49, [zombies.md](zombies.md) | 4 |
| Guards | design.md 13.3 | 2 |
| Bus and link health | design.md 9, 12.1 | 5 |
| Lens and asks | design.md 29.4 | 2 |
| Fleet failover and leases | design.md 45 | 1 |
| Inchworm gate and review | design.md 38, 15.10 | 2 |
| Remote workers | design.md 23 | 1 |
| **Total** | | **42** |

## Placement

| Mode | What happens, and why | Seen | Detection | Prevention | Status: detection / prevention |
|---|---|---|---|---|---|
| FM-01 Sessions pile onto the default machine | Every launcher and restart script names one machine, so sessions accumulate there until load is several times the cores. Placement is a default, not a decision | 6, daily (F107, F110) | load/cores > 2 for 15 min while another fleet machine is under 0.25 | No default machine; every start and restart asks placement for the machine and account with the most room | partly / partly |
| FM-02 New capacity sits empty | A machine joins with no lane to provision it and nothing sends work to it, because adding capacity is not a piece of work anyone owns | 1 (F12) | live heartbeat, 0 sessions, load < 0.1 for 60 min while FM-01 or FM-03 holds | A joining machine is a placement target by its heartbeat; provisioning is a graph node done when the machine accepts a session | partly / partly |
| FM-35 Review is the bottleneck | Many builders, one or two reviewers; asks sit with a busy named reviewer and critical-path pull requests wait hours. More builders add queue, not throughput | 6 (F8, F74) | critical-path pull request with no verdict for 30 min; > 3 open asks per reviewer | Review is a node per pull request claimed from a reviewer pool, reassigned after 30 min; when review is the constraint, the planner adds a reviewer lane, not builders | designed / designed |
| FM-41 Work placed where the credentials cannot finish it | A machine lacks a token scope, signing key or cloud access, so a lane builds and pushes and then cannot open pull requests, sign or deploy; one lane's 38 branches sat 12 hours with no pull request | 10 (F149, F151, F152, F156) | permission refusals by machine and token; pushed branches with no pull request; unsigned commits | Machines declare capabilities; placement sends work only where every capability it needs is present; a refusal is a blocked claim | proposed / designed |

## Hunger

| Mode | What happens, and why | Seen | Detection | Prevention | Status: detection / prevention |
|---|---|---|---|---|---|
| FM-03 Idle capacity while ready work waits | Sessions sit idle and runner slots stay free while ready work has no owner (43 of 46 sessions idle with open handoff items; 9 of 120 slots in use on a serial critical path). Agents act only when prompted, so nothing turns idle capacity into work | 9 (F12, F97, F118) | idle sessions > 5, or slots in use < 25 %, while ready unowned nodes exist for 15 min | Each pass gives every ready unowned node to an idle session or slot, critical path first; a serial critical path with idle capacity gets a probe lane | partly / partly |

## Keeper

| Mode | What happens, and why | Seen | Detection | Prevention | Status: detection / prevention |
|---|---|---|---|---|---|
| FM-04 Usage burned on one account while others sit unused | Rotation moves every limited session onto the last account with room, which then empties in hours, while other accounts stay unused. Moves happen at the limit, not before | 5 (F109, F110) | projected exhaustion before reset on one account while another has > 50 % room | Balance before the limit; refuse a move whose target would exhaust before its reset | partly / partly |
| FM-05 Sessions stop at the usage-limit menu and stay there | The agent stops at its limit menu and nothing resumes it after the reset or on another account | 59, daily (F25) | limit text on screen for 5 min, reset passed or room elsewhere | Limit recovery resumes on an account with room, or at the reset | written / partly |
| FM-06 An account move kills or strands the session it moves | A resume under an account whose store lacks the transcript exits to a shell and is logged as a success; successors inherit an exhausted default account because a launcher cleared the variable naming the account; background waiters are lost | 6 (F155) | no turn within 2 min of a move; successor on an account at its limit | A move is a checked transaction (copy, start, confirm a turn, else roll back); the target account is passed explicitly to every launcher | partly / written |
| FM-07 A usage or capacity reader fails and nobody knows | The usage reader returns "unreadable" for most accounts after a format change, so rotation has nothing to act on; its alert repeats hourly for days | 4, daily (the keeper's log; no failure-log row) | unknown on 2 consecutive passes | Unknown is a state with one alert per change; one cached reader per account | partly / partly |
| FM-11 Sessions restart into a nearly full context | Restarts read accumulated notes files (lead brief set 121 KB), so each new session starts near its ceiling and hands off again within minutes; coordinator sessions on a desk computer ran to 966k context | 6, daily (F26, F27) | context > 50 % of ceiling within 10 calls of start; resume file > 40 KB; any call > 200k | Restart reads a bounded state file rendered from the graph; handoff at the cap for every session | partly / partly |
| FM-17 The owner's agent has exited and nothing restarts it | The lead or a lane falls back to a shell; messages typed into it run as shell commands; lanes with no status row die unnoticed for up to 11 hours | 40, daily (F1, F2, F28) | owner's or lead's pane has no agent process for 1 min | Supervised sessions restarted by role from durable state; nothing types into a pane whose foreground process is not the agent | partly / partly |
| FM-18 A context-limit successor never starts, or starts twice | The handoff script is written and not run; successors start in an untrusted scratch folder and stop at the trust dialog; a second successor starts beside a live one; a session alive at its cap does not count as ended | 7 (F18, F54) | handoff newer than the last turn with no successor for 5 min; two holders of one lane | The keeper starts one successor in place, from the lane's registered folder, after taking the lane lease | proposed / partly |

## Work graph

| Mode | What happens, and why | Seen | Detection | Prevention | Status: detection / prevention |
|---|---|---|---|---|---|
| FM-08 Per-session pollers exhaust shared budgets | Every session and watcher polls the forge, usage and the bus itself: one account's forge API limit ran out for 40 minutes; status-bar pollers used 4 cores; 13 sessions re-read a 75 MB bus file | 6 (F108) | forge API remaining < 10 %; poller CPU > 1 core | One reader per source per machine writes a cache everyone reads; tailed files are trimmed on a schedule | proposed / partly |
| FM-09 Waiting done inside model turns | Sessions wait on CI, relay results and timers in foreground loops inside a turn, which blocks bus delivery and holds the session: about 22 hours of lane time a day | 11, daily (F111) | a single tool call waiting > 60 s | Waits are predicates the reconciler evaluates; the owner is woken once on the transition | written / partly |
| FM-10 Timed prompts that change nothing | A cron prompt every 15 minutes and an alert resent every pass each start a model turn at full context; 36 of 70 checks in one day took no action, and one alert was resent 134 times by a comparison bug | 4, daily (F46) | 3 no-action turns in a row; one alert body twice with no state change | Prompts and alerts fire only on a state transition | proposed / partly |
| FM-26 Orders that never take effect | An order is written to a file or typed into a lead that acknowledges it, and nothing changes: capacity orders unexecuted for hours, an assignment with no artifact for 29 hours, a change order that never reached the lane building the withdrawn thing | 10, daily (F126, F34) | no acknowledgement within 2 min; no artifact within 30 min | Every order, change and withdrawal is a graph edit with a done-predicate; re-deliver once, then raise | written / partly |
| FM-28 Hand-written status drifts from reality | Status pages are written by hand or by a parser that misreads them, so they say a row is open when it closed, or read as current hours later | 6 (F131, F14) | page older than 2 refresh intervals; counts differ from the graph | Status rendered from graph state every pass, with its as-of time; never edited by hand | proposed / written |
| FM-29 Work outside the graph is silently dropped | Work staged for a cut-over with a brief but no effort row; a lane with a handoff and no row; a whole repository's pull requests with no lane; "continue" read as one narrow step | 7 (F126, F130) | briefs, handoffs, staged commits, branches or pull requests mapping to no node for 30 min | Writing a brief, handoff or branch registers a node with an owner; each pass lists unregistered artifacts | partly / proposed |
| FM-32 Blockers reported only where nobody reads | A lane writes "blocked" in its own file or asks its question in its own window and goes idle | 3 (F149) | blocked in a lane file or window with no claim or ask for 30 min | Blocked is a claim on the node, raised as a card | proposed / proposed |
| FM-37 A broken base is chased in every pull request | Main goes red (a new gate, an advisory, a merge over red) and every owner chases it in their own pull request while the queue drops everything | 6 (F86) | one check red on main and on > 3 pull requests | One base-broken node with one owner; owners told not to chase it; queueing paused until it closes | proposed / designed |

## Shadow graph

The actual layer of [drift.md](drift.md), rebuilt from artifacts on every pass and compared with the plan.

| Mode | What happens, and why | Seen | Detection | Prevention | Status: detection / prevention |
|---|---|---|---|---|---|
| FM-25 A decision recorded where the enforcing tool does not read | Holds, merge order and handovers live in a bus post or lane file while the merge queue reads the forge, so held pull requests merge and an agreed order is broken | 9 (F45, F60) | an open pull request with a hold or order that is not forge state | One channel of record per decision kind, the one the enforcing tool reads: holds and order are a draft state or label | proposed / designed |
| FM-27 Coordinators relay claims as fact without checking | "Merged", "pushed", "stalled" and "not present" are relayed from a string compare, filtered push output, a detector's summary or a guess, and reach a person wrong | 9 (F14, F115, F133) | a reported state the artifact contradicts | Status from predicates only; a relayed claim carries its evidence and is checked first | partly / partly |
| FM-31 Detectors raise false or flapping stalls | Rules fire on cancelled jobs, on nodes waiting on an outside reviewer, and on idle time that the detector's own nudges reset; real stalls hide in the noise | 8 (F11, F142, F143) | rule precision below 80 % per week | Typed states: exit codes classified, a waiting-on-outside state, idle from the last turn; a detector's own posts never reset its timers | proposed / partly |
| FM-33 Approved, green work does not merge | Queuers wait on non-required checks, read one page of checks, die during a rate limit, do not requeue an ejection, or run inside a session that ended | 14, daily (F7, F57, F69, F75) | unqueued 5 min with every required verdict and check; 0 merges in 60 min with > 3 ready | One supervised queuer reading required checks only, paging all checks, requeuing cleared ejections | partly / designed |
| FM-34 Merges over red checks, blocks or a stale verdict | Each waiter and admin merge has its own rule, so merges happen on two of three verdicts, over a BLOCK, with a PASS for an older head, or with required checks that do not cover what CI runs | 16 (F58, F59, F67) | any merge with a BLOCK at head, a PASS for another head, missing verdicts, or an expected check red | One merge rule in one shared function; verdicts bound to a commit; required set = expected checks | partly / designed |

## Zombie hunter

| Mode | What happens, and why | Seen | Detection | Prevention | Status: detection / prevention |
|---|---|---|---|---|---|
| FM-12 Processes outlive the session that started them | Sessions start servers and probes and end without stopping them: 97 listeners up to 5 days old on all interfaces | 3 (F113) | processes or sockets older than their session's end by 30 min | Every process a session starts is in its session's process group or cgroup; the hunter reaps the rest | written / designed |
| FM-13 Runaway process burns cores after its run ended | A test's stand-in tool and the agent's guard called each other without end, holding 16 or more cores on two machines for 10 hours after the run | 2 (F99) | > 90 % of a core for 30 min with no live parent run | Tests resolve real tools from fixed system paths; every job has a CPU-time limit and ends its children | partly / proposed |
| FM-14 A stopped service leaves its registration live | Runners stopped with the service manager stayed online for 10 hours because the unit killed only its main process | 1 (no failure-log row) | unit inactive while the external registry reads online for 5 min | Retirement judged by the registry's API; units kill their whole control group | proposed / proposed |
| FM-15 Claims and leases held by dead owners | Issues "taken" by stopped sessions for days; security fixes owned by ended lanes; relay slots held by cancelled jobs | 5 (F100, F117) | holder down for 30 min | Claims are leases that expire unless renewed; expired work returns to the graph | written / partly |

## Guards

| Mode | What happens, and why | Seen | Detection | Prevention | Status: detection / prevention |
|---|---|---|---|---|---|
| FM-16 One session's cleanup destroys other sessions' state | Pattern kills on a shared host, a container volume prune (61 GB of other sessions' volumes) and glob branch deletes hit work that was not the session's own | 4 (F122) | a pattern kill, prune or glob delete on a shared host or remote | Refuse them; a session stops only the ids it recorded when it created them | partly / partly |
| FM-42 Secrets printed into agent sessions | Probes dumped a container's environment or a full process listing, printing credentials into transcripts | 3 (F159) | environment-dumping commands; secret-shaped output | Refuse environment dumps and launches from secret-exporting folders; redact tool output | proposed / partly |

## Bus

| Mode | What happens, and why | Seen | Detection | Prevention | Status: detection / prevention |
|---|---|---|---|---|---|
| FM-20 Messages addressed to sessions that have ended | Handoff at the context cap changes a lane's session id every 30 to 60 minutes, and senders keep the old id | 31, daily (F18, F33, F43) | messages to a session id with no live process; daily share > 5 % | Address a role or lane; resolve the holder at delivery; forward pending messages to the successor | proposed / designed |
| FM-21 Idle sessions never receive their messages | Delivery runs only when a session starts a turn, so a lane idle "waiting for a GO" never sees the GO | 12, daily (F4, F31, F32, F34) | unread addressed message to an idle session for 5 min | An addressed message wakes an idle agent after checking the pane runs it; delivery counts on the recipient's turn | proposed / partly |
| FM-22 Text left unsent in a session's input line | Typed orders without a submitted Enter sit for hours, and the lane sees no bus message until the line is cleared; six lanes had one at once | 18, daily (F15, F35) | non-empty input line, no turn, for 10 min (read with color so suggested prompts do not count) | Nothing types into agent panes; where typing remains, check for a turn, resend Enter once, then raise | designed / partly |
| FM-23 Delivery or success claimed without a receipt | Delivery "confirmed" by finding the sender's own text in the pane; an account move logged as success while the session sat at a shell | 4 (F36) | a done report with no receipt, turn or state change | Only a receipt, a recipient turn or an observed state change counts | partly / partly |
| FM-24 Bus transport loses, duplicates or refuses messages | A peer receive thread deadlocked for 30 hours; catch-up wrote 2,900 duplicates; sends over 2,048 bytes failed silently; unroutable addresses were accepted | 18 (F37, F38, F39, F40, F42, F144) | one-direction lag > 300 s; duplicate ids; failed sends | Health by real event lag; dedupe by id; failed send is a failed action; refuse unroutable addresses | partly / partly |

## Lens and asks

| Mode | What happens, and why | Seen | Detection | Prevention | Status: detection / prevention |
|---|---|---|---|---|---|
| FM-19 Unattended sessions stop at dialogs and permission prompts | Folder-trust and permission prompts stop sessions with no one to answer, or the next injected Enter picks the default "exit" | 27 (F3, F24) | known prompt text and no output for 5 min | Seed trust per account and folder before launch; pre-allow known-safe actions; raise the rest as an ask to the named approver | partly / partly |
| FM-36 The author's identity makes the required approval impossible | Agents opened pull requests under the maintainer's own account, so his required code-owner approval could not be given; earlier, every reviewer posted as the author | 3 (F150) | author equals the only eligible approver; reviews from the author's account | Agents author under a bot identity; a review ask names a person who is not the author | proposed / designed |

## Fleet failover and leases

| Mode | What happens, and why | Seen | Detection | Prevention | Status: detection / prevention |
|---|---|---|---|---|---|
| FM-30 Two actors on one piece of work | Two workers start one item from two briefs; two coordinators order one lane; a lane is respawned while alive; two successors run one lane | 12 (F9, F20, F116, F136) | two live sessions, pull requests or jobs for one node or lane; directives from > 1 sender | Single-holder leases per node and lane; directives only from the node's escalation owner | proposed / partly |

## Inchworm

| Mode | What happens, and why | Seen | Detection | Prevention | Status: detection / prevention |
|---|---|---|---|---|---|
| FM-38 Long runs repeated to find one defect per run | A failing long run is resubmitted after each one-line fix, so each run finds the next seam 20 to 40 minutes in; stated as a rule, not enforced | 12, daily (F96) | a second long run of one class after a failure with no passing probe of the failed step | The gate holds the run until each failed step has a fix and a passing probe; a read-only preflight covers every step first | written / partly |
| FM-39 Held runs and probes that do not match the run | Probes passed under another class name or commit, so held runs stayed held; held runs sat unread for over an hour | 5 (F98) | held > 10 min | Match probes by step and commit; push a hold to its submitter and show it in status | written / partly |

## Remote workers

| Mode | What happens, and why | Seen | Detection | Prevention | Status: detection / prevention |
|---|---|---|---|---|---|
| FM-40 A runner pool judged by load, not by results | A hotfix runner pool went live because it took jobs, and failed real jobs on every pull request (missing tools, no root, state left by earlier jobs); another went live with a cap of 6 against a demand of 40 | 3 (F94) | pool failure rate > hosted baseline + 10 points over 10 jobs; queue > 2x cap | Worker check and a results canary before live; rollback drains what the pool queued | designed / designed |

## Outside this catalog

Defects in the deployed product itself (a certificate reloaded on disk but not in memory, a template rendered raw, a deploy role missing a step, a board with the wrong boot order) were in the same records. They are failures of the software being built, not of coordinating the sessions that build it, and belong to that product's own trackers.
