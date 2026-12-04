# Inchworm review bundle

Window 2026-01-02T06:00:00Z to 2026-01-03T06:00:00Z on host-b. Collected, not judged.

## Token report (otel, ok, 3 s)

### top_sessions: sessions by weighted tokens (last 1 days)

```
session   lane            weighted_tokens  hours_active  hours_idle_at_limit
1f2e3d4c  lane/search     2.9M             5.1           3.2
2e3d4c5b  lane/search-ui  2.1M             4.8           3.0
3d4c5b6a  lane/docs       0.6M             1.3           0.0
```

### repeated_long_commands: commands over 60 s repeated within 30 minutes (last 1 days)

query failed: HTTP 500 from the store

## Job records (jobs, ok, 0 s)

3 jobs touched in the window under `~/jobs/done`.

| Last write | Job | Result | Failing step | Why |
|---|---|---|---|---|
| 2026-01-02T10:12:00Z | index-build-5 | pass | | |
| 2026-01-02T15:44:10Z | index-build-6 | fail | compact | disk full on /scratch |
| 2026-01-02T17:02:51Z | docs-site-9 | pass | | |

### Same failure more than once (step and reason equal, numbers masked)

none

### Job names submitted more than once (trailing -N removed)

- index-build: 2

## Session transcripts (transcripts, failed, 0 s)

SOURCE FAILED: no file matches ~/.claude/projects/*/*.jsonl

## Bus history (bus, failed, 0 s)

SOURCE FAILED: bus `team` not found

## Merged pull requests (command, ok, 1 s)

- #88 feat(search): ranking by recency (merged 2026-01-02T12:40Z)
