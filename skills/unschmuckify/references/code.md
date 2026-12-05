# Code: names, comments, tests and structure

**Receiver:** the next maintainer, who reads the code without the conversation that produced it.

This file is for finished code about to be committed or reviewed. It does not apply to code still in progress.

### 1. Comments that narrate the session *(confuses)*
- Bad: `// Fixed per the review above; this is the approach we settled on`
- Fix: `// Retries twice: the upstream API returns 503 during its nightly restart.`

A comment says why the code is the way it is, in terms the code's reader can check.

### 2. Comments that restate the code *(wastes time)*
- Bad: `i += 1  # increment i`
- Fix: Delete it.

### 3. Names from the session vocabulary *(confuses)*
- Bad: `fn run_lane_b_seam_check()`
- Fix: `fn check_migration_reversible()`

### 4. Clever names and jokes *(confuses)*
- Bad: `fn yeet_cache()`, `let the_hammer = ...`
- Fix: `fn clear_cache()`, `let retry_policy = ...`

### 5. Defensive code for cases that cannot happen *(wastes time)*
- Bad: a `try`/`except` around a pure arithmetic function; null checks on a value the type system guarantees
- Fix: Handle errors where they can occur. Let the impossible case fail loudly.

### 6. Speculative abstraction *(wastes time)*
- Bad: an interface, a factory and a config option for a function with one caller
- Fix: The direct function. Abstract when a second use exists.

### 7. Placeholder and truncation markers *(confuses)*
- Bad: `// ... rest of the implementation`, `// TODO: implement`, `pass  # existing code`
- Fix: The complete code, or no change to that region.

### 8. Tests that test the mock *(confuses)*
- Bad: a test that asserts a mocked function returned the value the mock was told to return
- Fix: A test that fails when the behavior breaks.

### 9. Silenced failures to make tests pass *(confuses)*
- Bad: `#[ignore]`, `skip`, a widened assertion, or `|| true` added to make CI green
- Fix: Fix the cause, or report the failure plainly.

### 10. Docstrings full of filler *(cosmetic)*
- Bad: `"""This robust function seamlessly handles the processing of data."""`
- Fix: `"""Parse one CSV line into a Record. Raises ValueError on a missing field."""`

### 11. Changes outside the task *(wastes time)*
- Bad: reformatting a file, renaming variables, or reordering imports alongside a one-line fix
- Fix: The one-line fix. Other changes in their own commit, if at all.

### 12. Logging that shouts or decorates *(cosmetic)*
- Bad: `print("🚀 Starting the AMAZING process!!!")`
- Fix: `log.info("import started: %d files", n)`

### 13. Error messages without the fix *(wastes time)*
- Bad: `Error: something went wrong`
- Fix: `config.yaml: missing key "region"; add region: <name>`

### 14. Commented-out code left behind *(cosmetic)*
- Bad: twenty lines of an old version in a comment block
- Fix: Delete it; git keeps the history.

### 15. Version-control commentary in the code *(cosmetic)*
- Bad: `// changed from 5 to 10 on review`, `// new`, `// updated`
- Fix: Say why the value is 10, or say nothing.
