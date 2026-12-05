# Commit messages, pull requests, review comments and issues

**Receiver:** the reviewer today, and whoever reads `git log` or the issue a year from now with no memory of
the session.

### 1. Session context in the commit *(confuses)*
- Bad: "fix: address the second point from the review round we discussed"
- Fix: "fix(auth): refresh the token before the session cookie expires"

### 2. Titles that describe the activity, not the change *(wastes time)*
- Bad: "Updates", "WIP", "Address feedback", "Various fixes"
- Fix: "Retry uploads on HTTP 503 up to three times"

### 3. Bodies that restate the diff *(wastes time)*
- Bad: "Changed `foo` to `bar` in `a.rs`. Added a line to `b.rs`."
- Fix: Why the change was needed, and what a reviewer should check. The diff shows what changed.

### 4. Inflated summaries *(confuses)*
- Bad: "Comprehensive overhaul that makes the system robust and production-ready."
- Fix: "Adds a timeout to the database pool. Before, a stuck query held a connection forever."

### 5. Test plans that were not run *(confuses)*
- Bad: "- [x] Tested thoroughly"
- Fix: "`cargo test -p store`: 48 passed. Not run against a live database."

### 6. Generated boilerplate sections *(wastes time)*
- Bad: empty "Screenshots", "Breaking changes: none", "Additional context: N/A" headings
- Fix: Only sections with content.

### 7. Emoji and decoration *(cosmetic)*
- Bad: "Fix login bug" with a rocket and a sparkle emoji
- Fix: "fix(login): ..."

### 8. Review comments that hedge *(wastes time)*
- Bad: "Not sure, but maybe consider possibly thinking about whether this could be an issue?"
- Fix: "This drops the error when `read` fails (line 42). Return it instead."

### 9. Review comments without the location or the fix *(wastes time)*
- Bad: "Some error handling issues here."
- Fix: "`parse.rs:88` unwraps user input. A malformed line crashes the server; return a parse error."

### 10. Praise padding in reviews *(cosmetic)*
- Bad: "Great work overall! Really nice PR! Just a few tiny nits..."
- Fix: The findings, most important first.

### 11. Issues without steps to reproduce *(wastes time)*
- Bad: "Sync is flaky."
- Fix: "Sync fails about 1 in 10 runs when two clients write the same file within 1 s. Steps: ..."

### 12. Internal names in public repositories *(confuses)*
- Bad: a public PR that names a private host, a customer or a colleague
- Fix: Describe the behavior in general terms. Keep private names in private records.

### 13. Closing keywords and links that point nowhere *(confuses)*
- Bad: "Fixes the issue from yesterday." "See the doc."
- Fix: "Fixes #142." "See `docs/sync.md`."
