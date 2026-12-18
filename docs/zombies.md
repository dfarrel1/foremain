# Zombies: why they happen, how foremAIn keeps them rare, and the hunter

A zombie is work that looks alive and is not: a session idle at its prompt that owns nothing open, a window with a shell and no agent, an owner still waiting for something that already arrived, a process a closed session left running, a registration (a runner, a lock, a claim) whose holder is gone. Every team that runs many AI agents gets them. foremAIn treats them as a first-class concern, in this order of importance.

## 1. Zombies come with AI agents

Spreading work across many agents splits agency and context. Each agent holds part of the picture, so keeping consistency, momentum and one shared view gets harder as agents are added. This is Brooks's law applied to agents, compounded by event-driven systems running against problems that keep changing. Some work falls between agents, and that work becomes zombies. No amount of tuning removes this entirely: anyone who uses AI agents at scale should expect zombies from the first day.

## 2. The main lever is needing the hunter less

Two forces shrink the zombie rate, and both matter more than any cleaner.

- **Classic engineering replaces AI processes that keep recurring.** A task that an agent does the same way every time becomes a deterministic program, a test, a scheduled job, a check. A deterministic process does not lose context or wander off, so it produces no zombies. Over time a project should move from a sprawl of AI processes that try to solve every problem toward deterministic processes, with agents kept for the work that needs judgement.
- **The Bayesian work graph keeps agency and context joined.** The planned graph ([design.md](design.md) section 43) and the shadow graph of what actually happens ([drift.md](drift.md)) give every agent one view of what is ready, who holds it and what it waits on. It is the reactive, event-driven system working in the complementary direction: where events would otherwise scatter work, the graph pulls it back together, so fewer zombies form.

## 3. The hunter handles what remains

Where the graph and the deterministic processes do not reach, zombies still appear, and the hunter finds and clears them. It is the honest admission that the rate never reaches zero.

The hunter uses fixed rules wherever they fit, which may be everywhere; it needs no model calls to decide. For each finding it works through the same steps:

1. **Find**, with evidence: how long idle, who owns it, which work item, whether anything is unsaved.
2. **Save** anything unsaved first: commit, push or hand off. The hunter never discards work and never touches a busy session.
3. **Clean**: end the session or process, remove the stale registration.
4. **Reset**: put the work item back in the graph so it is staffed fresh, or close it with a reason.
5. **Record** the finding and its cause in the hunt log.

Surfaces, the same for people and agents: `foremain hunt` shows what it would do, with the evidence; `foremain hunt --clean` does it under the rules above; `foremain hunt log` lists what was found and why. It runs in shadow mode first, proposing only, and acts automatically on the safe kinds (orphan processes, empty windows, sessions on closed work) once its proposals match what a person would have done.

## 4. Success is how little the hunter is needed

The measure is the zombie rate, per hundred tasks, by cause, week over week. Every hunt names its cause; a cause that keeps recurring becomes a proposal, in the work graph, to replace the AI process behind it with a deterministic one. A healthy project shows the rate falling as causes are engineered away, never reaching zero.

## Status

Status words as in [design.md](design.md). Written: the hunter's rules and its dry run, `foremain hunt` ([design.md](design.md) section 49), and the work graph and its reconciler (design.md section 43), which the hunter reads. Designed: cleaning, the hunt log and the rate. The capacity side of the same loop (how hard foremAIn drives the available machines, accounts and lanes) is `hunger` (design.md section 46): the setting, its commands, the shadow pass and acting on lanes (46.7) are written; machines, CI runners and teams are designed (46.6).
