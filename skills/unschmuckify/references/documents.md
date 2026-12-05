# Documents, reports, briefs and pages

**Receiver:** a cold reader: a colleague, a manager, a partner, a reviewer. They have minutes, they were not in
the session, and they read to decide or act. Often the document goes out under someone else's name.

For how to establish intent and structure a design document, load the `design-work` skill. This file lists the
habits to remove before a document ships.

### 1. References to the session *(confuses)*
- Bad: "As agreed earlier, the second approach (see the table above in our discussion) is the one we keep."
- Fix: "We keep the approach that copies each record to two sites before confirming a write."

Nothing the reader has not been shown may be referenced: earlier turns, unpublished drafts, internal file names.

### 2. Invented vocabulary *(confuses)*
- Bad: "Each pod runs a sidecar beacon; beacons roll up through the spine."
- Fix: "Each group of servers runs a small status program. The status programs report to two central servers."

Use names a reader can look up: hosts, files, commands, product names. Do not coin words.

### 3. Over-abstraction *(confuses)*
- Bad: "The storage card handles persistence concerns."
- Fix: "A 2 TB NVMe drive in each server (`/dev/nvme0n1`) holds the database."

The opposite failure to jargon: so general that nothing can be checked.

### 4. Talking about the document instead of giving the information *(wastes time)*
- Bad: "This section aims to explore some considerations regarding the approach."
- Fix: Start the section with its first fact.

### 5. Meta sections *(wastes time)*
- Bad: "Cautions for the briefer", "Evidence vs inference", "How to read this document"
- Fix: Remove them. Put any real caution in the sentence it applies to.

### 6. Incident history and limitation lists *(wastes time)*
- Bad: "In August about half of invited users never got a working credential."
- Fix: Describe how it works now, with its status. A past defect that left a rule is stated as the rule.

These read as candor and add risk: they age, they invite scrutiny, and they distract from what the reader needs.

### 7. Research narration *(wastes time)*
- Bad: "This was characterized no further than the public record supports; we could not find..."
- Fix: State a limit only when it bounds a claim the document makes. Otherwise leave it out.

### 8. Notes to the requester inside the deliverable *(confuses)*
- Bad: A "Before posting:" checklist at the top of a draft meant to be pasted.
- Fix: A file made to be sent contains only the text to send. Notes go in the chat reply.

### 9. Walls of text *(wastes time)*
- Bad: a multi-clause paragraph inside a table cell
- Fix: one short line per item; lists become bullets, sequences become numbered steps, multi-part items become labeled rows.

### 10. Length past the reader's time *(wastes time)*
- Bad: a two-page status brief with a timeline, a risk matrix and a restated blocker
- Fix: one page: a headline that states the result, two short paragraphs that each end with the ask.

### 11. Sales voice and reassurance *(cosmetic)*
- Bad: "Start without a meeting!", "You told us what you need to do your job."
- Fix: Memo register: what the thing is, where it is, what is asked.

### 12. Activity statistics instead of meaning *(wastes time)*
- Bad: "412 commits across 9 repositories this week", with a bar chart of commit counts
- Fix: "Three changes affect you: ..." then a table of who should read what and why.

### 13. Closing beats *(cosmetic)*
- Bad: a final heading "The part to carry forward" or "Key takeaways" that restates the document
- Fix: End after the last fact. If there is a real finding, state it under a heading that names its subject.

### 14. Invented dates and plans *(confuses)*
- Bad: "Phase 2 completes by March."
- Fix: A date appears only when the owner set it. Otherwise: "designed, not built".

### 15. Blurred status words *(confuses)*
- Bad: "The feature is in place." (written, merged, deployed or verified?)
- Fix: Use one status word that names the state: designed, built, merged, deployed, verified.

### 16. Repeating the heading in the first sentence *(cosmetic)*
- Bad: "## Backups\n\nThis section describes backups. Backups are important."
- Fix: "## Backups\n\nEach database is copied to a second site every hour."
