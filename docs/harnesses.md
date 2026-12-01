# Harnesses

Which harness versions each adapter is written against, how each harness's events map to foremAIn's core events, and where a harness's own built-in is used instead of foremAIn's general path. Design sections 4.3, 5 and 10 are canonical; this page records the versions and the event mapping as built.

## Adapter targets

"Golden tests" means recorded hook input and output, the 285-case guard corpus through the harness's tool-call input, and install, uninstall and status on fixture files, all in CI on every PR. "Real-harness check" is `cargo xtask harness-check <harness>` against the installed harness with a local model, run on release and manual dispatch (design 17).

| Harness | Version targeted | Hook mechanism | Status |
|---|---|---|---|
| Claude Code | current plugin hook format | Plugin `hooks/hooks.json` | Golden tests |
| Codex CLI | 0.167 | `.codex/hooks.json` | Golden tests |
| pi | 1.4 | Extension `adapters/pi/foremain.ts` in `~/.pi/agent/extensions/` | Golden tests; real-harness check not yet run |
| Hermes Agent | 0.22.5 | Shell hooks in the profile's `config.yaml` | Golden tests; real-harness check not yet run |

## pi

`foremain adapter install pi --apply` writes the extension to `<pi agent dir>/extensions/foremain.ts` (`PI_CODING_AGENT_DIR`, else `~/.pi/agent`) and, run inside a repository, the `AGENTS.md` managed block with the skills index. The extension forwards events and acts on the reply; every decision is made by `foremain hook --harness pi`.

| pi event | Core event | What foremAIn sends back |
|---|---|---|
| `session_start` | none | The extension sets `FOREMAIN_HARNESS=pi` and `FOREMAIN_SESSION_ID=<pi session id>` in pi's environment, so `foremain` commands from pi's bash tool post, read and raise asks as this session |
| first `before_agent_start` | `session.start` | Bus catch-up, track context, cold start, as a message on the first prompt |
| later `before_agent_start` | `prompt.submit` | New bus events and answered asks, as a message |
| `tool_call` (`bash`, `write`, `edit`) | `tool.before` | `{block: true, reason}` on a guard refusal |
| `agent_end` | `turn.end` | A send-back becomes a follow-up user message; the next end of turn carries `stop_hook_active` |
| `session_before_compact` | `context.compact` | Context as a message on the next turn |
| `session_shutdown` | `session.end` | Closes the registry entry |

Session summaries in `foremain top` come from pi's session files, `<pi agent dir>/sessions/<directory slug>/<time>_<session id>.jsonl`.

When `foremain` is missing, the extension tells the person once and pi runs on without foremAIn. Git run outside pi's bash tool is guarded by the git fallback (`foremain adapter install git`).

Today's bus extension (`agent-bus.ts`) delivers the same bus events; `install` points it out when it is in the same extensions directory.

## Hermes Agent

`foremain adapter install hermes --apply` adds lines to the profile's `config.yaml` (`--hermes-home`, else `HERMES_HOME`, else `~/.hermes`), each ending in the comment `# foremain`, and writes the `AGENTS.md` managed block. `uninstall` removes exactly those lines.

Hermes runs hooks, tools and MCP servers in a gateway process outside the project, which keeps the environment of the chat that started it. So:

- Every hook command names the repository (`--repo`), the bus (`--bus`, from the repository's declaration unless given) and the session (`--session`).
- The session is the profile: its id is `profile-<profile directory name>-<8 hex>`, the same in the hooks, the MCP server's environment and `foremain run hermes`, which starts a chat with that id in the gateway's environment. Concurrent sessions each need their own profile.
- A working directory inside the named repository (a worktree's `workdir` on the terminal tool) still wins over `--repo`.

| Hermes hook | Core event | What foremAIn sends back |
|---|---|---|
| `pre_llm_call` with `extra.is_first_turn` | `session.start` | `{"context": ...}`: bus catch-up, track context, cold start |
| `pre_llm_call` | `prompt.submit` | `{"context": ...}`: new bus events, answered asks |
| `pre_tool_call` (`terminal`, `write_file`, `patch`) | `tool.before` | `{"action": "block", "message": ...}` and exit 2 on a guard refusal |
| `on_session_end` | `session.end` | Closes the registry entry |

Hermes has no separate channel to the person, so foremAIn's notices go into the context, labelled as notices for the person. Verification before "done" uses the fallback (`pre-push` and `foremain run`). A Hermes version without `pre_tool_call` skips that entry with a warning; the `git` shim on the terminal tool's `PATH` and the git hooks guard instead.

Hermes asks the person to approve new hooks the first time they run. foremAIn never sets `hooks_auto_accept`. `adapters/hermes/config.example.yaml` shows what install writes.

## Harness built-ins and foremAIn

foremAIn's own implementation is the general path and works for every harness. Where a harness has a built-in that covers the same case, that harness's adapter uses it.

| Need | foremAIn general path (every harness) | Claude Code adapter uses | Codex CLI adapter uses | Others |
|---|---|---|---|---|
| See sessions; which need a person | Session registry + `foremain top`, across computers over the bus | `claude agents --json` as an extra local source | Rollout files for summaries | pi: session files for summaries; Hermes: registry only |
| Worktree per piece of work | `foremain track start` | `claude -w` when it can produce the `track/<name>` branch | foremAIn path | foremAIn path |
| Work toward one objective | Keep/discard loop | Interactive runner under `/goal` | `codex exec` per iteration | Headless runner per adapter (`pi -p`) |
| Memory | `foremain memory seed` / `budget` where a harness has a memory directory | Auto memory directory | Instruction-file block | Instruction-file block |
| Resume | Cold-start marker; handoff baton; `foremain sessions open` | Plus `--resume` | Plus `codex resume` | Plus the harness's resume where present |
| Messaging between sessions | The agent bus | Agent teams for in-process work inside one lead's team | n/a | n/a |
| Refuse dangerous commands | Parsed-command guards in the pre-tool hook, `git` shim and git hooks | Permission rules stay the first line | Codex sandbox and approval policy stay the first line | Harness's own permission system first |
