---
name: instruction-frugality
description: "Decide whether something belongs in an agent instruction file (AGENTS.md, CLAUDE.md, GEMINI.md, CONVENTIONS.md, .cursor/rules, or any file an agent loads every session) at all, and in what form. Use before adding or expanding any line in such a file, and for a curation pass when the file crosses its size gate."
---

# Instruction frugality

An instruction file is loaded into every session in the repo. A line there is
paid for on every task, by every agent, whether or not the task touches its
subject. A design doc is paid for only when someone reads it.

That asymmetry is the rule: **an instruction file is an index. It says where the
truth lives; it is not where the truth lives.**

## The test, before you add anything

Ask, in order:

1. **Would an agent who never opens the linked doc still act correctly?** If
   the line has to explain to be useful, the explanation belongs in the doc and
   a pointer belongs here.
2. **Does it change what someone does, or only what they know?** Only the first
   earns a line.
3. **Is it reachable from something already listed?** If an existing pointer
   leads there in one hop, add nothing.
4. **Will it be stale in a month?** Live state (counts, statuses, work in
   progress) goes in the repo's status docs. A stale line misleads every session
   until someone notices.

If it survives all four, write the shortest pointer that names the thing and its
canonical home.

## What earns a line

- A path or command an agent must know exists to avoid doing it wrong.
- An invariant that is expensive to rediscover and cheap to state: a
  fail-closed guard, "generated, never hand-edit", a one-way door.
- A name-to-home mapping: this subsystem's truth is in that doc.

## What does not

- Narrative, rationale, history.
- Tables that grow a row per environment, service or host. They belong in their
  canonical doc with one pointer here; each row looks small, which is why they
  are the most common way these files grow.
- Restating what a linked doc already says.
- Anything added "so it is not forgotten". A design doc, a decision record or a
  status doc is for that.

## Several harnesses, one repo

When a repo serves more than one agent, keep the shared rules in one file
(usually `AGENTS.md`) and let the others point at it. `foremain adapter install
<harness>` writes foremAIn's own block between `<!-- foremain:begin -->` and
`<!-- foremain:end -->` in that harness's instruction file; do not hand-edit
inside the markers, and keep your own lines outside them.

## The size gate

`foremain ci instructions-size` enforces a budget with two thresholds: the file
may drift up to a trip line (for example 35 KB), and once over it, a curation
pass must bring it down to a lower target (for example 25 KB). The gap is
deliberate: a single hard cap makes every unrelated PR spend time shaving bytes,
which fixes nothing.

**When the gate trips, curate; do not squeeze.** Move content that has a
canonical home elsewhere. If you are rewording rather than relocating, the file
will be back over the line soon and the next agent pays again.

Good curation moves: lift a multi-row table into its design doc; collapse three
lines about one subsystem into one pointer; delete a line whose linked doc says
it better; move live state to a status doc.

This agrees with the published guidance from Anthropic and OpenAI to keep agent
instruction files short.
