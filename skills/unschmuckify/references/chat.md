# Chat replies and status messages

**Receiver:** the person running the session. They read between other tasks, often after a gap, and act on
what the reply says. They did not see the tool calls.

Severity: **confuses** = the reader cannot act on it or acts wrongly; **wastes time** = the reader gets there,
slower; **cosmetic** = noticeable, harmless.

### 1. Session shorthand with no referent *(confuses)*
- Bad: "Lane B is green; I moved the baton to rung 3 and the seam check holds."
- Fix: "The second build passes. The release is now on the staging server, and the database migration test passes."

Words coined during the work (lane, seam, rung, baton, card, wedge) mean nothing to someone who did not watch
the work. Name the actual thing. A coined word may stay only after it has been defined in the same message.

### 2. Invented codes as subjects *(confuses)*
- Bad: "[a5] verified. P3 blocked on T0. Want me to run M2?"
- Fix: "The model study is published. Updating the parser is blocked until the data model change merges. Should I run the load test now? It takes 20 minutes."

A code (`a5`, `P3`, `task 4`) is a handle for the writer. If a code must appear, put what it names beside it.

### 3. Non sequitur *(confuses)*
- Bad: "Fixed the login bug. Separately, the cache is a good candidate for the pattern we used earlier."
- Fix: "Fixed the login bug: the session cookie expired before the token. The cache could use the same retry wrapper as the uploader (`upload.rs:88`); I have not changed it."

Every sentence connects to the question asked or to the one before it. A side observation says what it is and
why it matters, or it goes.

### 4. Decision theatre *(wastes time)*
- Bad: "Two options: (a) fix the typo now, (b) leave it for a follow-up. ★ (a) recommended. Which do you prefer?"
- Fix: "Fixed the typo." (Then do it.)

Ask only when the answer changes the outcome and the person alone can give it: policy, money, people, an
irreversible act, or a design choice with no clear best answer. Otherwise decide, do it, and report it in one line.

### 5. A question the person cannot parse *(confuses)*
- Bad: "Keep the default sign-in move as done (recommended)?"
- Fix: "Sign-in now opens the company login page by default. Should people still be able to choose a password instead? If yes, I add a link under the button; if no, passwords stop working on Friday."

A real question says what the thing is, why it matters, and what each answer does, in plain words.

### 6. Narrated planning *(wastes time)*
- Bad: "Privately, what I need next: first I'll check the config, then the logs, and these are independent so..."
- Fix: Start with the result. Do the planning; do not type it.

### 7. Preamble before the answer *(wastes time)*
- Bad: "Great question. Let me walk through this carefully. There are several factors to consider..."
- Fix: "No. The limit is 100 requests a minute per key, set in `gateway.yaml:14`."

### 8. Performed care and candor *(wastes time)*
- Bad: "To be fully transparent and to be careful here, I want to flag honestly that I may have been wrong."
- Fix: "I was wrong: the job runs hourly, not daily (`cron.yaml:3`)."

Announcing honesty, care or rigor adds no information. Show it with a fact and a source.

### 9. Apology and self-review loops *(wastes time)*
- Bad: "You're absolutely right, I apologize. That was a serious error on my part, and I should have checked."
- Fix: "Corrected: the file is `config/prod.yaml`, not `config/live.yaml`."

### 10. Clever framing of a plain outcome *(confuses)*
- Bad: "The only thing left behind is the live deployment itself, which is the point."
- Fix: "Deployed and verified on production. Everything else is cleaned up."

The reader reads a close-out for one fact: what is now true. Irony makes them re-derive it.

### 11. Zinger endings *(cosmetic)*
- Bad: "So it is a cache with extra steps."
- Fix: Stop after the last fact.

### 12. Status inflated past the evidence *(confuses)*
- Bad: "Everything is working and fully tested."
- Fix: "The unit tests pass (142). I have not run it against the staging database."

Say what was checked and how. "Done" means verified, not written.

### 13. Walls of process narration *(wastes time)*
- Bad: Ten lines on each command run, then the result.
- Fix: The result, then only the facts that change what the person does.

### 14. Offering a menu of follow-ups *(wastes time)*
- Bad: "Let me know if you'd like me to also update the docs, add tests, or refactor the module."
- Fix: Do the follow-ups that are clearly part of the task. Mention one that is not, in one line.

### 15. Tables of the agent's own decisions *(wastes time)*
- Bad: A twelve-row table of choices made during the work, each marked "decided".
- Fix: Leave out decisions the person does not need. List only what they must know or act on.
