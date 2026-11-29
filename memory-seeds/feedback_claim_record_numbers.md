---
name: claim-record-numbers
description: When you take a new record number (ADR, finding), claim it on the bus before writing the file
metadata:
  type: feedback
---

Before creating a numbered record, run `foremain next-id <kind> --fetch`, post the claim with
`foremain bus post warn "ID CLAIM: <number>, track <name>: <subject>"`, and only then write the file.

**Why:** a records directory shows only what has merged. Two sessions working from their own checkouts pick
the same next number, and one of them has to renumber every cross-reference.

**How to apply:** claim before any commit, push or link that uses the number. A retracted record still uses
its number. Related: [[bus-post-at-release]].
