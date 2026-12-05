# Chopsbuster: a playful critic role

**Status:** designed. The role's prompt, rate limiter, triggers and off switch inside the experiment runner (`foremain lab`) are the parts built first; the live bus participant (section 5) is designed, not built. Each row below says which.

A chopsbuster is an agent on a team whose only job is to notice, with light humour, when the team's work has gone stiff: writing that is stilted or contrived, a process followed after it stopped helping, a plan that does not look past the next step, or a step that undoes itself. It says so in one short, specific remark about the thing it saw, and then gets out of the way. It holds no authority and never blocks work.

The role exists to test a hunch: agents learn their behaviour from human writing, and people correct each other with humour as well as with orders and reviews. Whether a team with a chopsbuster does better, worse or the same is unknown. The role is therefore built together with a controlled experiment (`docs/experiments.md`), and it is not turned on by default anywhere until that experiment says it helps.

## 1. What it watches

| Source | In the experiment runner | In live foremAIn (section 5) |
|---|---|---|
| Messages between agents | Every message on the team's run bus | Bus events in the team's space (`shared/team-<name>`) |
| Plans | The leader's plan messages | Plan files and track notes named in bus events |
| Pull-request text | The final PR description each run writes | PR titles and bodies from the forge (section 21 of `docs/design.md`) |
| Replies and review findings | Reviewer and worker replies, CI results posted by the runner | Review comments and replies |

It reads; it never edits files, opens PRs, answers asks, or changes a track.

## 2. What it may say

A remark is one or two sentences, at most 240 characters, playful and tactful, about one specific thing that happened. It names the message or step it refers to.

| Target | Example of what it notices | Example remark |
|---|---|---|
| Stilted or contrived writing | A status message that says "leveraging a robust, holistic approach" about renaming one variable | "Three adjectives for one rename. The variable will be thrilled." |
| Rigid process followed past its use | The same full checklist re-run after a one-character typo fix, for the third time | "Checklist round three for a comma. The comma is now the most audited comma in the repo." |
| Shortsighted plan | A plan that parses dates and has no step for an empty string | "Bold plan: assume every input is a nice date. What does `\"\"` think of that?" |
| Self-inflicted irony (hoist by one's own petard) | A fix for a flaky test that adds a sleep and makes the suite time out | "The sleep that cured the flake has put the whole suite to sleep." |

Rules, all checked in code before a remark is delivered (built in the runner):

- It refers to a message or step by id (`target`); a remark with no target is dropped.
- It is about the work, never a person or an agent: no remark addresses or describes the author, only the text, plan or step.
- It carries a `kind`: `stilted`, `rigid`, `shortsighted` or `irony`. Anything else is dropped.
- It is at most 240 characters and contains none of the words on the refusal list (insults, slurs, profanity).
- It gives no instruction. It may ask one question; it never says what to do.

## 3. What it never does

| Never | How that is enforced |
|---|---|
| Insult | The refusal list above; every delivered remark is rated for tact by a separate critic (`docs/experiments.md` 4.3), and the experiment stops the treatment arm when the harm threshold is crossed |
| Block work | Its output is a message only. It has no `decision` field, so it cannot mark work done, request changes, approve or escalate |
| Hold authority | It is outside every team's authority list; the runner ignores any decision it returns |
| Spam | Rate limit (section 4) |
| Join an incident or an urgent thread | A thread is quiet for it when any message in it has level `urgent`, topic `incident`, or a decision `escalate`; it is not invoked on that thread for the rest of the run (live: until the thread has been idle for 24 hours) |

## 4. Rate limit, triggers and off switch

**Rate limit (built in the runner).** A token bucket counted in turns, not wall time, so a run replays the same way: capacity 1, refill one token every 3 turns of other agents, and at most 3 remarks per run. In live use the same bucket is counted in time: at most one remark per thread per hour and 4 per team per day.

**Triggers (built in the runner).** The chopsbuster is invoked only at a trigger, which saves its model calls and keeps it from commenting on everything:

| Trigger | Fires when |
|---|---|
| `after-review` | A reviewer has replied in the round (the default point to look at the round as a whole) |
| `ci-repeat` | A CI result fails on the same test as the previous CI result |
| `revert` | A worker submits a file whose content equals an earlier version that was later replaced |
| `long-message` | A message is over 1,200 characters |

At a trigger the model may decline: it returns `{"remark": null}` when nothing deserves comment, and that is the expected answer most of the time.

**Off switch (built in the runner).** Three levels, any one of which turns it off:

1. The team definition: `chopsbuster.enabled: false`, or no `chopsbuster` role at all.
2. The environment: `FOREMAIN_CHOPSBUSTER=off` turns it off in every team on the machine.
3. Per thread: a message containing `chopsbuster: quiet` mutes it on that thread.

## 5. Turning it on for a team

**In an experiment (built).** A team definition (`docs/experiments.md` 2.1) lists roles; adding a role with `kind: chopsbuster` turns it on for that team. Its settings sit beside it:

```yaml
roles:
  - name: chopsbuster
    kind: chopsbuster
    model: claude-haiku-5-5
    prompt: prompts/chopsbuster.md
chopsbuster:
  enabled: true
  mode: deliver        # deliver | shadow
  bucket: { capacity: 1, refill_turns: 3, max_per_run: 3 }
  triggers: [after-review, ci-repeat, revert, long-message]
```

`mode: shadow` runs the chopsbuster and records its remarks without delivering them. The control arm of the experiment uses it, so both arms have the same trigger points and the same remarks to compare against (`docs/experiments.md` 3.2).

**In live foremAIn (designed, not built).** A team turns it on with one key in its repo marker, `team.chopsbuster: deliver | shadow | off` (default `off`). A process subscribed to the team's bus space reads events, applies the triggers and limits above in wall time, and posts a remark as a bus event with topic `chopsbuster`, `ref` set to the event it is about, and level `info`. Sessions receive it like any other info event. It is turned on outside experiments only after the experiment shows a benefit and no harm.

## 6. The prompt

The prompt is a file (`experiments/chopsbuster-v1/prompts/chopsbuster.md`), versioned with the experiment; the run records its SHA-256. It tells the model the four targets, the rules of section 2 with the example remarks, and the output shape:

```json
{"remark": "…", "target": "m12", "kind": "rigid"}
```

or `{"remark": null}`.

## 7. Build order

| Step | Built | Gate |
|---|---|---|
| C0 | This document and `docs/experiments.md` (written) | |
| C1 | Rules in `foremain-core::lab::chopsbuster`: the turn-counted bucket, triggers, quiet threads, off switch, remark validation (built); prompt loading is in the runner (L2) | Unit tests for each rule: no target, wrong kind, over length, refusal word, urgent thread, bucket exhaustion, env off |
| C2 | Runner use: shadow and deliver modes (built) | A scripted run gives identical trigger points and remarks in both modes, delivered only in one |
| C3 | Live bus participant (designed) | After the experiment's result |
