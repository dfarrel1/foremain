# foremAIn

A toolkit for running any coding agent on serious engineering work with a person in charge: guards, verification, tracks, worktree isolation and an agent bus, built as careful platform engineering rather than faster vibe coding.

**Status: under construction.** The design is in [docs/design.md](docs/design.md); it is built in the phases of its section 17.

| Built | Phase |
|---|---|
| `foremain doctor`, `foremain ci no-personal` | 0 |
| `foremain track pickup\|update\|release\|list\|commit\|lint\|whoami\|check-stale`, `foremain ci track-lint`, `foremain config get\|show\|migrate`, `foremain adopt`; the binary also answers as `work` for the track verbs | 1 |
| `foremain worktree reap`, `closeout check`, `next-id`, `coldstart leave\|check\|show\|clear`, `scratch sweep\|watch\|report`, `pr overlap`, `memory seed\|budget`, `ci instructions-size\|agent-refs` | 4 |

Every other command prints "designed, not built" and exits 2.

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.
