# Work graph: runtime priors

The work graph's reconciler watches expected work from outside, through
artifacts: files, processes, terminal panes, forge and CI state, relay records
and bus messages. What those artifacts mean depends on how the runtimes that
produce them behave: when an agent CLI retries, compacts, stops at a usage
limit or waits for a person; how MCP servers time out; how the job relay,
session bus, merge queue and handoff notes work. This page records those
behaviours as priors, maps the [failure catalog](workgraph-failure-modes.md)
to them as evidence, and sets out how both enter the model in
[workgraph.md](workgraph.md).

| Section | Contents |
|---|---|
| 1. Runtime behaviours | what each runtime and layer does, with its source |
| 2. Hazards and signals | the failure each behaviour causes, the signal that shows it from outside, and its prior rate |
| 3. Evidence | the failure catalog mapped to behaviours; how evidence updates the priors |
| 4. How the priors enter the work graph | owner states, rates, the observation model, decisions, feedback and tests |
| 5. Keeping the catalog true | entry versions and verification dates, canaries, version watchers, decaying trust |
| Appendix | every catalog row with its behaviours |

Each claim carries a confidence: **documented** (a vendor's documentation,
specification or source, or this repository's source, linked), **own design**
(the written design of a part of our own orchestration layer that is not
published), **observed** (a public issue or release note describing the
behaviour), **measured** (counted from records, with the count and its
basis), or **assumed** (not confirmed; the evidence in section 3 updates it). Each entry also names the version it was seen on and the date it was last
verified. Behaviour IDs (A1, R4, ...) are stable; new behaviours get new IDs.

**Status:** written: this catalog, the hazards table and the evidence mapping.
Built: the catalog data file and the canaries of section 5 (design 44).
Written: the hazards loaded as rate priors in `crates/workgraph`. Designed,
not built: the owner-state model of section 4 and the version watchers of
section 5.

## 1. Runtime behaviours

The reconciler starts from what agent runtimes, the tools around them and our own orchestration layer are known to do, and this section lists those behaviours by layer. Confidence says where each claim comes from: vendor documentation or source, or this repository's source (documented), the unpublished design of our own orchestration layer (own design), a public issue report (observed), our own transcript and record counts (measured), or an expectation not yet checked (assumed).

### A. Agent CLI session

An agent CLI session is one interactive or headless run of Claude Code, Codex CLI, Gemini CLI or Antigravity CLI, usually inside a terminal pane. These rows cover how a session ends, resumes, fills its context, waits, retries, caches, stores its transcript and asks for permission.

| ID | Behaviour | What the runtime does | Source | Seen on | Verified | Confidence |
|---|---|---|---|---|---|---|
| A1 | session-exit | Claude Code `-p` exits 0 on success, non-zero on failure, 143 on SIGTERM with no result for the open turn. | [CC headless] | Claude Code docs, CLI 2.1.339 | 2026-12-08 | documented |
| A1 | session-exit | Codex `exec` exits 1 on a non-retrying error, a failed or interrupted turn, or a failed required MCP server; else 0. | [Codex exec.rs] | Codex CLI 0.172.0 | 2026-12-08 | documented |
| A1 | session-exit | Gemini CLI headless exits 0, 1 (API), 41 (auth), 42 (input), 44 (sandbox), 52 (config), 53 (turn limit), 54 (tool), 55 (untrusted), 130 (cancel). | [Gemini exit codes] | Gemini CLI docs 0.71.0 | 2026-12-08 | documented |
| A1 | session-exit | Antigravity print mode without a TTY has exited 0 with empty stdout, including on server 429s. | [agy #76] | Antigravity CLI (version not recorded) | 2026-12-08 | observed |
| A1 | session-exit | 71 of 311 interactive sessions span two or more CLI versions, so their process restarted at least once. | measured: CLI version per user record | Claude Code 2.1.319–2.1.339 | 2026-12-08 | measured |
| A2 | session-id-change | `--resume` and `--continue` keep the id and append to the same file; `--fork-session`, `/branch` and `/clear` start a new id. | [CC sessions] | Claude Code docs, CLI 2.1.339 | 2026-12-08 | documented |
| A2 | session-id-change | A new-id continuation leaves a `continued-in` record in the old file or `forkedFrom` on copied records in the new one. | measured: 5 pairs in 311 sessions | Claude Code 2.1.319–2.1.339 | 2026-12-08 | measured |
| A2 | session-id-change | `codex fork` copies a session under a new id; Antigravity `-c` silently starts a new conversation if the last id is gone. | [Codex commands]; [agy resume] | Codex CLI 0.172.0; Antigravity CLI (version not recorded) | 2026-12-08 | documented |
| A3 | context-ceiling | Claude Code 1M models compact near 367K tokens (400K window by default); 200K models compact at 200K; with auto-compact off, the session stops. | [CC model config] | Claude Code docs, CLI 2.1.339 | 2026-12-08 | documented |
| A3 | context-ceiling | Compaction keeps system prompt, CLAUDE.md, rules, memory, the plan, five recent files and skill bodies; the rest becomes a summary. | [CC context] | Claude Code docs, CLI 2.1.339 | 2026-12-08 | documented |
| A3 | context-ceiling | Codex compacts at `model_auto_compact_token_limit`; `ContextWindowExceeded` ends the turn and is never retried. | [Codex error.rs] | Codex CLI 0.172.0 | 2026-12-08 | documented |
| A3 | context-ceiling | Gemini CLI compresses at half the context window by default (`model.compressionThreshold` 0.5). | [Gemini config] | Gemini CLI docs 0.71.0 | 2026-12-08 | documented |
| A3 | context-ceiling | Antigravity's compaction threshold is fixed and reported near 500K tokens. | [agy forum] | Antigravity CLI (version not recorded) | 2026-12-08 | observed |
| A3 | context-ceiling | Workers send HANDOFF near 150K tokens; the lead restarts them fresh from their resume note. | the lead/worker protocol | protocol design | 2026-12-08 | own design |
| A3 | context-ceiling | 45% of interactive sessions compact at least once; first compaction at median 3.2 h (p10 65 min, p90 14.6 h). | measured: 311 sessions | Claude Code 2.1.319–2.1.339 | 2026-12-08 | measured |
| A4 | turn-ended-idle | Background work cut off by a restart appears as a note in the resumed transcript; no turn starts until the next prompt. | [CC sessions] | Claude Code docs, CLI 2.1.339 | 2026-12-08 | documented |
| A4 | turn-ended-idle | Whether finished background work starts a turn in an idle interactive session is not documented. | [CC subagents] | Claude Code docs, CLI 2.1.339 | 2026-12-08 | assumed |
| A4 | turn-ended-idle | Claude Code `-p` takes one more turn per finished background command, then stops leftovers after 10 min idle. | [CC headless] | Claude Code docs, CLI 2.1.339 | 2026-12-08 | documented |
| A4 | turn-ended-idle | Codex `notify` runs a program on `agent-turn-complete` with thread id and last message. | [Codex config advanced] | Codex CLI 0.172.0 | 2026-12-08 | documented |
| A5 | interactive-dialog | Claude Code shows a trust dialog on first interactive start in a folder; `-p` and SDK runs never do. | [CC permissions] | Claude Code docs, CLI 2.1.339 | 2026-12-08 | documented |
| A5 | interactive-dialog | `claude agents --json` gives `state` (working, blocked, done, failed, stopped) and `waitingFor` (permission prompt, input needed, dialog open). | [CC agent view] | Claude Code docs, CLI 2.1.339 | 2026-12-08 | documented |
| A5 | interactive-dialog | On persistent 429, interactive Gemini CLI opens a model-fallback dialog that blocks until answered. | [Gemini routing] | Gemini CLI docs 0.71.0 | 2026-12-08 | documented |
| A6 | rate-limit-quota | Subscription limits run on 5-hour and weekly windows; a stop shows `Usage limit reached · limit resets <time>`, then auto-continues at reset, at most three times. | [CC interactive] | Claude Code docs, CLI 2.1.339 | 2026-12-08 | documented |
| A6 | rate-limit-quota | `-p` and SDK runs at a plan limit end with an error result. | [CC interactive] | Claude Code docs, CLI 2.1.339 | 2026-12-08 | assumed |
| A6 | rate-limit-quota | Each stop writes an `isApiErrorMessage` record with `error: rate_limit` and reset text, repeated on every re-attempt. | measured: up to 880 records in one session | Claude Code 2.1.319–2.1.339 | 2026-12-08 | measured |
| A6 | rate-limit-quota | Codex ends the turn with "Try again at <time>" and never retries; Gemini CLI does not retry quota resets over 30 s away. | [Codex error.rs]; [Gemini retry] | Codex CLI 0.172.0; Gemini CLI docs 0.71.0 | 2026-12-08 | documented |
| A6 | rate-limit-quota | `agy usage` prints quota; a 429 `RESOURCE_EXHAUSTED` is reported to block the whole account. | [agy reference] | Antigravity CLI (version not recorded) | 2026-12-08 | observed |
| A7 | api-error-retry | Claude Code retries up to 10 times with backoff; `-p` emits `system/api_retry` events; silence cut at 300 s (events) or 180 s (first byte). | [CC errors]; [CC network] | Claude Code docs, CLI 2.1.339 | 2026-12-08 | documented |
| A7 | api-error-retry | Transcripts hold no 529 or 5xx records: retries are not written, only the final failure. | measured: all transcripts, 14 days | Claude Code 2.1.319–2.1.339 | 2026-12-08 | measured |
| A7 | api-error-retry | Codex retries HTTP 4 and streams 5 times, 5 min stream idle limit; Gemini CLI tries 10 times, 5 s backoff doubling to 30 s. | [Codex config]; [Gemini retry] | Codex CLI 0.172.0; Gemini CLI docs 0.71.0 | 2026-12-08 | documented |
| A8 | safeguard-refusal | A refusal is HTTP 200 with `stop_reason: refusal`; SDK and `-p` results carry it and no `structured_output`. | [API stop reasons]; [SDK loop] | Claude API docs; Agent SDK docs, CLI 2.1.339 | 2026-12-08 | documented |
| A8 | safeguard-refusal | Some models re-run a flagged request on a fallback model; with no fallback the transcript gets `model_refusal_no_fallback`. | [CC cache]; measured | Claude Code docs, CLI 2.1.339; Claude Code 2.1.319–2.1.339 | 2026-12-08 | documented |
| A8 | safeguard-refusal | After a refusal with no fallback, the turn ends and the session idles at its prompt. | none | not observed | not checked | assumed |
| A9 | prompt-cache | API cache entries live 5 min, refreshed on use; 1-hour entries cost 2× input to write; reads cost 0.1× or less. | [API cache] | Claude API docs | 2026-12-08 | documented |
| A9 | prompt-cache | Claude Code's main conversation gets 1 h on a subscription within plan usage, 5 min on API keys; subagents and compaction get 5 min. | [CC cache] | Claude Code docs, CLI 2.1.339 | 2026-12-08 | documented |
| A9 | prompt-cache | A wake after the TTL, a model switch or a fallback reprocesses the whole history uncached; compacting an old resumed session costs most. | [CC cache] | Claude Code docs, CLI 2.1.339 | 2026-12-08 | documented |
| A10 | transcript-storage | Claude Code writes `~/.claude/projects/<cwd-slug>/<session-id>.jsonl`, subagents under `<session>/subagents/`; files over 30 days old are deleted. | [CC sessions] | Claude Code docs, CLI 2.1.339 | 2026-12-08 | documented |
| A10 | transcript-storage | The entry format is internal and changes between versions; stable reads are `/export`, `-p` JSON, hook `transcript_path`. | [CC sessions] | Claude Code docs, CLI 2.1.339 | 2026-12-08 | documented |
| A10 | transcript-storage | Every transcript file is named by its session id and holds one session id. | measured: 9,486 files | Claude Code 2.1.319–2.1.339 | 2026-12-08 | measured |
| A10 | transcript-storage | Codex writes `$CODEX_HOME/sessions/YYYY/MM/DD/rollout-*.jsonl`, may compress idle ones to `.jsonl.zst`; `exec --ephemeral` writes none. | [Codex rollout] | Codex CLI 0.172.0 | 2026-12-08 | documented |
| A10 | transcript-storage | Gemini CLI writes `~/.gemini/tmp/<project_hash>/chats/session-*.jsonl` and deletes after 30 days. | [Gemini sessions] | Gemini CLI docs 0.71.0 | 2026-12-08 | documented |
| A10 | transcript-storage | Antigravity keeps `transcript.jsonl` and a SQLite file per conversation. | [agy #76] | Antigravity CLI (version not recorded) | 2026-12-08 | observed |
| A11 | hooks | Claude Code has 34 hook events; exit 2 blocks where blocking is allowed; failures and timeouts let the action proceed unless `onFailure: block`. | [CC hooks] | Claude Code docs, CLI 2.1.339 | 2026-12-08 | documented |
| A11 | hooks | Codex loads hooks from `~/.codex/hooks.json`, `config.toml` and trusted project layers. | [Codex config advanced] | Codex CLI 0.172.0 | 2026-12-08 | documented |
| A11 | hooks | Session-bus delivery is a hook that runs only at session start and prompt submit. | [bus deliver.rs] | bus in this repository, foremain 0.1.0 | 2026-12-08 | documented |
| A12 | permission-mode | Claude Code modes: default, acceptEdits, plan, auto, dontAsk, bypassPermissions; `ask` rules, questions and plan approval wait for a human. | [CC modes] | Claude Code docs, CLI 2.1.339 | 2026-12-08 | documented |
| A12 | permission-mode | `-p` denies unapproved calls unless a hook or prompt tool approves; auto mode pauses after 3 classifier blocks in a row or 20 total. | [CC headless]; [CC modes] | Claude Code docs, CLI 2.1.339 | 2026-12-08 | documented |
| A12 | permission-mode | Codex pairs `approval_policy` with `sandbox_mode` (read-only, workspace-write, danger-full-access); `exec` rejects all approval requests. | [Codex config] | Codex CLI 0.172.0 | 2026-12-08 | documented |
| A12 | permission-mode | Gemini CLI turns `ask_user` into deny when headless; Antigravity soft-denies and still exits 0. | [Gemini policy]; [agy headless] | Gemini CLI docs 0.71.0; Antigravity CLI (version not recorded) | 2026-12-08 | documented |
| A13 | instruction-drift | An agent may act other than its brief (misread, momentum, ignored rule, over-correction); no runtime reports it. | none | not observed | not checked | assumed |
| A14 | scheduled-wakeup | `/loop` and cron tasks fire only while the CLI runs and is idle; missed fires are not replayed; tasks expire after 30 days. | [CC scheduled] | Claude Code docs, CLI 2.1.339 | 2026-12-08 | documented |
| A15 | worktree-isolation | `--worktree` makes `.claude/worktrees/<name>/`; interactive exit removes a clean unnamed one; `-p` leaves worktree and lock behind. | [CC worktrees] | Claude Code docs, CLI 2.1.339 | 2026-12-08 | documented |
| A16 | model-clock | The model has no clock; times it writes are its own estimate unless it reads the system clock. | none | not observed | not checked | assumed |

### B. Subagents and background tasks

A session can start helpers: subagents, background shell commands, monitors. These rows cover whether helpers outlive their parent and whether their results get read.

| ID | Behaviour | What the runtime does | Source | Seen on | Verified | Confidence |
|---|---|---|---|---|---|---|
| B1 | background-dies-with-parent | Claude Code stops background tasks at exit, detached ones included; resume does not restore background shells or monitors. | [CC interactive]; [CC sessions] | Claude Code docs, CLI 2.1.339 | 2026-12-08 | documented |
| B1 | background-dies-with-parent | A foreground subagent's background command is killed when the subagent ends, despite a promised completion notice. | [CC #83627] | Claude Code 2.1.220 | 2026-12-08 | observed |
| B1 | background-dies-with-parent | The account rotator resumes a session on another account without its background shells and helpers. | the account rotator's design | account rotator design | 2026-12-08 | own design |
| B2 | subagent-output-unread | A background subagent's result arrives as a notification "in a later turn". | [CC subagents] | Claude Code docs, CLI 2.1.339 | 2026-12-08 | documented |
| B2 | subagent-output-unread | A subagent that ended its turn is not re-invoked when its background task finishes; output sits on disk. | [CC #78782] | Claude Code 2.1.214, 2.1.221 | 2026-12-08 | observed |
| B2 | subagent-output-unread | A background subagent can wedge before its first reply: user records only, no assistant record. | [CC #86200] | Claude Code (version not recorded) | 2026-12-08 | observed |
| B3 | subagent-scope-overreach | Background subagents get fewer tools; their permission prompts surface in the main session, naming the subagent. | [CC subagents] | Claude Code docs, CLI 2.1.339 | 2026-12-08 | documented |
| B3 | subagent-scope-overreach | A delegated agent acting beyond its brief leaves no runtime signal of its own. | none | not observed | not checked | assumed |

### C. SDK and framework loop

SDKs run the same agent loop inside a program instead of a terminal. These rows cover tool timeouts, turn and budget limits, and what state survives a restart.

| ID | Behaviour | What the runtime does | Source | Seen on | Verified | Confidence |
|---|---|---|---|---|---|---|
| C1 | tool-call-timeout-retry | No SDK-level tool timeout; Bash moves to the background at 120 s; unattended background commands stop at 30 min (up to 2 h). | [CC tools] | Agent SDK docs, CLI 2.1.339 | 2026-12-08 | documented |
| C1 | tool-call-timeout-retry | `maxTurns` and `maxBudgetUsd` end a run with `error_max_turns` or `error_max_budget_usd` and no `result`. | [SDK loop] | Agent SDK docs, CLI 2.1.339 | 2026-12-08 | documented |
| C2 | state-persistence | On SIGTERM no new calls start and the open turn gets no result record; a crash emits `error_during_execution`. | [CC headless] | Agent SDK docs, CLI 2.1.339 | 2026-12-08 | documented |
| C2 | state-persistence | `sessionStore` retries an append 3 times, then emits `mirror_error` and drops the batch. | [SDK store] | Agent SDK docs, CLI 2.1.339 | 2026-12-08 | documented |
| C2 | state-persistence | Managed Agents checkpoint the sandbox at idle; state lasts 30 days from creation; status is `idle`, `running`, `rescheduling` or `terminated`. | [MA events]; [MA ops] | Managed Agents docs (beta 2026-04-01) | 2026-12-08 | documented |
| C3 | config-not-reloaded | Claude Code resume does not restore `--mcp-config`, `--settings`, `--add-dir` or tool allow/deny flags. | [CC sessions] | Claude Code docs, CLI 2.1.339 | 2026-12-08 | documented |
| C3 | config-not-reloaded | Our long-running services (relay, merge-queue script, stall detector) keep the configuration read at start. | none | not observed | not checked | assumed |

### D. MCP

MCP connects an agent to tool servers over stdio or HTTP. The current revision (2026-07-28) is stateless; the older handshake revision (2025-11-25) is still widely run, and the two differ on sessions, resumption, cancellation and liveness.

| ID | Behaviour | What the runtime does | Source | Seen on | Verified | Confidence |
|---|---|---|---|---|---|---|
| D1 | server-connect-late | Claude Code `-p` waits up to 30 s (`MCP_TIMEOUT`) for servers; a stdio server that fails is skipped; tool search loads tools on demand. | [CC MCP] | Claude Code docs, CLI 2.1.339 | 2026-12-08 | documented |
| D1 | server-connect-late | Codex gives servers 10 s; `required = true` fails startup; optional servers get 1 s before the tool list is built. | [Codex MCP] | Codex CLI 0.172.0 | 2026-12-08 | documented |
| D1 | server-connect-late | No handshake: each request carries version and capabilities; a client may call `server/discover` first. | [MCP changelog] | MCP 2026-07-28 | 2026-12-08 | documented |
| D1 | server-connect-late | `initialize` then `notifications/initialized` must precede other requests. | [MCP 2025 lifecycle] | MCP 2025-11-25 | 2026-12-08 | documented |
| D2 | transport-drop | Claude Code retries a dropped remote server 5 times, then marks it failed; `-p` restarts a dead stdio server on next call. | [CC MCP] | Claude Code docs, CLI 2.1.339 | 2026-12-08 | documented |
| D2 | transport-drop | Tool call timeouts: Claude Code about 28 h when unset, Codex 60 s, Gemini CLI 10 min. | [CC MCP]; [Codex MCP]; [Gemini MCP] | Claude Code docs, CLI 2.1.339; Codex CLI 0.172.0; Gemini CLI docs 0.71.0 | 2026-12-08 | documented |
| D2 | transport-drop | A broken stream loses the in-flight request, re-sent under a new id; closing an HTTP stream cancels; `ping` is removed. | [MCP changelog] | MCP 2026-07-28 | 2026-12-08 | documented |
| D2 | transport-drop | Streams resume with `Last-Event-ID`; a disconnect is not a cancel; `ping` checks liveness. | [MCP 2025 transports] | MCP 2025-11-25 | 2026-12-08 | documented |
| D3 | auth-refresh | Claude Code on a 401 refreshes the token, reconnects and retries once before flagging the server. | [CC MCP] | Claude Code docs, CLI 2.1.339 | 2026-12-08 | documented |
| D3 | auth-refresh | OAuth 2.1 on HTTP only; refresh tokens are optional, so without one the interactive login repeats; 403 `insufficient_scope` triggers a scope step-up. | [MCP auth] | MCP 2026-07-28 | 2026-12-08 | documented |
| D4 | server-visibility | Per request a server sees version, capabilities, optional client name, trace context, arguments and, on HTTP, the bearer token; no session id. | [MCP changelog] | MCP 2026-07-28 | 2026-12-08 | documented |
| D4 | server-visibility | A server may assign `Mcp-Session-Id`, echoed on every request, and end it at any time with a 404. | [MCP 2025 transports] | MCP 2025-11-25 | 2026-12-08 | documented |
| D4 | server-visibility | Servers must check token audience and never pass client tokens upstream; stdio servers read credentials from their environment. | [MCP auth] | MCP 2026-07-28 | 2026-12-08 | documented |
| D4 | server-visibility | A server does not see the conversation, other servers' tools, approvals, or whether the agent is idle. | none | not observed | not checked | assumed |

### E. Terminal multiplexer

Interactive sessions run in tmux panes, and scripts drive them by typing keys and reading the screen. These rows cover what a pane reports, how typed input lands, and how agents are launched.

| ID | Behaviour | What the runtime does | Source | Seen on | Verified | Confidence |
|---|---|---|---|---|---|---|
| E1 | pane-shell-fallback | `pane_current_command` names the foreground process; `pane_pid` is the first process, usually the shell. | [tmux(1)] | tmux 3.6 | 2026-12-08 | documented |
| E1 | pane-shell-fallback | A Node-based agent CLI shows as `node`, so the name alone may not identify the agent. | none | not observed | not checked | assumed |
| E2 | busy-pane-input | `send-keys` reads words as key names unless `-l`; send text with `-l`, then Return as a separate call. | [tmux(1)] | tmux 3.6 | 2026-12-08 | documented |
| E2 | busy-pane-input | Codex treats a fast character burst as a paste, so a Return inside it becomes a newline. | [Codex paste burst] | Codex CLI 0.172.0 | 2026-12-08 | documented |
| E2 | busy-pane-input | A TUI dialog can swallow Return while `send-keys` reports success; keys sent before start-up finishes can be dropped. | [orca #13805]; [netsky codex.rs] | third-party TUI report | 2026-12-08 | observed |
| E2 | busy-pane-input | `codex queue --thread <id>` delivers a message without typing into the pane. | [Codex commands] | Codex CLI 0.172.0 | 2026-12-08 | documented |
| E3 | pane-identity-shift | Pane `%N`, window `@N` and session `$N` ids hold for the object's life; window and pane indexes renumber. | [tmux(1)] | tmux 3.6 | 2026-12-08 | documented |
| E4 | pane-dead-or-missing | `pane_dead` is visible only with `remain-on-exit`; otherwise the pane disappears. | [tmux(1)] | tmux 3.6 | 2026-12-08 | documented |
| E4 | pane-dead-or-missing | A user service keeps the tmux session alive; its windows and agents do not return after a reboot. | the orchestration layer's design | orchestration layer design | 2026-12-08 | own design |
| E5 | launch-environment | The launcher sets model, permission mode and prompt, answers start-up dialogs, and exits with distinct codes for started, dialog stuck, prompt not seen, no input box in 90 s. | the launcher's design | launcher design | 2026-12-08 | own design |
| E5 | launch-environment | In a never-trusted folder, Claude Code `-p` connects `.mcp.json` servers unasked, runs project hooks and ignores project allow rules. | [CC permissions] | Claude Code docs, CLI 2.1.339 | 2026-12-08 | documented |
| E5 | launch-environment | A resumed Codex exec reuses its stored directory and sandbox unless flags come before `resume`. | [Codex exec] | Codex CLI 0.172.0 | 2026-12-08 | documented |
| E5 | launch-environment | An open inherited stdin pipe can stall Antigravity print mode; `stdin=/dev/null` avoids it. | [agy #318] | Antigravity CLI (version not recorded) | 2026-12-08 | observed |

### R. Job relay

The job relay carries shell-script jobs from a queue folder to temporary cloud machines and brings their records back. These rows describe its design and its outcomes over 2,019 jobs in nine days.

| ID | Behaviour | What the runtime does | Source | Seen on | Verified | Confidence |
|---|---|---|---|---|---|---|
| R1 | job-held | A job over 30 min whose class last failed is held until each failure has a recorded fix and a passing probe; re-checked each minute. | the relay's design | relay design | 2026-12-08 | own design |
| R2 | job-exit-code | Completion is a one-line `result` file; 143 is cancelled, 255 a host stop, other codes the job's own; no wall-clock limit. | the relay's design | relay design | 2026-12-08 | own design |
| R2 | job-exit-code | 57.6% exit 0, 24.3% exit 1, 9.8% cancelled, 3.0% relay error, 2.5% exit 3, 0.7% refused, 2.1% ten other exit codes. | measured: 2,019 jobs | relay records | 2026-12-08 | measured |
| R3 | kept-vm-capacity | Up to 10 slots per host, one kept for probes; a job without room returns to the queue with a WAITING note; host start retried 3 times. | the relay's design | relay design | 2026-12-08 | own design |
| R4 | long-run-no-probe | Jobs declare expected length and vouching probes; probes run median 0.9 min (p90 24.7), full runs 9.3 min (p90 65.2). | the relay's design; measured: 1,140 runs | relay design; relay records | 2026-12-08 | measured |
| R5 | job-input-rendering | Comment lines declare pool, disk, memory, length and probes; credential-shaped text, identical resubmits of a failure and unpushed commits are refused. | the relay's design | relay design | 2026-12-08 | own design |
| R6 | relay-state-drift | Each job's stage is kept on disk and a restarted relay resumes from it; slot records can disagree with live hosts. | the relay's design | relay design | 2026-12-08 | own design |
| R7 | placement-capability-mismatch | Jobs go to the pool they declare; the relay does not check that the host has every tool or credential needed. | the relay's design | relay design | 2026-12-08 | assumed |
| R8 | shared-resource-collision | Machines a run leaves alive keep their slot as a lab for two hours unless renewed; later jobs can share it. | the relay's design | relay design | 2026-12-08 | own design |

### G. Session bus

The session bus carries messages between agent sessions on one or more machines. These rows cover addressing, delivery timing and transport.

| ID | Behaviour | What the runtime does | Source | Seen on | Verified | Confidence |
|---|---|---|---|---|---|---|
| G1 | message-to-dead-address | Events name up to eight recipients by session id, track, agent name or party; an event addressed to a session id reaches only that id, so a session whose id changed stops collecting its messages. | [bus model bus.rs] | bus in this repository, foremain 0.1.0 | 2026-12-08 | documented |
| G2 | message-backlog | Delivery into a session's context happens only at session start or prompt submit; an idle session sees nothing until something types into it or it reads the bus itself. | [bus deliver.rs] | bus in this repository, foremain 0.1.0 | 2026-12-08 | documented |
| G2 | message-backlog | Acknowledgements are events referring to another event by id or timestamp; each session keeps a byte-offset read cursor per namespace. | [bus file.rs]; [bus CLI bus.rs] | bus in this repository, foremain 0.1.0 | 2026-12-08 | documented |
| G3 | broadcast-noise | Levels are info, warn, urgent; each delivery shows at most 5 info, 8 warn and 20 urgent or addressed events within 16 KB, each limit set by an environment variable. | [bus deliver.rs]; [bus model bus.rs] | bus in this repository, foremain 0.1.0 | 2026-12-08 | documented |
| G4 | bus-replication-fault | Each machine keeps an append-only JSONL log per namespace; the daemon replicates signed events over mutual TLS and, while the link is degraded, copies missing lines over ssh every 60 s. | [abusd main.rs]; [abusd tls.rs]; [bus syncssh.rs] | bus in this repository, foremain 0.1.0 | 2026-12-08 | documented |
| G5 | bus-client-limits | The log is archived by rename when its month ends; `foremain retention` removes archived months older than the retention period; clients read from their cursor to the end. | [bus file.rs]; [retention.rs] | bus in this repository, foremain 0.1.0 | 2026-12-08 | documented |

### H. Forge, merge queue and review

Changes reach the main branch through pull requests, a reviewer verdict and a merge queue. These rows cover who queues, what counts as a verdict, and what the forge does.

| ID | Behaviour | What the runtime does | Source | Seen on | Verified | Confidence |
|---|---|---|---|---|---|---|
| H1 | merge-queue-stall | Only the lead queues, via a 5-min script: not draft, not conflicting, all latest checks passed, non-author verdict on the head. | the merge-queue script's design | merge-queue script design | 2026-12-08 | own design |
| H1 | merge-queue-stall | An ejected head is not retried until a new head is pushed; hold and skip lists exclude PRs. | the merge-queue script's design | merge-queue script design | 2026-12-08 | own design |
| H2 | review-missing | A reviewer posts PASS or BLOCK naming the PR head; the author's verdict does not count; a later BLOCK wins. | the lead/worker protocol | protocol design | 2026-12-08 | own design |
| H3 | branch-stale-rerun | A stale branch or stuck check needs an update, rerun or close-reopen before the queue accepts it. | none | not observed | not checked | assumed |
| H4 | auto-merge-unset | PRs are queued by script, not forge auto-merge; a PR the script skips stays unqueued. | the merge-queue script's design | merge-queue script design | 2026-12-08 | own design |
| H5 | token-scope | A forge token missing a scope gets 403 on that call while other calls succeed. | none | not observed | not checked | assumed |
| H6 | integration-conflict | Changes can pass alone and fail together; the main-branch watcher reverts a commit that turned a passing check red. | the CI watcher's design | CI watcher design | 2026-12-08 | own design |
| H7 | green-definition-mismatch | The forge's required checks can differ from the expected set; the queue script requires every latest check. | the merge-queue script's design | merge-queue script design | 2026-12-08 | own design |
| H8 | release-sequencing | Release PRs are queued by hand, only after the fixes they carry have merged. | the merge-queue script's design | merge-queue script design | 2026-12-08 | own design |
| H9 | forge-api-limits | Forge APIs page results, share rate limits across one login, and lag behind head updates. | none | not observed | not checked | assumed |

### I. CI

CI runs the checks that gate the merge queue. These rows cover time limits, outages, self-describing gates, capacity and cancellation.

| ID | Behaviour | What the runtime does | Source | Seen on | Verified | Confidence |
|---|---|---|---|---|---|---|
| I1 | ci-flake-timeout | Workers wait on CI with one blocking watch; the main-branch watcher reruns an outside-cause failure once. | the CI watcher's design | CI watcher design | 2026-12-08 | own design |
| I2 | ci-provider-outage | A hosted CI outage queues or fails checks on every PR at once. | none | not observed | not checked | assumed |
| I3 | ci-gate-regenerate | Some gates print their own fix (regenerate, re-sign) that changes committed files only. | none | not observed | not checked | assumed |
| I4 | ci-cost-capacity | Runner capacity caps concurrent jobs; cache misses lengthen runs. | none | not observed | not checked | assumed |
| I5 | ci-concurrency-cancel | Concurrency groups or duplicate triggers cancel runs and can leave a head with no successful result. | none | not observed | not checked | assumed |

### J. Handoffs and notes

Work passes from the lead to a worker by brief, back by status report, and to a reviewer for a verdict. These rows cover the notes that carry it and where state is kept.

| ID | Behaviour | What the runtime does | Source | Seen on | Verified | Confidence |
|---|---|---|---|---|---|---|
| J1 | brief-ambiguity | Each worker has a brief and common rules; its launch prompt points at both plus any resume note. | the lead/worker protocol | protocol design | 2026-12-08 | own design |
| J2 | resume-note-stale | A worker blocked over 15 min writes a resume note, records its wait, tells the lead and exits; a 5-min timer resumes it. | the lead/worker protocol | protocol design | 2026-12-08 | own design |
| J3 | lost-on-rotation | State held only in context is lost at a fresh restart; compaction keeps only listed items (A3). | [CC context] | Claude Code docs, CLI 2.1.339 | 2026-12-08 | documented |
| J4 | role-duplication | Two processes resuming one session write one transcript and lose messages; `--fork-session` avoids it. | [CC sessions] | Claude Code docs, CLI 2.1.339 | 2026-12-08 | documented |
| J5 | report-overstates | Workers report READY FOR REVIEW (PR and head), BLOCKED, DONE, PARKED or HANDOFF; nothing verifies the claim. | the lead/worker protocol | protocol design | 2026-12-08 | own design |
| J6 | split-source-of-truth | An hourly index copies worker, open-item and job state that also lives in the forge, relay and bus. | the lead/worker protocol | protocol design | 2026-12-08 | own design |
| J7 | single-party-bottleneck | Only the lead queues PRs, and release PRs by hand. | the merge-queue script's design | merge-queue script design | 2026-12-08 | own design |

### K. Detectors and watchdogs

Detectors read artifacts and act when work looks stuck. These rows cover the stall detector and the runtimes' own supervisors.

| ID | Behaviour | What the runtime does | Source | Seen on | Verified | Confidence |
|---|---|---|---|---|---|---|
| K1 | detector-false-positive | Every 10 min the stall detector reads forge, relay, bus and panes and applies nine rules with 10–60 min thresholds. | the stall detector's design | stall detector design | 2026-12-08 | own design |
| K2 | remedy-no-effect | Each stall: wake the owner's pane, report to the lead, mark urgent 20 min later, then clear. | the stall detector's design | stall detector design | 2026-12-08 | own design |
| K3 | watchdog-resurrects | The Claude Code supervisor restarts an unresponsive session after machine sleep; `claude respawn` restarts on request. | [CC agent view] | Claude Code docs, CLI 2.1.339 | 2026-12-08 | documented |
| K3 | watchdog-resurrects | An idle sweep resumes windows whose agent exited; a login-expiry sweep revives sessions on a fallback account. | the orchestration layer's design | orchestration layer design | 2026-12-08 | own design |
| K4 | detector-blind | Transcript mtime and last-record meaning are undocumented, and the format changes between versions. | [CC sessions] | Claude Code docs, CLI 2.1.339 | 2026-12-08 | documented |
| K5 | vacuous-pass | Stall-detector actions need a sentinel file; without it every run is dry but still rewrites its status page. | the stall detector's design | stall detector design | 2026-12-08 | own design |
| K5 | vacuous-pass | Antigravity headless soft-denies approvals it cannot get and still exits 0. | [agy headless] | Antigravity CLI (version not recorded) | 2026-12-08 | documented |

### L. Credentials, accounts and approvals

Agents act with credentials, plan accounts and approvals that belong to people and machines. These rows cover limits, expiry, human-only steps and scope.

| ID | Behaviour | What the runtime does | Source | Seen on | Verified | Confidence |
|---|---|---|---|---|---|---|
| L1 | account-limit-rotation | Every 5 min the rotator reads weekly usage; at a limit prompt it stops the session and resumes the same id on the account with most room. | the account rotator's design | account rotator design | 2026-12-08 | own design |
| L2 | interactive-auth-human | Codex `mcp login --no-browser` serves headless hosts; Gemini CLI exits 41 and Antigravity "authentication required" instead of hanging. | [Codex MCP]; [Gemini exit codes]; [agy headless] | Codex CLI 0.172.0; Gemini CLI docs 0.71.0; Antigravity CLI (version not recorded) | 2026-12-08 | documented |
| L3 | credential-expiry | Codex never retries `RefreshTokenFailed` or auth denials; the turn ends. | [Codex error.rs] | Codex CLI 0.172.0 | 2026-12-08 | documented |
| L3 | credential-expiry | A credential failing mid-session writes an `authentication_failed` API error record. | measured: 20 sessions | Claude Code 2.1.319–2.1.339 | 2026-12-08 | measured |
| L4 | privilege-grant | Full-access switches: `bypassPermissions`, Codex `--yolo`, Gemini yolo (command line only), Antigravity `--dangerously-skip-permissions`. | [CC modes]; [Gemini CLI ref] | Claude Code docs, CLI 2.1.339; Codex CLI 0.172.0; Gemini CLI docs 0.71.0; Antigravity CLI (version not recorded) | 2026-12-08 | documented |
| L4 | privilege-grant | Gemini `trust: true` on an MCP server skips confirmation for all its tools. | [Gemini MCP] | Gemini CLI docs 0.71.0 | 2026-12-08 | documented |
| L5 | machine-local-credentials | Codex keeps `auth.json` under `CODEX_HOME`; Claude Code stores folder trust in `~/.claude.json`; neither travels with the repo. | [Codex exec]; [CC permissions] | Codex CLI 0.172.0; Claude Code docs, CLI 2.1.339 | 2026-12-08 | documented |

### M. Host resources and storage

Agents, builds and relays share disk, memory and CPU on each host. These rows cover limits, cleanup and processes that outlive their owner.

| ID | Behaviour | What the runtime does | Source | Seen on | Verified | Confidence |
|---|---|---|---|---|---|---|
| M1 | disk-full | Claude Code kills a background task past 5 GB of output; Managed Agents sandboxes have 10 GB disk; the bus never prunes. | [CC interactive]; [MA sandboxes] | Claude Code docs, CLI 2.1.339; Managed Agents docs (beta 2026-04-01); bus design | 2026-12-08 | documented |
| M2 | destructive-cleanup | Deleting a Managed Agents session deletes its files; `codex delete` is permanent; Claude Code removes clean unnamed worktrees at exit. | [MA ops]; [Codex commands]; [CC worktrees] | Managed Agents docs (beta 2026-04-01); Codex CLI 0.172.0; Claude Code docs, CLI 2.1.339 | 2026-12-08 | documented |
| M3 | cpu-mem-contention | Under memory pressure Claude Code stops background tasks of sessions idle 30 min or more. | [CC interactive] | Claude Code docs, CLI 2.1.339 | 2026-12-08 | documented |
| M3 | cpu-mem-contention | A build wrapper allows three heavy builds per machine; others wait with no timeout. | the build limiter's design | build limiter design | 2026-12-08 | own design |
| M4 | orphan-process | Claude Code `-p` can stay alive after its final text when earlier commands ran in the background. | [CC #61416] | Claude Code 2.1.148 | 2026-12-08 | observed |
| M4 | orphan-process | Processes started outside the agent (pane wrappers, samplers, relay labs) are not stopped when it exits. | none | not observed | not checked | assumed |

[CC headless]: https://code.claude.com/docs/en/headless.md "vendor documentation; no-personal: allow"
[CC agent view]: https://code.claude.com/docs/en/agent-view.md "vendor documentation; no-personal: allow"
[CC sessions]: https://code.claude.com/docs/en/sessions.md "vendor documentation; no-personal: allow"
[CC model config]: https://code.claude.com/docs/en/model-config.md "vendor documentation; no-personal: allow"
[CC context]: https://code.claude.com/docs/en/context-window.md "vendor documentation; no-personal: allow"
[CC subagents]: https://code.claude.com/docs/en/sub-agents.md "vendor documentation; no-personal: allow"
[CC permissions]: https://code.claude.com/docs/en/permissions.md "vendor documentation; no-personal: allow"
[CC interactive]: https://code.claude.com/docs/en/interactive-mode.md "vendor documentation; no-personal: allow"
[CC errors]: https://code.claude.com/docs/en/errors.md "vendor documentation; no-personal: allow"
[CC network]: https://code.claude.com/docs/en/network-config.md "vendor documentation; no-personal: allow"
[CC cache]: https://code.claude.com/docs/en/prompt-caching.md "vendor documentation; no-personal: allow"
[CC hooks]: https://code.claude.com/docs/en/hooks.md "vendor documentation; no-personal: allow"
[CC modes]: https://code.claude.com/docs/en/permission-modes.md "vendor documentation; no-personal: allow"
[CC scheduled]: https://code.claude.com/docs/en/scheduled-tasks.md "vendor documentation; no-personal: allow"
[CC worktrees]: https://code.claude.com/docs/en/worktrees.md "vendor documentation; no-personal: allow"
[CC tools]: https://code.claude.com/docs/en/tools-reference.md "vendor documentation; no-personal: allow"
[CC MCP]: https://code.claude.com/docs/en/mcp.md "vendor documentation; no-personal: allow"
[CC #61416]: https://github.com/anthropics/claude-code/issues/61416
[CC #78782]: https://github.com/anthropics/claude-code/issues/78782
[CC #83627]: https://github.com/anthropics/claude-code/issues/83627
[CC #86200]: https://github.com/anthropics/claude-code/issues/86200
[SDK loop]: https://code.claude.com/docs/en/agent-sdk/agent-loop.md "vendor documentation; no-personal: allow"
[SDK store]: https://code.claude.com/docs/en/agent-sdk/session-storage.md "vendor documentation; no-personal: allow"
[API cache]: https://platform.claude.com/docs/en/build-with-claude/prompt-caching.md "vendor documentation; no-personal: allow"
[API stop reasons]: https://platform.claude.com/docs/en/build-with-claude/handling-stop-reasons.md "vendor documentation; no-personal: allow"
[MA events]: https://platform.claude.com/docs/en/managed-agents/events-and-streaming.md "vendor documentation; no-personal: allow"
[MA ops]: https://platform.claude.com/docs/en/managed-agents/session-operations.md "vendor documentation; no-personal: allow"
[MA sandboxes]: https://platform.claude.com/docs/en/managed-agents/cloud-sandboxes-reference.md "vendor documentation; no-personal: allow"
[Codex config]: https://learn.chatgpt.com/docs/config-file/config-reference "vendor documentation; no-personal: allow"
[Codex config advanced]: https://learn.chatgpt.com/docs/config-file/config-advanced "vendor documentation; no-personal: allow"
[Codex commands]: https://learn.chatgpt.com/docs/developer-commands?surface=cli "vendor documentation; no-personal: allow"
[Codex exec]: https://learn.chatgpt.com/docs/non-interactive-mode "vendor documentation; no-personal: allow"
[Codex MCP]: https://learn.chatgpt.com/docs/extend/mcp?surface=cli "vendor documentation; no-personal: allow"
[Codex exec.rs]: https://github.com/openai/codex/blob/main/codex-rs/exec/src/lib.rs
[Codex error.rs]: https://github.com/openai/codex/blob/main/codex-rs/protocol/src/error.rs
[Codex rollout]: https://github.com/openai/codex/blob/main/codex-rs/rollout/src/compression.rs
[Codex paste burst]: https://github.com/openai/codex/blob/main/codex-rs/tui/src/bottom_pane/paste_burst.rs
[Gemini exit codes]: https://github.com/google-gemini/gemini-cli/blob/main/packages/core/src/utils/exitCodes.ts
[Gemini config]: https://github.com/google-gemini/gemini-cli/blob/main/docs/reference/configuration.md
[Gemini sessions]: https://github.com/google-gemini/gemini-cli/blob/main/docs/cli/session-management.md
[Gemini retry]: https://github.com/google-gemini/gemini-cli/blob/main/packages/core/src/utils/retry.ts
[Gemini routing]: https://github.com/google-gemini/gemini-cli/blob/main/docs/cli/model-routing.md
[Gemini policy]: https://github.com/google-gemini/gemini-cli/blob/main/docs/reference/policy-engine.md
[Gemini MCP]: https://github.com/google-gemini/gemini-cli/blob/main/docs/tools/mcp-server.md
[Gemini CLI ref]: https://github.com/google-gemini/gemini-cli/blob/main/docs/cli/cli-reference.md
[agy reference]: https://antigravity.google/docs/cli/reference
[agy resume]: https://antigravity.google/docs/cli/commands/resume
[agy headless]: https://antigravity.google/docs/cli/headless.md
[agy #76]: https://github.com/google-antigravity/antigravity-cli/issues/76
[agy #318]: https://github.com/google-antigravity/antigravity-cli/issues/318
[agy forum]: https://discuss.ai.google.dev/t/frustrated-with-aggressive-context-compaction-before-plan-execution/167983 "community forum thread; no-personal: allow"
[MCP changelog]: https://modelcontextprotocol.io/specification/2026-07-28/changelog "vendor documentation; no-personal: allow"
[MCP auth]: https://modelcontextprotocol.io/specification/2026-07-28/basic/authorization "vendor documentation; no-personal: allow"
[MCP 2025 transports]: https://modelcontextprotocol.io/specification/2025-11-25/basic/transports "vendor documentation; no-personal: allow"
[MCP 2025 lifecycle]: https://modelcontextprotocol.io/specification/2025-11-25/basic/lifecycle "vendor documentation; no-personal: allow"
[tmux(1)]: https://github.com/tmux/tmux/blob/master/tmux.1
[bus deliver.rs]: ../crates/foremain-bus/src/deliver.rs
[bus file.rs]: ../crates/foremain-bus/src/file.rs
[bus syncssh.rs]: ../crates/foremain-bus/src/syncssh.rs
[bus model bus.rs]: ../crates/foremain-core/src/bus.rs
[bus CLI bus.rs]: ../crates/foremain/src/bus.rs
[abusd main.rs]: ../crates/abusd/src/main.rs
[abusd tls.rs]: ../crates/abusd/src/tls.rs
[retention.rs]: ../crates/foremain-core/src/retention.rs
[orca #13805]: https://github.com/stablyai/orca/issues/13805
[netsky codex.rs]: https://docs.rs/crate/netsky-core/0.1.2/source/src/runtime/codex.rs

## 2. Hazards and signals

Each behaviour above can leave work stuck, lost or wrongly marked done, and the reconciler can only see that through artifacts a program reads without a model. Rates are per active session-hour (an hour of transcript records with gaps of 30 minutes or less; 3,883 interactive and 817 subagent hours in 14 days), per relay or CI run, per pull request, per handoff, or per event.

| ID | Failure it causes | Signal seen from outside | Prior | Basis |
|---|---|---|---|---|
| A1 | Work stops; typed messages land in a shell (E1). | No agent child of `pane_pid`; `pane_current_command` is a shell; `claude agents --json` state `failed` or `stopped`; non-zero exit file. | ≥0.018 restarts per active session-hour | measured: ≥71 restarts in 3,883 h (lower bound from CLI version changes) |
| A2 | Messages and watchers keep the dead id; resume notes point at it. | Old transcript ends with a `continued-in` record; new file has `forkedFrom`; registry session id changes for the pane. | 0.0013 per active session-hour | measured: 5 new-id continuations in 3,883 h |
| A3 | Context-only state lost; behaviour shifts after the summary; hard stop if compaction is off. | `compact_boundary` system record with paired `isCompactSummary` record; `invalid_request` record with context-length text. | 0.16 compactions per interactive session-hour; 0.05 per subagent hour; 1 in 9,175 headless runs | measured: 615 in 3,883 h; 43 in 817 h; hard context stops in 3 of 311 sessions |
| A4 | Agent waits at its prompt while its work is ready. | Last record is an assistant `end_turn`; transcript mtime old; `claude agents` status `idle`; a background output file newer than the transcript. | 0.42 gaps over 30 min per active session-hour | measured: 1,637 gaps in 3,883 h, in 165 of 311 sessions |
| A5 | Session holds on a dialog; typed text answers the dialog. | `state: blocked` with `waitingFor`; pane capture matches dialog text; `alternate_on=1` and no transcript growth. | ~0.02 per active session-hour | assumed; updated by section 3 |
| A6 | Session stops until reset or account change; re-attempts repeat the error. | Last record `isApiErrorMessage` with `error: rate_limit` and a reset time; Codex "Try again at"; Gemini exit 1. | ≥0.019 stops per active session-hour; 2.4 fleet episodes per day | measured: 73 of 311 sessions, 33 episodes in 14 days; 44 of 807 subagents; 0 headless |
| A7 | Long silent stretches; the turn ends after retries are spent. | `system/api_retry` events in stream output; transcript silent up to 300 s per attempt; final `server_error` record. | 0.006 surfaced errors per active session-hour | measured: 23 interactive sessions with a non-limit API error in 3,883 h |
| A8 | Task stops or turns aside mid-work. | `stop_reason: refusal`; `model_refusal_no_fallback` record; SDK result `stop_reason` refusal. | 0.0006 per active session-hour; 3.4e-5 per model response | measured: 3 sessions in 4,700 h; 16 in ~466,000 responses |
| A9 | First turn after idle is slow and costly; compaction of an old session costs most. | Time since last transcript record exceeds the TTL (5 min or 1 h); `/usage` shows cold. | 0.11–0.42 cold wakes per active session-hour (1 h TTL) | measured: gaps over 2 h 410, over 30 min 1,637, in 3,883 h |
| A10 | Watcher reads the wrong path, misses compressed or ephemeral sessions, or breaks on a format change. | Hook `transcript_path`; file name equals session id; `.jsonl.zst` next to `.jsonl`; parse failures on last line. | ~0.1 format change per CLI release | assumed; updated by section 3 |
| A11 | A hook blocks, alters or silently fails to run an action. | `hook_response` events; hook stderr; exit 2 where a block was not expected. | ~0.001 per active session-hour | assumed; updated by section 3 |
| A12 | Headless call denied silently, or interactive session waits for approval. | `permission_denials` in the result; `permission_denied` events; `waitingFor: permission prompt`. | ~0.05 per headless run with a write | assumed; updated by section 3 |
| A13 | Work differs from the brief and is reviewed or merged as if it matched. | Diff touches paths outside the brief; reviewer BLOCK on the head. | ~0.1 per brief | assumed; updated by section 3 |
| A14 | Scheduled wakeup dies with the session; missed fires not replayed. | Loop recorded in transcript but no live process; "wakeup will not fire" notice. | equal to A1 for sessions holding a loop | assumed; updated by section 3 |
| A15 | Leftover worktrees and locks; two agents share one tree. | `git worktree list` shows locked trees whose owner process is gone; `worktree-*` branches with no session. | ~0.5 leftovers per `-p` run with a worktree | documented no cleanup in `-p`; rate assumed; updated by section 3 |
| A16 | Notes and logs carry wrong times; waits computed from them misfire. | Agent-written timestamp differs from the record or file time by over 5 minutes. | ~0.05 per agent-written time | assumed; updated by section 3 |
| B1 | Background job ends silently when its parent exits or rotates. | Output file stops growing at the parent's exit time; process gone; "did not finish" note in resumed transcript. | A1 rate × share of sessions with background work | assumed; updated by section 3 |
| B2 | Finished result never read; parent idles waiting. | Subagent transcript or output file newer than the parent's; subagent transcript with user records and no assistant record. | ~0.05 per background task | assumed; updated by section 3 |
| B3 | Delegated agent changes or deletes beyond its brief. | Changes outside declared paths; deletes of objects the actor did not create. | ~0.01 per delegated task | assumed; updated by section 3 |
| C1 | Tool call hangs, or moves to the background and is forgotten. | "moved to the background" tool result with task id; `error_max_turns` or `error_max_budget_usd` result. | ~0.02 per run | assumed; updated by section 3 |
| C2 | State lost at restart; store mirror drops a batch. | `mirror_error` message; no result record after exit 143; Managed Agents status `terminated`. | ~0.01 per run | assumed; updated by section 3 |
| C3 | Service acts on old configuration. | Config file mtime newer than the service's process start time. | ~0.1 per config change | assumed; updated by section 3 |
| D1 | First turn runs without a server's tools. | `system/init` server list lacks a configured server; Codex required-server exit 1. | ~0.02 per run with MCP | assumed; updated by section 3 |
| D2 | Tool call lost, or hangs up to the timeout (about 28 h by default in Claude Code). | `tool_use` with no `tool_result` past the server timeout; stdio server pid gone; server shown failed. | ~0.005 per tool call | assumed; updated by section 3 |
| D3 | Server marked failed; a human must log in again. | 401 or 403 on the server; server flagged in `/mcp`; Codex `mcp login` pending. | ~0.01 per remote-server session-day | assumed; updated by section 3 |
| D4 | Reconciler expects a server to know session state it cannot see. | None at runtime: correlate through client info and trace context in request metadata. | 1 (a property of the protocol) | documented |
| E1 | Typed text runs as a shell command; wakes do nothing. | `pane_current_command` is a shell; no agent child of `pane_pid`. | equal to A1 (≥0.018 per active session-hour) | measured via A1 |
| E2 | Message lost, merged into a dialog, or left unsent in the input box. | Pane capture after send still shows the text; no new user record in the transcript within 10 s. | ~0.05 per typed message | assumed; updated by section 3 |
| E3 | Message goes to the wrong pane. | Target given as an index, not `%N`; registry `TMUX_PANE` differs from target. | ~0.01 per message by index | assumed; updated by section 3 |
| E4 | Pane and its agent gone. | Pane id absent from `tmux list-panes -a`; `pane_dead=1`; tmux server start time changed. | 1 per host reboot | the orchestration layer's design |
| E5 | Agent starts in the wrong directory, environment or account, or stalls at a start dialog. | Launcher exit code; no registry file 90 s after launch; `system/init` cwd differs. | ~0.02 per launch | assumed; updated by section 3 |
| R1 | Job waits on a probe nobody runs. | Held marker present and job still queued; held age past the release timer. | ~0.05 per long run | assumed; updated by section 3 |
| R2 | Ambiguous exits read as success or failure wrongly. | `result` file content; exit 143 or 255 versus the job's own codes. | 0.576 exit 0, 0.243 exit 1, 0.098 cancelled, 0.030 relay error per run | measured: 2,019 jobs, 9 days |
| R3 | Job queues or fails for lack of capacity. | WAITING note; relay error naming capacity, missing host or unreachable host. | 0.007 per run | measured: 14 capacity and host errors in 2,019 jobs |
| R4 | Long run fails at a seam a seconds-long probe would catch. | Long job with no named probes; its class's last run failed. | failed runs median 6.7 min, p90 58.5; probe median 0.9 min | measured: 1,140 runs; 276 failed |
| R5 | Job refused or run with wrong inputs. | REFUSED result at submit. | 0.007 per run | measured: 15 refused in 2,019 |
| R6 | Relay records disagree with real jobs and hosts. | Job marked running with no live host process; slot count differs from running jobs. | 0.015 per run | measured: 31 slot-bookkeeping errors in 2,019 |
| R7 | Job lands on a host lacking a tool, key or credential. | Relay error naming access denied; exit 127 (command not found). | 0.002 per run | measured: 2 access-denied errors and 2 exit 127 in 2,019 |
| R8 | Two actors use one lab, directory or port at once. | Two running jobs naming one lab or run directory. | ~0.01 per run | assumed; updated by section 3 |
| G1 | Message never read. | Recipient id absent from the live registry; no ack event after delivery time. | A2 rate per message to a resumed session | assumed; updated by section 3 |
| G2 | Recipient falls behind; duplicates. | Unacked addressed events per recipient; cursor offset lag behind file size. | ~0.1 per busy coordinator-hour | assumed; updated by section 3 |
| G3 | Sessions spend turns on messages that do not concern them. | Broadcast warn or urgent events with no matching recipient work. | ~0.2 per broadcast | assumed; updated by section 3 |
| G4 | Events missing, duplicated or late on one machine. | Event ids present on one machine's log and not another's; failed post exits. | 0.019 per stall-detector action | measured: 30 failed bus posts in 1,590 actions, cause not split |
| G5 | Oversized, malformed or unroutable message dropped. | Client error exit; message with no resolvable recipient. | ~0.01 per message | assumed; updated by section 3 |
| H1 | Ready PR never merges. | PR meets queue conditions but is not queued; queue entry ejected; queue empty while a PR is ready. | ~0.05 per PR | assumed; updated by section 3 |
| H2 | PR waits for a verdict, or merges on a verdict for an older head. | No PASS or BLOCK comment naming the current head; verdict names an earlier head. | ~0.1 per PR | assumed; updated by section 3 |
| H3 | Branch behind base or checks will not rerun. | Forge reports branch behind or check run stuck on an old head. | ~0.05 per PR | assumed; updated by section 3 |
| H4 | PR ready but nobody queues it. | Ready PR absent from the queue past the script's 5-minute cadence. | ~0.02 per PR | assumed; updated by section 3 |
| H5 | Call fails 403 for a missing scope. | 403 response on a forge call that works with another token. | ~0.01 per PR | assumed; updated by section 3 |
| H6 | Changes green alone are red together on main. | Main check passed on parent, fails on the merge commit; textual conflict state. | 0.06 per merged PR | measured: 2 reverts in 31 main commits watched |
| H7 | Missing checks read as passed. | Visible check set differs from the expected list for the repo. | ~0.03 per PR | assumed; updated by section 3 |
| H8 | Release ships before its fixes, or a step is skipped. | Release PR queued while a listed fix PR is open; tag without a publish record. | ~0.1 per release | assumed; updated by section 3 |
| H9 | Data cut off at a page boundary, rate-limited, or read before the head updates. | Rate-limit headers near zero; result count equals the page size; head sha differs from the push. | ~0.01 per PR | assumed; updated by section 3 |
| I1 | Job hits a limit, flakes or hangs. | Check conclusion `timed_out` or `failure` that passes on rerun. | 0.06 per main run (outside-cause failures) | measured: 2 of 31 main commits rerun for an outside cause |
| I2 | All checks queue or fail at once. | Many PRs fail or queue together; provider status page. | ~0.01 per run | assumed; updated by section 3 |
| I3 | Gate fails with its own fix printed; work stalls if treated as a decision. | Check log names a regenerate or re-sign command. | ~0.02 per PR | assumed; updated by section 3 |
| I4 | Jobs wait for runners; runs slow down. | Queued time per job; cache-miss lines in logs. | ~0.05 per run | assumed; updated by section 3 |
| I5 | Head left with no or only cancelled results. | Latest run on the head is `cancelled` with no newer run. | ~0.03 per run | assumed; updated by section 3 |
| J1 | Worker does the wrong thing from a misread brief. | Worker output or PR scope does not match the brief's named target. | ~0.1 per handoff | assumed; updated by section 3 |
| J2 | Restart resumes from an old or wrong next step. | Resume note mtime older than the latest transcript or PR activity. | ~0.1 per handoff | assumed; updated by section 3 |
| J3 | State not written down is lost at rotation. | HANDOFF report or compact boundary with no resume note update since. | equal to A3 per session-hour | measured via A3 |
| J4 | Two sessions hold one single-holder role. | Two live sessions naming the same role or session id in the registry. | ~0.02 per role handoff | assumed; updated by section 3 |
| J5 | Done, clean or green reported when it is not. | Report names a head whose checks are not all passed, or a PR still open. | ~0.1 per handoff | assumed; updated by section 3 |
| J6 | Two copies of one fact drift; one is read. | Index entry disagrees with forge, relay or bus state for the same item. | ~0.05 per handoff | assumed; updated by section 3 |
| J7 | Work queues behind one absent party. | Items waiting on the lead past a threshold while the lead is idle or at a limit. | equal to A6 rate for the lead | assumed; updated by section 3 |
| K1 | Alert fires on work that is fine. | Stall cleared with no owner action between post and clear. | ~0.2 per alert | assumed; updated by section 3 |
| K2 | Remedy repeats without effect. | Failed wake; stall still open 20 minutes after the wake. | 0.13 failed wakes per wake; 0.18 urgents per posted stall | measured: 14 of 106 wakes failed; 105 urgents per 592 posts |
| K3 | Retired or wrong session restarted. | Restart of a session id marked retired; two live sessions for one role. | ~0.01 per restart | assumed; updated by section 3 |
| K4 | Detector reads a record that is never written. | Rule input file absent or empty across many runs. | ~0.05 per rule | assumed; updated by section 3 |
| K5 | Pass or clean reported after examining nothing. | Pass result with zero items examined, or a dry-run marker. | ~0.05 per guard run | assumed; updated by section 3 |
| L1 | Sessions stop at a limit with no account to move to; moves drop background work (B1). | Usage-limit record; rotator log of a move or no account with room. | 2.4 limit episodes per day | measured: 33 episodes in 14 days |
| L2 | Run stalls on a step only a person can do. | Auth exit (Gemini 41, Antigravity "authentication required"); login prompt in pane. | ~0.01 per run | assumed; updated by section 3 |
| L3 | Credential expires mid-run. | `authentication_failed` record; Codex `RefreshTokenFailed`; 401 from a server. | 0.005 per active session-hour | measured: 20 sessions with an auth failure in 3,883 h |
| L4 | Role or scope granted wider than needed. | Granted scope exceeds the scope recorded for the actor's role. | ~0.02 per grant | assumed; updated by section 3 |
| L5 | Key, identity or secret absent where work runs. | Access-denied or unsigned-commit errors on one host and not another. | 0.001 per relay run | measured: 2 access-denied in 2,019 jobs |
| M1 | Disk or temp space runs out; unbounded logs. | Free space below threshold; relay error "not enough disk". | 0.001 per relay run | measured: 2 disk errors in 2,019 jobs |
| M2 | Cleanup deletes what the actor did not create. | Deleted paths absent from the actor's creation records. | ~0.01 per cleanup | assumed; updated by section 3 |
| M3 | Builds contend; processes killed for memory. | Load and memory above limits; build wrapper wait time; OOM kill entries. | ~0.02 per heavy build | assumed; updated by section 3 |
| M4 | Processes outlive the session or job that started them. | Process whose parent session or job has ended; lab machine past its expiry. | ~0.05 per session end | assumed; updated by section 3 |

## 3. Evidence: the failure catalog

The [failure catalog](workgraph-failure-modes.md) is the first evidence set.
Each of its 158 rows is mapped below to the behaviours it exercised (two
rows carry merged IDs, F28+F29 and F52+F53, and each counts once): one
primary behaviour, whose occurrence caused the failure, and up to three
secondary ones. Together the rows record 1,012 occurrences. The reconciler as
written handles 9 rows fully, 37 partly and 112 not at all.

### What the evidence updates

The catalog and the runtime records answer two different questions, and the
model keeps them apart:

| Quantity | Question | Evidence | Update |
|---|---|---|---|
| Rate `λ_b` | How often does behaviour `b` occur? | runtime records with an exposure: transcripts (compactions, usage-limit records, refusals per active session-hour), relay records (outcomes per run), forge and CI history (per pull request, per run) | gamma(`α`, `β`) → gamma(`α + k`, `β + T`) for `k` occurrences in exposure `T` |
| Cause mix | Given that a node's owner has stopped working, which behaviour stopped it? | the catalog's occurrence counts, by primary behaviour | Dirichlet: weight `1 + times seen` per behaviour, plus every new observation |

The catalog has no exposure (it counts failures that reached someone, over a
period with no session-hour total), so it does not set rates. It does set
the cause mix. Grouped by the owner states of section 4, the primary
behaviours give these prior weights:

| Owner state | Behaviours | Rows | Times seen | Prior share of non-working owners |
|---|---|---|---|---|
| usage-limited | A6, L1 | 4 | 68 | 22% |
| superseded | A2, J4 | 5 | 64 | 21% |
| exited | A1, E1, E4 | 4 | 54 | 18% |
| off-brief | A13, B3, J5 | 9 | 48 | 16% |
| held by a dialog | A5, A12 | 2 | 27 | 9% |
| context lost | A3, J3 | 2 | 21 | 7% |
| idle, turn ended | A4, B2 | 5 | 18 | 6% |
| refused | A8 | 0 | 0 | 0.3% |

Shares are `(1 + times seen) / 308` over the eight states. The measured rates
of section 2 then say how likely it is that the owner stopped at all in a
given silence.

### By behaviour

Rows (primary) counts rows whose primary behaviour this is; Rows (any) counts
rows where it is primary or secondary. Times seen sums the rows' occurrence
counts. Late-only rows occurred only in the catalog's last two weeks.

| Behaviour | Rows (primary) | Times seen (primary) | Rows (any) | Times seen (any) | Late-only rows | Covered no / partly / yes |
|---|---|---|---|---|---|---|
| R4 | 1 | 105 | 1 | 105 | 0 | 0 / 1 / 0 |
| A6 | 1 | 59 | 5 | 79 | 0 | 0 / 1 / 0 |
| A2 | 2 | 49 | 6 | 79 | 2 | 2 / 0 / 0 |
| A1 | 3 | 43 | 10 | 108 | 1 | 2 / 1 / 0 |
| R7 | 1 | 38 | 3 | 43 | 1 | 1 / 0 / 0 |
| K2 | 2 | 35 | 4 | 40 | 2 | 1 / 1 / 0 |
| R3 | 4 | 33 | 9 | 79 | 3 | 3 / 1 / 0 |
| I2 | 2 | 32 | 3 | 34 | 0 | 2 / 0 / 0 |
| K1 | 5 | 31 | 9 | 67 | 5 | 4 / 0 / 1 |
| H6 | 5 | 31 | 7 | 34 | 1 | 5 / 0 / 0 |
| R8 | 5 | 28 | 5 | 28 | 2 | 5 / 0 / 0 |
| A5 | 2 | 27 | 4 | 39 | 0 | 2 / 0 / 0 |
| H3 | 3 | 25 | 12 | 71 | 1 | 2 / 1 / 0 |
| J5 | 4 | 25 | 9 | 41 | 2 | 0 / 2 / 2 |
| L5 | 5 | 24 | 6 | 25 | 2 | 5 / 0 / 0 |
| I5 | 2 | 22 | 2 | 22 | 1 | 1 / 1 / 0 |
| A3 | 2 | 21 | 3 | 22 | 1 | 2 / 0 / 0 |
| A13 | 4 | 20 | 12 | 154 | 2 | 2 / 1 / 1 |
| H5 | 1 | 20 | 4 | 33 | 0 | 1 / 0 / 0 |
| A4 | 5 | 18 | 11 | 106 | 3 | 1 / 3 / 1 |
| J6 | 8 | 17 | 10 | 22 | 5 | 6 / 0 / 2 |
| K5 | 4 | 16 | 5 | 18 | 1 | 4 / 0 / 0 |
| H7 | 4 | 16 | 5 | 17 | 1 | 3 / 1 / 0 |
| J1 | 5 | 15 | 15 | 53 | 3 | 4 / 1 / 0 |
| J4 | 3 | 15 | 8 | 37 | 2 | 2 / 1 / 0 |
| I1 | 4 | 15 | 7 | 36 | 2 | 2 / 2 / 0 |
| K4 | 4 | 15 | 7 | 22 | 2 | 1 / 2 / 1 |
| H2 | 4 | 15 | 6 | 19 | 3 | 2 / 2 / 0 |
| E2 | 2 | 13 | 7 | 70 | 1 | 2 / 0 / 0 |
| G1 | 3 | 13 | 8 | 47 | 1 | 2 / 1 / 0 |
| L2 | 2 | 13 | 4 | 29 | 1 | 1 / 1 / 0 |
| J7 | 3 | 12 | 3 | 12 | 2 | 0 / 3 / 0 |
| J2 | 1 | 11 | 4 | 41 | 1 | 1 / 0 / 0 |
| E4 | 1 | 11 | 1 | 11 | 0 | 0 / 1 / 0 |
| M1 | 1 | 11 | 1 | 11 | 0 | 1 / 0 / 0 |
| L1 | 3 | 9 | 7 | 80 | 3 | 3 / 0 / 0 |
| G4 | 3 | 9 | 4 | 11 | 3 | 3 / 0 / 0 |
| H9 | 3 | 9 | 4 | 11 | 1 | 2 / 1 / 0 |
| R6 | 3 | 9 | 4 | 11 | 3 | 2 / 1 / 0 |
| G5 | 4 | 8 | 4 | 8 | 4 | 4 / 0 / 0 |
| G2 | 1 | 7 | 2 | 25 | 1 | 0 / 1 / 0 |
| H1 | 2 | 6 | 7 | 49 | 1 | 1 / 1 / 0 |
| C3 | 2 | 6 | 4 | 8 | 1 | 1 / 1 / 0 |
| M4 | 1 | 5 | 3 | 18 | 0 | 1 / 0 / 0 |
| I4 | 3 | 5 | 4 | 9 | 3 | 3 / 0 / 0 |
| E5 | 3 | 4 | 4 | 15 | 3 | 3 / 0 / 0 |
| R2 | 2 | 4 | 3 | 10 | 1 | 0 / 2 / 0 |
| L3 | 1 | 4 | 2 | 7 | 0 | 1 / 0 / 0 |
| H8 | 3 | 4 | 3 | 4 | 2 | 3 / 0 / 0 |
| M3 | 1 | 4 | 1 | 4 | 0 | 1 / 0 / 0 |
| M2 | 1 | 3 | 4 | 26 | 0 | 1 / 0 / 0 |
| A11 | 2 | 3 | 3 | 9 | 2 | 2 / 0 / 0 |
| B3 | 1 | 3 | 4 | 8 | 1 | 0 / 1 / 0 |
| K3 | 2 | 3 | 3 | 4 | 1 | 2 / 0 / 0 |
| B1 | 1 | 2 | 3 | 25 | 0 | 1 / 0 / 0 |
| G3 | 1 | 2 | 4 | 15 | 1 | 1 / 0 / 0 |
| L4 | 2 | 2 | 5 | 7 | 1 | 1 / 0 / 1 |
| A16 | 1 | 2 | 1 | 2 | 0 | 1 / 0 / 0 |
| R1 | 1 | 2 | 1 | 2 | 1 | 0 / 1 / 0 |
| A15 | 1 | 1 | 4 | 8 | 1 | 1 / 0 / 0 |
| E3 | 1 | 1 | 2 | 4 | 1 | 1 / 0 / 0 |
| I3 | 1 | 1 | 1 | 1 | 0 | 1 / 0 / 0 |
| J3 | 0 | 0 | 5 | 91 | 0 | 0 / 0 / 0 |
| E1 | 0 | 0 | 3 | 64 | 0 | 0 / 0 / 0 |
| A12 | 0 | 0 | 2 | 27 | 0 | 0 / 0 / 0 |
| B2 | 0 | 0 | 3 | 23 | 0 | 0 / 0 / 0 |
| H4 | 0 | 0 | 2 | 15 | 0 | 0 / 0 / 0 |
| A10 | 0 | 0 | 1 | 7 | 0 | 0 / 0 / 0 |
| A9 | 0 | 0 | 2 | 6 | 0 | 0 / 0 / 0 |
| D2 | 0 | 0 | 1 | 5 | 0 | 0 / 0 / 0 |
| R5 | 0 | 0 | 1 | 5 | 0 | 0 / 0 / 0 |
| A14 | 0 | 0 | 1 | 3 | 0 | 0 / 0 / 0 |
| A7 | 0 | 0 | 0 | 0 | 0 | 0 / 0 / 0 |
| A8 | 0 | 0 | 0 | 0 | 0 | 0 / 0 / 0 |
| C1 | 0 | 0 | 0 | 0 | 0 | 0 / 0 / 0 |
| C2 | 0 | 0 | 0 | 0 | 0 | 0 / 0 / 0 |
| D1 | 0 | 0 | 0 | 0 | 0 | 0 / 0 / 0 |
| D3 | 0 | 0 | 0 | 0 | 0 | 0 / 0 / 0 |
| D4 | 0 | 0 | 0 | 0 | 0 | 0 / 0 / 0 |

### By signal class

The signal that detects each row, by the kind of artifact it reads. Every
class except the last is readable by a program; four rows are seen only by a
person today and need a new artifact before the reconciler can see them.

| Signal class | Rows | Times seen |
|---|---|---|
| file | 37 | 214 |
| forge | 31 | 159 |
| bus | 30 | 118 |
| ci | 18 | 93 |
| relay | 15 | 203 |
| process | 14 | 99 |
| screen | 9 | 109 |
| human | 4 | 17 |

## 4. How the priors enter the work graph

The duration model in [workgraph.md](workgraph.md) answers one question about a
silent node: how unlikely is this silence if the work is healthy and slow. The
behaviours above give the other answers silence can have: the owner exited, its
turn ended and nothing woke it, it is held by a dialog, it hit a usage limit, its
message went to a dead address. Each behaviour becomes a hidden owner state with
a prior rate, a set of signals that reveal it, and the action it calls for. The
reconciler picks the action from the most probable state, not from the age of
the silence alone.

**Status:** the catalog on this page is written, and its hazards are loaded as
rate priors (gamma distributions weighted by verification age and version) in
`crates/workgraph` ([workgraph.md](workgraph.md), "Rate priors"). The owner
states, observation model, decisions and observation log below are designed,
not built.

### Owner states

For each ready node the reconciler keeps a probability over these states of its
owner:

| State | Behaviours (IDs above) | Action when most probable |
|---|---|---|
| working | none | wait; the duration model's `p` governs |
| exited | A1, E1, E4 | restart the owner by its known command, replay pending messages (never type into the shell) |
| idle, turn ended | A4, B2 | wake with the pending event named |
| held by a dialog | A5, A12 | raise to a person; never type into the dialog |
| usage-limited | A6, L1 | no wake before the stated reset; move the lane to another account if the node is critical; after the reset, a limit notice still on screen makes the state *exited* (restart) |
| context lost | A3, J3 | restart from the resume note; check the note's age against the last artifact |
| superseded | A2, J4 | rebind the node to the role's live session; re-deliver pending items |
| refused | A8 | raise with the refusal text; do not re-send the same prompt |
| off-brief | A13, B3, J5 | raise to the coordinator with the artifact that disagrees with the report |

### Prior rates

Each behaviour `b` has a rate `λ_b`: occurrences per active session-hour for
session behaviours, per run for relay and CI behaviours, per pull request for
forge behaviours. The prior on `λ_b` is a gamma distribution read from the
Prior column of section 2, worth the exposure it was measured over. Observed
counts update it in closed form: after `k` occurrences in exposure `T`, the
posterior is gamma(`α_b + k`, `β_b + T`). The split among non-working states
starts from the cause mix of section 3 and is updated by each new
observation.

### Observation model

Each signal `s` (the signals column above) has a likelihood under each state,
`P(s | state)`. A pane whose foreground command is a shell has likelihood near
1 under *exited* and near 0 under *working*; a transcript whose last record is
a usage-limit notice has likelihood near 1 under *usage-limited*. Signals are
read on every reconcile pass and combined as independent given the state:

```
P(state | signals) ∝ P(state) · Π_s P(s | state)
P(stopped)         = 1 − exp(−Λ · quiet),  Λ = Σ_b λ_b over session behaviours
P(state)           = P(stopped) · share(state)   for each non-working state
P(working)         = 1 − P(stopped)
```

`share(state)` is the cause mix; `quiet` is the time since the owner's last
artifact.

The duration model enters as the *working* state's likelihood of the silence:
`p = survival(elapsed) / survival(elapsed − quiet)` from workgraph.md. A long
silence with no other signal therefore moves probability from *working* to the
states whose rates are highest, which is what the fixed wake, reassign and
raise thresholds approximate today.

### Decisions

| Decision | Taken when |
|---|---|
| wait | *working* is most probable, or *usage-limited* with a reset in the future |
| wake | *idle, turn ended* is most probable and the pane runs the agent at its prompt |
| restart | *exited* or *context lost* is most probable |
| rebind | *superseded* is most probable |
| re-dispatch or open a second lane | the node is on the critical path with `p_critical` above `lanes.second_at` and the owner's non-working probability stays above `lanes.redispatch_at` for two passes |
| raise | *held by a dialog*, *refused* or *off-brief* is most probable, or a remedy was applied twice without the predicted transition (K2) |

Every action states the transition it expects (a new transcript record, an exit
file, a pull request event) and the next pass checks it. An action whose
transition does not arrive counts as an observation against the state that
chose it.

### Feedback: new observations

Each miss and each detector firing becomes one line in the program's
observation log (`work-graph-observations.v1`, JSON lines):

| Field | Meaning |
|---|---|
| `at` | UTC time |
| `node`, `owner` | the node and the owner it concerned |
| `behaviours` | catalog IDs the event exercised |
| `signals` | the signals that were present |
| `state_believed`, `action` | what the reconciler believed and did, if it acted |
| `outcome` | `took` (the predicted transition arrived), `no_effect`, `wrong_state`, or `missed` (a person found it first) |
| `source` | `reconciler` or `person` |

The reconciler writes a line for every action it takes and its outcome. A
person or coordinator writes a line with `source: person` for each failure the
reconciler did not catch; `foremain dag observe` is the designed command for
this. Each pass recomputes the rate posteriors from the log, and the
likelihood table from outcomes (`wrong_state` lines lower the likelihood of the
signals that misled it). A new failure mode with no behaviour ID gets a new
catalog row first, so the log never holds an ID the catalog does not define.

### Tests

For a sample of catalog rows, a scenario builds the artifacts the row's signal
names, runs one reconcile pass, and checks the state and the action:

| Row | Artifacts in the scenario | Expected |
|---|---|---|
| F1 | owner pane's foreground command is a shell | state exited; restart, no typed text |
| F4 | wait predicate met, owner idle at its prompt for 40 min | state idle; wake naming the event |
| F18 | owner session id dead, a session of the same role started later | state superseded; rebind |
| F21 | three restarts of one owner in 30 min with no new artifact | raise with the last screen text |
| F22 | wake applied twice, no transition | raise (K2) |
| F25 | transcript ends in a usage-limit record with a reset time; the notice is still on screen after the reset | before the reset: wait, no wake; after it: restart |

## 5. Keeping the catalog true

Runtime behaviour changes often, and not always with a release note: a CLI
update can move a file, a provider can change a limit or a retry policy on
the server side. The catalog is therefore kept as tested data: every entry
names the version it was seen on and when it was last checked, testable
entries have a canary that checks them, and the model trusts an entry less as
its last check ages or its component changes.

**Status:** designed, not built. Sections 1 and 2 carry the version and
verification fields by hand; the data file, canaries and watchers below are
the next change.

### Entry fields

Each behaviour entry in the catalog data (`runtime-priors.v1`, one file in the
repository, rendered into sections 1 and 2 of this page) carries:

| Field | Meaning |
|---|---|
| `id` | the behaviour ID, e.g. `A3` |
| `component` | what exhibits it: `claude-code`, `codex-cli`, `gemini-cli`, `mcp-spec`, `tmux`, `relay`, `bus`, `forge`, `ci` |
| `observed_on` | the version it was seen on: CLI version, SDK version, model id, specification revision, or the commit of our own component |
| `verified_at` | UTC date of the last check that confirmed it |
| `verified_by` | `doc` (read from the source), `measured` (counted from records), `canary` (a canary passed), or `inferred` |
| `claim` | the behaviour, one sentence |
| `canary` | the canary's name, or none when the behaviour cannot be exercised cheaply |
| `state` | `current`, `stale` (past its re-check interval), or `drifted` (a canary failed, or an observation contradicted it) |

### Canaries

A canary is a small scripted check that exercises one behaviour and asserts
what the entry says. Each runs in seconds and spends at most a few short model
turns on the cheapest model.

| Kind | Exercises | Example |
|---|---|---|
| active | the component itself, in a throwaway directory or pane | start the agent CLI in a pane, exit it, and assert the pane's foreground command returns to the shell (A1) |
| passive | the component's own recent records | find the newest usage-limit record in the transcripts and assert it still carries an error type and a reset time the reconciler can parse (A6) |
| self | our own layer's contract | submit a long job with no probe declaration to the relay and assert it is held with a reason (R4) |

The first canaries cover the five behaviours with the most occurrences in the
failure catalog (section 3, by primary behaviour):

| Behaviour | Canary | Asserts |
|---|---|---|
| R4 long run without probes | self | a long job without a probe declaration is held, and the hold names the missing probes; a long node without a probe fails graph validation |
| A6 usage-limit stop | passive | the newest usage-limit record carries a machine-readable reset time; the screen text the stall detector matches still matches |
| A2 session id change | active | a resumed session keeps its id and its transcript file; a handoff session gets a new id and records the link to the old one |
| A1 session exit | active | after the agent exits, the pane's foreground command is the shell and the transcript gains no record |
| R7 placement capability mismatch | self | each relay host pool's declared tools and credentials are present on a host of that pool |

A canary runs on a schedule (daily by default) and immediately when its
component's version changes. A failing canary marks its entry `drifted` and
opens a work item that names the entry, the assertion and the observed value;
it never changes the entry by itself. An entry is `stale` when its
`verified_at` is older than the component's re-check interval (default 14
days for vendor components, 30 days for our own).

### Version watchers

A watcher records each component's version on every reconcile pass: the
installed CLI version (`--version`), the model id in response records, the
MCP server's version from its initialize result or server card, the
specification revision a server negotiates, and the commit of our own
scripts. A change re-runs that component's canaries at once. A canary that
flips with no version change is recorded as an unannounced change, with the
before and after values.

### Trust in the model

An entry's prior weight decays with the time since it was verified and drops
on a version change:

```
w(entry) = w0 · 2^(−age / half_life) · (v_same ? 1 : version_drop)
```

with `half_life` 30 days and `version_drop` 0.25 by default. A gamma prior
`gamma(α, β)` is scaled to `gamma(w·α, w·β)`: the same mean, less weight, so
new observations move it faster. A `drifted` entry has weight zero until a
canary passes again.

Observations that contradict an entry (a signal the entry says cannot occur
in a state, or an action whose predicted transition never arrives) raise a
drift hazard on it. While an entry's drift hazard is above
`drift.distrust_at`, decisions that depend on it are taken one rung more
cautiously: a restart becomes a raise, a wait becomes a wake check.

### The failure catalog feeds the same loop

A new miss is recorded in the observation log (section 4). If no catalog
entry predicted it, it becomes a new entry with a canary where one is
possible; if an entry predicted otherwise, that entry is marked `drifted`.

## Appendix: catalog rows and their behaviours

One line per row of the [failure catalog](workgraph-failure-modes.md), in its
order. Signal is the class of artifact that detects it; Covered is the
catalog's own column.

| Row | Primary | Secondary | Signal | Times seen | When | Covered |
|---|---|---|---|---|---|---|
| F1 | A1 | E1, E2, J3 | process | 28 | both | no |
| F2 | A1 | K4 | process | 1 | late | no |
| F4 | A4 | B2, K2 | file | 4 | both | partly |
| F13 | A3 | G2, B1, A2 | bus | 18 | both | no |
| F18 | A2 | G1, J3 | process | 25 | late | no |
| F19 | B1 | A1 | file | 2 | both | no |
| F20 | K3 | J4 | process | 2 | late | no |
| F21 | K2 | A1, K3 | process | 1 | late | no |
| F22 | K2 | A1, E1 | file | 34 | late | partly |
| F23 | K3 | E2, A5 | file | 1 | both | no |
| F24 | A5 | A12, L2 | screen | 6 | both | no |
| F25 | A6 | L1, A4 | screen | 59 | both | partly |
| F26 | A3 | A9 | file | 3 | late | no |
| F27 | A2 | J2, J3 | file | 24 | late | no |
| F28+F29 | E4 | A1, J3, M4 | process | 11 | both | partly |
| F30 | E3 | B3 | human | 1 | late | no |
| F31 | A11 | G1 | bus | 1 | late | no |
| F32 | A4 | A11, E2 | bus | 6 | late | partly |
| F33 | G1 | A2 | bus | 6 | both | no |
| F34 | G1 | A4 | bus | 4 | both | partly |
| F35 | E2 | A5 | screen | 11 | both | no |
| F36 | E2 | K1, J5 | bus | 2 | late | no |
| F37 | G4 | D2 | bus | 5 | late | no |
| F38 | G4 |  | bus | 2 | late | no |
| F39 | G4 |  | bus | 2 | late | no |
| F40 | G5 | B2 | bus | 2 | late | no |
| F41 | G5 | A3 | bus | 1 | late | no |
| F42 | G5 | G1 | bus | 2 | late | no |
| F43 | G1 | E3 | bus | 3 | late | no |
| F44 | K4 | A13 | bus | 3 | late | partly |
| F45 | J6 | J2 | bus | 3 | late | no |
| F46 | G2 | G3 | bus | 7 | late | partly |
| F47 | G3 |  | bus | 2 | late | no |
| F48 | G5 | G1 | bus | 3 | late | no |
| F49 | J6 | A15 | bus | 1 | early | no |
| F3 | A5 | E2, A12 | screen | 21 | both | no |
| F5 | E5 | J1, A4 | screen | 1 | late | no |
| F50 | L2 | L1 | screen | 4 | late | no |
| F51 | J2 | M2, E5 | file | 11 | late | no |
| F52+F53 | E5 | E1 | screen | 2 | late | no |
| F54 | J4 | L1, A2 | process | 1 | late | no |
| F55 | A15 |  | file | 1 | late | no |
| F7 | H1 | H5, K4 | forge | 4 | both | no |
| F8 | H2 | J4, G1 | forge | 3 | late | no |
| F16 | H8 | J5 | forge | 1 | late | no |
| F56 | H8 | A13, H6 | forge | 1 | late | no |
| F57 | K1 | H1 | forge | 1 | late | no |
| F58 | H2 | H3 | forge | 8 | both | partly |
| F59 | H7 | H4 | forge | 9 | both | partly |
| F60 | J6 | H1 | bus | 3 | late | no |
| F61 | A4 | H3 | forge | 2 | late | no |
| F62 | H3 | H2, J3 | forge | 3 | both | partly |
| F63 | H1 | J6 | file | 2 | late | partly |
| F64 | H6 | H3 | forge | 3 | late | no |
| F65 | H3 | A13 | forge | 5 | both | no |
| F66 | H6 |  | forge | 15 | both | no |
| F67 | H6 | I1 | ci | 5 | both | no |
| F68 | C3 | H1 | file | 4 | early | no |
| F69 | H9 |  | forge | 2 | early | no |
| F70 | J6 | C3 | file | 1 | early | no |
| F71 | K5 |  | ci | 3 | both | no |
| F72 | H8 | H6 | file | 2 | early | no |
| F73 | A13 | J5 | forge | 10 | both | no |
| F74 | J7 | H2 | forge | 1 | late | partly |
| F75 | J7 | H4, A6 | forge | 6 | late | partly |
| F76 | H3 | B2 | file | 17 | late | no |
| F77 | H2 | J1 | forge | 3 | late | no |
| F17 | H7 | K1, I1 | ci | 1 | late | no |
| F78 | I5 | H1 | ci | 18 | late | partly |
| F79 | I5 |  | ci | 4 | early | no |
| F80 | H7 | I2 | ci | 2 | both | no |
| F81 | I2 | I1 | ci | 15 | both | no |
| F82 | I2 | H1, H3 | ci | 17 | both | no |
| F83 | I1 | H9 | ci | 2 | late | partly |
| F84 | I1 |  | ci | 5 | late | partly |
| F85 | I1 |  | ci | 6 | both | no |
| F86 | H6 | J1 | ci | 3 | both | no |
| F87 | H7 | I4 | ci | 4 | both | no |
| F88 | I1 |  | ci | 2 | early | no |
| F89 | J6 | H7 | forge | 1 | late | no |
| F90 | H9 | H3 | forge | 1 | late | no |
| F91 | K5 | K4 | file | 2 | early | no |
| F92 | I4 | H3 | ci | 2 | late | no |
| F93 | I4 | R3 | ci | 2 | late | no |
| F94 | I4 | J5 | ci | 1 | late | no |
| F95 | I3 | H3 | ci | 1 | early | no |
| F6 | A13 | J1 | relay | 2 | late | no |
| F10 | R6 | C3, K2 | relay | 1 | late | partly |
| F12 | R3 | K1 | relay | 24 | late | no |
| F96 | R4 | A13 | relay | 105 | both | partly |
| F97 | R3 | J1 | relay | 4 | late | partly |
| F98 | R1 |  | relay | 2 | late | partly |
| F99 | R2 | M4 | relay | 2 | late | partly |
| F100 | R6 | R2 | relay | 6 | late | no |
| F101 | R6 |  | relay | 2 | late | no |
| F102 | R7 | R3 | relay | 38 | late | no |
| F103 | R8 |  | relay | 5 | late | no |
| F104 | R3 |  | relay | 4 | late | no |
| F105 | C3 | R3, R6 | relay | 2 | late | partly |
| F106 | M1 |  | file | 11 | both | no |
| F107 | M3 |  | process | 4 | both | no |
| F108 | H9 | H5, A6 | forge | 6 | both | partly |
| F109 | L1 | A6, R3 | file | 3 | late | no |
| F110 | L1 | R3 | file | 1 | late | no |
| F111 | A4 | A14, A9 | file | 3 | late | yes |
| F112 | R3 |  | file | 1 | early | no |
| F113 | M4 | B1 | process | 5 | both | no |
| F114 | R8 | R5 | file | 5 | both | no |
| F14 | J5 |  | file | 6 | both | yes |
| F115 | J5 | A13 | forge | 10 | both | partly |
| F116 | J4 | J1 | forge | 11 | both | partly |
| F117 | A1 | A4, J4 | file | 14 | both | partly |
| F118 | A4 | J1 | process | 3 | early | partly |
| F119 | J5 | H3 | file | 5 | late | partly |
| F120 | R8 | H3 | file | 7 | both | no |
| F121 | R8 | M2 | file | 9 | both | no |
| F122 | M2 | B3, A15 | forge | 3 | early | no |
| F123 | K4 |  | bus | 2 | early | yes |
| F124 | H6 |  | forge | 5 | both | no |
| F125 | J5 |  | forge | 4 | late | yes |
| F126 | J6 | A4 | file | 2 | late | yes |
| F127 | A13 | J1 | human | 5 | both | partly |
| F128 | J7 | A6, A1 | process | 5 | both | partly |
| F129 | A16 |  | file | 2 | early | no |
| F130 | J1 | J2 | human | 3 | late | no |
| F131 | J6 |  | file | 3 | late | yes |
| F132 | R8 | J4 | relay | 2 | late | no |
| F133 | R2 | K5 | file | 2 | both | partly |
| F134 | L4 | J4 | bus | 1 | late | yes |
| F135 | J6 | M2, A15 | forge | 3 | early | no |
| F9 | J1 | J6 | bus | 3 | both | partly |
| F136 | J4 | J1, G3 | bus | 3 | late | no |
| F137 | J1 | A13 | bus | 5 | both | no |
| F138 | J1 | H5 | bus | 3 | late | no |
| F139 | B3 | L4, A13 | file | 3 | late | partly |
| F140 | J1 |  | bus | 1 | late | no |
| F141 | A13 | J1 | file | 3 | late | yes |
| F11 | K1 | G3 | bus | 3 | late | no |
| F15 | K1 | E2 | screen | 1 | late | no |
| F142 | K1 |  | bus | 19 | late | yes |
| F143 | K4 | A1, A4 | human | 8 | both | partly |
| F144 | K4 | G4 | bus | 2 | late | no |
| F145 | K5 | K1 | file | 9 | early | no |
| F146 | K1 | A10, L1 | process | 7 | late | no |
| F147 | K5 | J5 | file | 2 | late | no |
| F148 | A11 | A13 | file | 2 | late | no |
| F149 | H5 |  | forge | 20 | both | no |
| F150 | H2 | L4 | forge | 1 | late | partly |
| F151 | L5 | L2 | forge | 10 | both | no |
| F152 | L5 | R7 | file | 1 | late | no |
| F153 | L2 |  | file | 9 | both | partly |
| F154 | L3 | A1 | screen | 4 | both | no |
| F155 | L1 | A2 | process | 5 | late | no |
| F156 | L5 | R7 | relay | 4 | late | no |
| F157 | L5 |  | forge | 6 | both | no |
| F158 | L5 | L3 | file | 3 | early | no |
| F159 | E5 | L4, L5 | process | 1 | late | no |
| F160 | L4 | B3 | forge | 1 | early | no |
