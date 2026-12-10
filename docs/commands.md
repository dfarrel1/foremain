# Commands

Every command `foremain` 0.1.0 answers, grouped by area. `foremain <command> --help` prints the options of each one. A row is built unless it says written: written means code and tests on fixture input, not yet measured against the real tool. How far each harness adapter has been checked is in [harnesses.md](harnesses.md); the full surface, built and designed, is in [design section 8](design.md#8-command-surface).

| Area | Commands |
|---|---|
| Guards and hooks | `foremain hook --harness <h> <event>` for Claude Code (plugin), Codex CLI, Gemini CLI, Antigravity, pi and Hermes; `foremain adapter install\|uninstall\|status <harness>` (also `t3code`: foremAIn's plugin for T3 Code's Claude instances); the git fallback (`foremain git-hook`, the `git` shim, `foremain run`) |
| Tracks | `foremain track start\|status\|stop\|pickup\|update\|release\|list\|commit\|lint\|whoami\|check-stale` |
| Bus | `foremain bus post\|read\|tail\|ack\|cursor\|mcp\|...`, the `abusd` daemon |
| Sessions | `foremain top`, `lens`, `map`, `asks raise\|list\|answer\|dismiss`, `sessions scan\|open\|name\|publish\|keeper\|overwatch\|handoff` |
| Tools | `foremain worktree reap`, `closeout check`, `next-id`, `coldstart leave\|check\|show\|clear`, `scratch sweep\|watch\|report`, `pr overlap`, `memory seed\|budget` |
| Audit | `foremain audit [--since 7d] [--json] [--explain]`: a receipt of the time and money agents spent on waste foremAIn removes, read from Claude Code, Codex and pi logs on this computer; read-only, no network ([design 35](design.md)) |
| Repo and CI | `foremain doctor`, `adopt`, `config get\|show\|migrate`, `ci no-personal\|track-lint\|instructions-size\|agent-refs` |
| Peripheral awareness (written) | `foremain peripheral fingerprint` (alias `foremain context`): what sessions on this machine start with (instructions, memory, skills, plugins, hooks, MCP servers, model, effort, harness versions), as JSON |
| Forge and convergence | `foremain forge status\|pr\|note`, `foremain converge`, `converge init\|status` |
| Account-holding drive (written) | `foremain drive grant\|revoke\|list\|tick\|approve` on the computer that holds the accounts; `drive start\|send\|stop\|follow` from another computer of the same party ([design 42](design.md)) |
| Phone page (written) | `foremain serve`, `serve pair\|revoke\|status\|service`; new asks notified by ntfy or Web Push |
| Pages people answer | `foremain leaf build\|check\|get\|open\|wait\|events\|answer\|explain`: an agent makes a page from JSON, a person answers it in a browser or on a phone (`open --phone`), the agent reads the answer as a `leaf.event.v1` line; refusals are `LEAF-` codes ([foreleaf.md](foreleaf.md), [leaf-errors.md](leaf-errors.md)) |
| Fleet failover, first part (written) | `foremain fleet sync\|path\|status`: this machine's clone of the fleet store, a branch of the team's git remote that every machine shares (design 45); the keeper syncs it every minute and writes this machine's heartbeat every five when `fleet.repo` is set; `fleet status` and `foremain top` show every machine from the store, a severed one as a frozen snapshot with its age; `foremain lane take\|release\|show\|list`: which machine holds each lane's lease, renewed by the keeper while the lane's session lives; a push or `forge pr create` of a branch a lane leased to another machine lists is refused; `foremain fleet failover plan\|apply` and `lane start`: a severed machine's lanes move to the machines with room after one approval, and each target starts them; on its return a severed machine stands down from moved lanes and pushes their unpushed work to `rescue/<machine>/<lane>`, which the holder folds in with `foremain lane fold` |
| Team mode, first part (written) | `abusd` reads the team directory and applies a changed one without a restart |
| Release | `install.sh`, release archives built by cargo-dist with `SHA256SUMS`, the release workflow on `vX.Y.Z` tags, the Claude Code marketplace entry pinned to the tag |

Every other command prints "designed, not built" and exits 2.
