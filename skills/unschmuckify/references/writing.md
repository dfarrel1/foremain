# Writing: words and sentences

**Receiver:** anyone reading prose the agent wrote, in any of the other domains. Many readers read English as a
second language. All of them are generally intelligent and none of them were in the session.

This file covers the sentence level. For the structure of a document, see `documents.md`. The phrase list the
scanner uses, each phrase with its plain replacement, is `words.tsv`. The rule against performed care,
candor and cleverness in design documents is section 2 of the `design-work` skill; this file is the full catalog.

### 1. Slang passed off as industry vocabulary *(confuses)*
- Bad: "The assay showed one footgun; the retry is load-bearing and the blast radius is small."
- Fix: "The test found one way to lose data: deleting a user while a sync runs. The sync depends on the retry. A failure affects one user's records."

Words like `assay`, `footgun`, `load-bearing`, `blast radius`, `belt and braces`, `papercut`, `yak shave` and `smell` are
slang, metaphor or borrowed jargon. Few people use them in technical writing, and a reader new to them has to
guess. Name the actual mechanism or defect.

### 2. Idioms *(confuses)*
- Bad: "Links that drop make the system go blind, so local data outranks the cloud copy."
- Fix: "When links fail, the system loses all data from outside. Local data is therefore worth more than the cloud copy."

An idiom is regional and figurative. Use the literal wording.

### 3. Coined terms used before they are defined *(confuses)*
- Bad: "The consumer-side gated apply runs after the staged-apply schedule."
- Fix: "Each receiving server applies a change only after its own check passes. Changes are applied in a fixed order, one server at a time."

Hyphenated noun stacks sound technical and hide the mechanism. If a new term is needed, define it once in one
plain sentence, then use it the same way every time.

### 4. Compressed antithesis in headings *(confuses)*
- Bad: "The problem is coupling, not capability."
- Fix: "We have the capability. We have never been able to use it together."

A heading must give its meaning at a glance. "X, not Y" with abstract nouns makes the reader stop and decode.

### 5. Sentences that stop before the claim *(confuses)*
- Bad: "The rules match the name and cannot see the issuer. So the name has to say."
- Fix: "The rules match the name and cannot see the issuer, so the name must carry the issuer."

Finish every claim. Never write "the reverse holds"; write the reverse.

### 6. Pronouns and "this" with no clear referent *(confuses)*
- Bad: "This means that it fails when they restart."
- Fix: "The proxy fails when the backend servers restart."

### 7. Performed care *(wastes time)*
- Bad: "To be precise, and stating it carefully, the value is honestly about 40."
- Fix: "The value is 40 (measured on 3 runs, range 38 to 43)."

### 8. Performed candor *(wastes time)*
- Bad: "In the interest of full disclosure, an earlier version had an outage in August."
- Fix: Leave the history out unless the reader asked about it. If the outage left a rule, state the rule.

### 9. Aphorisms and zingers *(cosmetic)*
- Bad: "It is not a defect in the name, it is a defect in the operator."
- Fix: Cut it. The previous sentence already made the point.

### 10. The same point twice, the second time prettier *(wastes time)*
- Bad: "Restarts lose the key. In other words, every reboot is a fresh start."
- Fix: "Restarts lose the key."

### 11. Rule-of-three padding *(cosmetic)*
- Bad: "fast, reliable, and scalable"
- Fix: The one property that is true and measured: "answers in under 10 ms at 5,000 requests a second."

### 12. "Not X, but Y" constructions without an X anyone believed *(cosmetic)*
- Bad: "This is not just a tool. It is a way of working."
- Fix: "This tool runs the tests before every commit."

### 13. Generic AI vocabulary *(cosmetic)*
- Bad: "Let us delve into this rich tapestry; it is a testament to a seamless, robust design."
- Fix: Say what the design does and what it survives.

### 14. Hedges with no content *(wastes time)*
- Bad: "This could potentially, arguably, cause some issues in certain cases."
- Fix: "This fails when two users edit the same row within a second." If uncertain, say what would settle it.

### 15. Casual words where the field has a precise one *(confuses)*
- Bad: "people without access to secrets"
- Fix: "people without a security clearance", "classified information"

In formal or specialist settings, use the term that field uses. A casual word reads as amateur.

### 16. Regional spelling and mixed spelling *(cosmetic)*
- Bad: "organisation", "behaviour", and "color" in one document
- Fix: One spelling system throughout. If the audience has no preference, use American spelling.

### 17. Long sentences with several ideas *(wastes time)*
- Bad: one sentence with three clauses, two dashes and a parenthesis
- Fix: one idea per sentence; short declarative sentences.
