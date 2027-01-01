---
name: design-work
description: "Use when writing or revising a document that other people will read - a design doc, spec, architecture or decision record, plan, proposal, runbook, report, review or handover - and when the person says such a document reads badly, is confusing, too long, reads like a transcript, or is missing detail. Covers establishing intent before producing, checking output against intent, and the writing rules that keep a document readable cold and technically specific."
---

# Design work

Two failures dominate this work: producing something other than what was asked
for, and writing that performs care or cleverness instead of communicating.
Rules 1 and 2 address those; the rest are the forms they take.

## 1. Establish intent before producing, and check against it while producing

**At the start**, state in one or two plain sentences what the person wants and
who will read it. If the task will take more than one edit, say that back before
building anything. Pin down, and ask only when the answer would change the work:

- **What it is for**: a decision, a build, a handover, a review by someone who
  was not there.
- **Who reads it**: that decides vocabulary, length and how much context to
  carry.
- **What "done" looks like**: the person's test, not yours.

**While working**, check the output against the stated intent at each stage.
When the work grows past what was asked, stop and say so. Scope that grows
quietly is scope nobody chose.

**At delivery**, say how the output meets the intent and where it does not.
Name what was left out and why.

**When feedback arrives**, classify it first, because the kinds need opposite
responses:

| Feedback is about | Response |
|---|---|
| **Intent**: this is not what I wanted | Stop. Re-establish intent. Do not patch. |
| **Framing**: the content is right, it reads wrong | Change how it reads. **Keep every section.** |
| **Content**: this claim is wrong | Fix the claim; check for the same error elsewhere. |

Treating framing feedback as content feedback deletes work the person wanted.
Treating intent feedback as framing feedback produces a well-written wrong
answer.

## 2. Do not perform care, candor or cleverness

**Performing care** is announcing rigor instead of exercising it: "to be clear",
"honestly", "let me be careful here", hedges that carry no information, flagging
your own diligence. Delete these and state the thing. If a claim is uncertain,
say what would settle it.

**Performing candor** is seeking trust by disclosure: caveats, "balance", past
incidents, failure rates, handling warnings. Assume the reader is unmoved by it;
only germane, true material counts. Describe the current state with status words
(rule 8). A past event appears only when the reader asks about it; a past defect
that left a rule is stated as the rule.

**Performing cleverness** is writing for effect: aphorisms, closing zingers,
elegant inversions that restate a point, the same point twice because the second
phrasing is prettier.

Test each sentence: **does it add information, or only tone?** Cut the tone.

The full catalog of these habits for every kind of deliverable (documents, messages, PR text, figures, sound, UI copy, terminal output), with a phrase scan, is the `unschmuckify` skill.

## 3. Readable cold first, then the hard detail

A document has two readers: someone who was not there and needs to follow it,
and someone who has to act on it and needs the specifics. Serve both, in that
order. Each section opens with one or two sentences a cold reader understands,
then gives the supporting detail directly underneath, in the same section.

> **Plain:** Requests time out after a deploy because the new instances take
> traffic before their caches are warm.
>
> **Detail:** The load balancer marks an instance healthy when `/healthz`
> returns 200, which happens 2 s after start; the cache warm-up in
> `warm.rs:41` takes about 40 s. The health check should wait for the warm-up
> flag.

| Failure | Looks like | Fix |
|---|---|---|
| **Too thin** | "the config file", "it was slow": no path, host, number. Nobody can look it up or act on it | Name the specific thing |
| **Too dense** | A section that opens with the mechanism, so a reader new to the subsystem cannot get in | Lead with the plain claim, then the mechanism |

Salient detail is real names a reader can look up (hosts, paths with line
numbers, identifiers, commands, versions) and numbers with units and how they
were obtained. Invented shorthand and session-local abbreviations are not.

The test: a reader who stops after a section's first two sentences has learned
something true and usable; a reader who continues can act without a follow-up
question.

## 4. State the design, not the derivation

A reader must not be able to reconstruct the order things were discovered in.

- Not "The weakness is X. The fix: Y." Describe Y as the design.
- Not "it turns out", "we found that".
- Not a question-and-answer table that mirrors the conversation. Decisions go in
  a register as statements with rationale: "Uploads go to object storage, not
  the database, because files over 1 MB made backups take hours." Never
  "Question: should uploads go in the database? Answer: no."

## 5. Every sentence completes its claim

Not "The cache key ignores the locale. So the key has to include it somehow."
Say what: "The cache key must include the locale." Never write "the reverse
holds"; write the reverse. Never leave a pronoun whose referent changed
mid-sentence.

## 6. Read the rendered prose before publishing

Read the output as the reader sees it, not the diff. For HTML, strip the tags
and read the text:

```bash
sed 's/<[^>]*>/ /g' doc.html | tr -s ' ' | fold -s -w 160
```

Fragments, half-thoughts and stale names are invisible in a diff and obvious in
the text.

## 7. Never reference something the reader has not seen

"The decisions table", said before the table is published, names something
that exists only in your working state. Publish first, or describe the thing.

## 8. Status words are distinct

| Word | Means |
|---|---|
| **Measured** | A command ran and produced this result |
| **Built** | The code exists and runs |
| **Written** | The document or specification exists |
| **Designed** | Decided, not implemented |
| **Not built** | Nothing exists |
| **Unmeasured** | Exists but was never exercised |

Never write "tested" unless a command did it. For a two-direction claim, say
which direction was proven. A date appears only when the person set it.

## 9. Rewrite in place; do not accrete

After several rounds of feedback, rewrite the affected section rather than
appending corrections. Accretion produces the derivation-shaped document rule 4
forbids.

## 10. No excuse framed as a diagnosis

Do not explain a quality failure by context length or task complexity. Fix the
work, say what was wrong in one sentence, continue.

## Checklist

**Before starting:** intent stated in plain words; reader named; "done" defined.

**Before publishing:**

1. Output checked against the person's instruction as they wrote it, not your
   paraphrase. Output from another agent is read against that same instruction,
   not only passed through format checks.
2. Rendered prose read cold, start to finish.
3. No performed care, candor or cleverness.
4. Every section opens plain and then goes deep.
5. Real names throughout: paths with line numbers, identifiers, commands,
   numbers with units.
6. No derivation beats, no conversation-shaped tables.
7. Status words used precisely.
8. No stale names: search for names replaced earlier in the work.
9. Examples cannot be misread as syntax (a placeholder named `any` in a rule
   reads as a wildcard).
10. Nothing referenced that the reader has not been shown.
