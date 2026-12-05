# Briefs for other agents, prompts, skills and instructions

**Receiver:** another agent now, and through its output, a person later. The brief is the agent's only context.
Whatever the brief leaves vague, the agent fills in with its defaults, and those defaults are the habits in
this catalog.

These rules apply when the brief or the agent's output will reach a person. Brief mechanics between agents that
no person reads do not need this pass.

### 1. Paraphrase instead of the requester's words *(confuses)*
- Bad: "The user wants a concise, punchy summary."
- Fix: Quote the instruction verbatim, then add only what the agent needs to act on it.

Each paraphrase drifts. A rule built from a paraphrase can say the opposite of what was asked.

### 2. Session shorthand in the brief *(confuses)*
- Bad: "Pick up lane B from the seam we found; skip the rung-3 stuff."
- Fix: "Fix the date parser in `src/parse.rs`. The bug: dates before 1970 parse as 1970. Do not change the export code."

### 3. Briefs that ask for the habits *(confuses)*
- Bad: "Include commit volume per repository" or "state every limitation and incident with its date"
- Fix: Ask for what the reader needs: "what changed, why it matters to each role, where to read the code."

A brief that requests statistics, disclosures or caveats produces a report full of them.

### 4. Only saying what not to do *(confuses)*
- Bad: "Do not use red or orange."
- Fix: State what each color means: "Grey levels for status; blue only for the primary action."

### 5. No receiver named *(wastes time)*
- Bad: "Write up the findings."
- Fix: "Write a one-page summary for an engineering manager who will decide whether to fund the fix."

### 6. No definition of done *(wastes time)*
- Bad: "Improve the tests."
- Fix: "Done when `cargo test` passes and the new test fails on the old code."

### 7. Hypotheses handed over as conclusions *(confuses)*
- Bad: "The cache causes the slowdown; confirm it."
- Fix: "Requests slowed from 50 ms to 400 ms after Monday's deploy. Find the cause. Already ruled out: the database (query times unchanged)."

An agent handed a conclusion tends to return it confirmed.

### 8. Instructions that tell writers to perform candor *(confuses)*
- Bad: "Always disclose limitations and past incidents to build trust."
- Fix: "Describe the current state with status words: designed, built, deployed, verified."

### 9. Unread delegated output *(confuses)*
- Bad: forwarding an agent's report to the requester after only checking that it built
- Fix: Read the output against the quoted instruction before it ships. Passing a build or lint check tests form, not intent.

### 10. Rules without their reason *(wastes time)*
- Bad: "Never use tables."
- Fix: "Use lists, not tables: the output is read on a phone, and tables wrap badly there."

### 11. Skill and instruction text that reads like a manifesto *(cosmetic)*
- Bad: "Excellence is non-negotiable. We hold ourselves to the highest standard."
- Fix: The specific checks, each with its trigger.

### 12. Instructions that fire on everything *(wastes time)*
- Bad: a skill description "use whenever writing anything"
- Fix: Name the deliverables that trigger it and the cases that do not.
