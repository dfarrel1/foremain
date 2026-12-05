# Terminal output: CLI messages, logs, errors and progress

**Receiver:** the person at the terminal, scanning output for one answer: did it work, and if not, what to do.

### 1. Error messages without what, why and fix *(wastes time)*
- Bad: "Error: operation failed"
- Fix: "Cannot write `/var/lib/app/state.db`: permission denied. Run as the `app` user, or fix ownership with `chown app /var/lib/app`."

### 2. Stack traces as the only message *(confuses)*
- Bad: forty lines of traceback with the cause on line 37
- Fix: One line with the cause and fix first; the trace behind `--verbose`.

### 3. Status lines with codes the user never saw *(confuses)*
- Bad: "[a5] ▸ verified ● P3 ok ● M2 pending"
- Fix: "Model study: published. Parser update: tests pass. Load test: not started."

### 4. Decorative progress that measures nothing *(confuses)*
- Bad: a bar that fills on a timer, or a "health" meter with no scale
- Fix: Real progress ("12 of 40 files") or a plain spinner with the current step.

### 5. Success noise *(wastes time)*
- Bad: one line per file, per check, per step, all saying "ok"
- Fix: Failures in full; successes as one summary line.

### 6. Emoji and color as the only signal *(confuses)*
- Bad: a green check and a red cross with no words, unreadable when piped to a file
- Fix: Words first ("passed", "failed"); color as a supplement; no color when not a terminal.

### 7. Lines too wide for the terminal *(cosmetic)*
- Bad: 300-character lines that wrap through box borders
- Fix: Wrap to the terminal width, or keep lines under 100 characters.

### 8. Boxes and art around plain facts *(cosmetic)*
- Bad: a three-line box drawn around "Done."
- Fix: "Done."

### 9. Machine output that cannot be parsed *(wastes time)*
- Bad: human prose with no `--json` option
- Fix: Plain text for people by default; `--json` for scripts.

### 10. Silent success that looks like a hang *(confuses)*
- Bad: a command that prints nothing for two minutes, then exits 0
- Fix: Print the current step for anything over a few seconds.

### 11. Warnings nobody can act on *(wastes time)*
- Bad: the same deprecation warning printed on every run, with no replacement named
- Fix: Name the replacement and the version that removes the old form, or do not warn.

### 12. Exit codes that disagree with the message *(confuses)*
- Bad: "failed" printed, exit code 0
- Fix: Non-zero exit on failure; the message and the code agree.
