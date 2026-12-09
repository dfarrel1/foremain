# Harnesses

Which harness versions each adapter is written against, how each harness's events map to foremAIn's core events, and where a harness's own built-in is used instead of foremAIn's general path. Design sections 4.3, 5 and 10 are canonical; this page records the versions and the event mapping as built.

## Adapter targets

"Golden tests" means recorded hook input and output, the 277-case guard corpus through the harness's tool-call input, and install, uninstall and status on fixture files, all in CI on every PR. "Real-harness check" is `cargo xtask harness-check <harness>` against the installed harness with a local model, on release and manual dispatch (design 17); it is designed, not built. Until it passes for a harness, that adapter is written, not built (design section 3's status words).

| Harness | Version targeted | Hook mechanism | Status |
|---|---|---|---|
| Claude Code | 2.1.333 (recorded payloads) | Plugin `hooks/hooks.json` | Golden tests; payloads recorded from the real harness; in daily use; real-harness check passes (`cargo xtask harness-check claude-code`, 11 of 11, Claude Code 2.1.339) |
| Codex CLI | 0.172 | `~/.codex/hooks.json` (`--user`, `$CODEX_HOME` honoured) or a trusted project's `.codex/hooks.json` | Golden tests; payloads recorded from the real harness for every wired event (`crates/foremain-adapters/tests/fixtures/codex/0.172.0/`); real-harness check passes 9 of 10 (`cargo xtask harness-check codex`, Codex CLI 0.172.0; `asks raise` under Codex fails, #156) |
| pi | 1.4 | Extension `adapters/pi/foremain.ts` in `~/.pi/agent/extensions/` | Golden tests; real-harness check passes (`cargo xtask harness-check pi`, pi 1.4.0, local model) |
| Hermes Agent | 0.22.5 | Shell hooks in the profile's `config.yaml` | Golden tests; real-harness check not yet run |
| Gemini CLI | 0.68 | `hooks` in `.gemini/settings.json` (or `~/.gemini/settings.json` with `--user`) | Golden tests; not yet run against the real harness |
| Antigravity (`agy`) | 1.5.21 | Named `foremain` entry in `.agents/hooks.json` (or `~/.gemini/config/hooks.json` with `--user`) | Golden tests; payloads recorded from the real harness (`crates/foremain-adapters/tests/fixtures/antigravity/1.5.21/`); registry and activity seen live |
| T3 Code (a host that runs Claude Code and Codex CLI) | 0.1.14, with Claude Code 2.1.337 and codex-cli 0.172.0 | Claude: a plugin directory named by `--plugin-dir` in each Claude instance's launch arguments (`foremain adapter install t3code`); Codex: the instance's `$CODEX_HOME/hooks.json` (`foremain adapter install codex --user`) | Measured live: in Full access threads the guard refused `git reset --hard HEAD` under both harnesses, and both listed the bus MCP tools; payloads recorded (`crates/foremain-adapters/tests/fixtures/claude-code/2.1.337-t3code-0.1.14/`, `.../codex/0.172.0-t3code-0.1.14/`) |

## Codex CLI

`foremain adapter install codex --user --apply` writes foremAIn's hook groups into `$CODEX_HOME/hooks.json` (`~/.codex/hooks.json` by default): every session on the computer gets the guards, bus delivery and cold start, and no repository changes. Without `--user` it writes the repository's `.codex/hooks.json` and the `AGENTS.md` managed block; use that only in a repository whose owners want those files committed, since `adapter install` writes them into the work tree.

Codex runs a hook only after the person trusts it: start `codex` and approve foremAIn's hooks with `/hooks`. Trust is recorded per hook, so a changed hook asks again. A project's `.codex/hooks.json` is read only when the project itself is trusted. foremAIn never passes `--dangerously-bypass-hook-trust`.

| Codex hook | Core event | Notes |
|---|---|---|
| `SessionStart` | `session.start` | `source`: startup, resume, clear, compact, fork |
| `UserPromptSubmit` | `prompt.submit` | |
| `PreToolUse` (matcher `^(Bash\|apply_patch)$`) | `tool.before` | shell commands arrive as `Bash` (`tool_input.command`), file edits as `apply_patch` (the patch envelope in `tool_input.command`); a refusal exits 2 with the text on standard error |
| `Stop` | `turn.end` | a send-back is `{"decision":"block","reason":...}`; runs the repo's `check:` (`verify.check`, design 15.1) with a 660-second hook timeout |
| `PreCompact` | `context.compact` | no added context: text goes to `systemMessage` |
| `SessionEnd` | `session.end` | at most 3 seconds |

Every payload carries `session_id`, `cwd` and `transcript_path` (the rollout file under `~/.codex/sessions/`). `foremain sessions open` resumes with `codex resume <id>`, keeping the approval policy (`on-request` or `never`) and sandbox the rollout recorded.

## T3 Code

T3 Code runs agent sessions on one machine and lets a desktop app, a browser or a phone drive them. It starts Claude Code through the Claude Agent SDK and Codex CLI through Codex's app-server, so foremAIn's hooks run inside its threads once each harness loads them. T3 Code is a host for those harnesses, not a harness of its own: its sessions show in foremAIn as `claude-code` and `codex` sessions.

| Harness in a T3 Code thread | How foremAIn's hooks and bus load | Measured |
|---|---|---|
| Claude Code | Plugins enabled in the instance's Claude config directory, and plugins named by `--plugin-dir` in the instance's launch arguments. `foremain adapter install t3code` writes a plugin directory and adds it to every Claude instance | Guard refusal in a Full access thread (`permission_mode: bypassPermissions`), cold start context at session start, registry entry, `turn.end`; tools `bus_post` and `bus_read` |
| Codex CLI | The instance's Codex home (`~/.codex` unless the instance names one): `hooks.json` once trusted with Codex's `/hooks`, and `[mcp_servers]` in `config.toml` | Guard refusal (exit 2); tools `bus_post` and `bus_read` |

Sessions T3 Code starts say so: their registry entry carries `native.host: t3code` (and `native.t3code_thread`, the T3 Code thread id, for Claude Code), read from the variables T3 Code sets in the session (`T3CODE_THREAD_ID` for Claude Code, `CODEX_INTERNAL_ORIGINATOR_OVERRIDE=T3 Code` for Codex's app-server), and `foremain top` shows them as `<name> · t3code`.

### Using foremAIn with T3 Code

On the machine that runs T3 Code, with `foremain` on the `PATH` T3 Code's server runs with:

```sh
foremain adapter install t3code             # shows the change
foremain adapter install t3code --apply     # writes it
foremain adapter status t3code              # exit 0 when every Claude instance loads the plugin
```

`install t3code` writes `${XDG_DATA_HOME:-~/.local/share}/foremain/t3code-plugin/` (the plugin manifest, the Claude Code plugin's `hooks/hooks.json`, a `.mcp.json` that runs `foremain bus mcp`, and the skills) and adds `--plugin-dir <that directory>` to the `launchArgs` of every Claude instance in `${T3CODE_HOME:-~/.t3}/userdata/settings.json`; with no Claude instance in the file it adds the default one, `claudeAgent`. `--t3-home <dir>` names another T3 Code home. T3 Code reads the file when it changes, so the next Claude thread loads the plugin. `uninstall t3code --apply` removes exactly the argument and the directory.

For Codex threads, run the Codex steps with `CODEX_HOME` set to the Codex instance's home:

```sh
CODEX_HOME=~/.codex foremain adapter install codex --user --apply
CODEX_HOME=~/.codex codex mcp add foremain-bus -- foremain bus mcp
codex                                       # approve foremAIn's hooks with /hooks
```

### What T3 Code covers and what stays with foremAIn

| Need | With T3 Code |
|---|---|
| Start, follow and steer sessions on the machine that holds the accounts, from a browser or phone | T3 Code's own app, for the sessions it runs |
| Diff review, terminals, a pull request button | T3 Code |
| Guards against destructive git and edits to the main checkout | foremAIn, inside T3 Code's threads (above) |
| Tracks, worktree records, close-out, cold start | foremAIn |
| Messages between sessions of any harness, on any computer | foremAIn's bus; T3 Code's threads reach it through the MCP tools |
| One view of every session, including those T3 Code does not run | `foremain top` |
| The needs-you queue across harnesses and computers | `foremain asks` |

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

`foremain adapter install hermes --apply` adds lines to the profile's `config.yaml` (`--hermes-home`, else `HERMES_HOME`, else `~/.hermes`), each ending in the comment `# foremain:managed`, and writes the `AGENTS.md` managed block. `uninstall` removes exactly those lines.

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

Design section 10 is the one copy of this table.
