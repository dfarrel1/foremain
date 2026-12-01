# foremAIn

A toolkit for running any coding agent on serious engineering work with a person in charge: guards, verification, tracks, worktree isolation and an agent bus, built as careful platform engineering rather than faster vibe coding.

**Status: partly built.** The design is in [docs/design.md](docs/design.md); its first lines say what is built and what is designed.

| Built | Commands |
|---|---|
| Guards and hooks | `foremain hook --harness <h> <event>` for Claude Code (plugin), Codex CLI, Gemini CLI, Antigravity, pi and Hermes; `foremain adapter install\|uninstall\|status <harness>`; the git fallback (`foremain git-hook`, the `git` shim, `foremain run`) |
| Tracks | `foremain track start\|status\|stop\|pickup\|update\|release\|list\|commit\|lint\|whoami\|check-stale`; the binary also answers as `work` for the track verbs |
| Bus | `foremain bus post\|read\|tail\|ack\|cursor\|mcp\|...`, the `abusd` daemon |
| Sessions | `foremain top`, `lens`, `map`, `asks raise\|list\|answer\|dismiss`, `sessions scan\|open\|name\|publish\|keeper\|overwatch` |
| Tools | `foremain worktree reap`, `closeout check`, `next-id`, `coldstart leave\|check\|show\|clear`, `scratch sweep\|watch\|report`, `pr overlap`, `memory seed\|budget` |
| Repo and CI | `foremain doctor`, `adopt`, `config get\|show\|migrate`, `ci no-personal\|track-lint\|instructions-size\|agent-refs` |
| Forge and convergence | `foremain forge status\|pr\|note`, `foremain converge`, `converge init\|status` |

Every other command prints "designed, not built" and exits 2.

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.
