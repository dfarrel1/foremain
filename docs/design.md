# foremAIn: design

**Status:** designed, not built. Every foremAIn component below is designed. The tools it replaces are built and in daily use; they keep running until each port phase passes its parity gate (section 17).

**Repository:** `github.com/dfarrel1/foremain`, private until launch.

**Name:** written **foremAIn** (a foreman, with AI and the `main` branch inside the word); the package, crate and command are `foremain`, because registries ignore case.

## 1. Summary

foremAIn is a toolkit for running coding agents on serious engineering work with a person in charge of it. It works with any coding agent, not one vendor's: Claude Code, OpenAI Codex CLI, Gemini CLI, Cursor, OpenCode, pi, Hermes, Aider, and a person typing in a terminal. A harness-neutral core does the work; a thin adapter per agent wires the core into that agent's hooks, session store and instruction files.

It ships as one Rust binary (`foremain`), an optional bus daemon (`abusd`), one set of skills, per-harness adapters, an optional Claude Code side panel (lens), and practice pages that explain the method behind the tools.

| Part | What it does | Harness-neutral |
|---|---|---|
| **Guards** | Refuse destructive git operations and edits to the shared main checkout, and say exactly how to proceed. Run in the agent's pre-tool hook where it has one, and as git hooks and a `git` shim that protect every agent and every person | Yes |
| **Verification** | The repo's check must pass before an agent may call its turn done | Yes, delivered per harness |
| **Tracks** | One small record per piece of work, committed in the repo; `release` refuses until the branch is merged | Yes |
| **Worktree isolation** | One worktree per track; the main checkout stays on trunk | Yes |
| **Close-out and cold start** | A checked cleanliness verdict at the end of a session, and a marker that restarts unfinished work in the next one | Yes |
| **Agent bus** | Sessions of any agent, on one or many computers, post and read short messages; signed and encrypted between computers | Yes |
| **Session view** | `foremain top` shows every session of every agent on every computer, the ones waiting for a person first | Yes |
| **Keep/discard loop** | A bounded improvement loop: a person-written program file, one editable surface, one metric, automatic revert; any agent can be the runner | Yes |
| **Lens** (optional) | A Claude Code side panel that narrates what an agent is doing; other agents get the same data in `foremain top`, `foremain asks` and `foremain map` | Claude Code front end over neutral data |
| **Phone** (optional) | `foremain serve`: an installable phone web app (PWA) on the person's private network, over trusted HTTPS, showing every session on every computer, the needs-you queue with one-tap answers, the bus, and loop start/stop; nothing destructive | Yes |
| **Teams** | Several people, each with their own computers and agents, coordinate through the same tracks, worktrees and bus: claims visible to the whole team, asks routed to the right person, a team view; small teams need no extra infrastructure (section 20) | Yes |
| **Git plane and forges** | Git as the second coordination plane: PRs and reviews, required checks, signed commits and DCO, merge queues, ownership files, issues, contributor trust gates, public-core/private-overlay repos, fork contributions. GitHub and Forgejo/Gitea first-class; plain git over SSH as the floor (section 21) | Yes |
| **Pull-based operations** | Every machine pulls its desired state (team membership, bus trust, adapters, skills, policies, scan rules) from a git repo, verifies signed commits, and converges; drift is reported; no central push (section 22) | Yes |
| **Practices** | Short pages on the method: inchworm, cheap loop first, one revertible module per PR, merge train, close-out | Yes |

Everything that spends money, starts sessions, opens network connections or deletes data is off until a person turns it on (section 13).

## 2. Intent

The owner's words, which this design has to satisfy:

> "do a review and refactor over all of my claude code and agentic ai stuff. I want to share it with my team so that they can benefit from teh same practices including the skills and message bus and overwatch ... make sure that it all makes sense , is well built, follow the net positive do no harm approach, and is ready to share with outside folks with out weird gnarly stuff that is particular to me"

> "bundle everythign together into one of my own [...] repos, a new one and try to make it go viral with gh stars. I think the angle that we have is that we are doning hardcore platform engineering and high quality work and huuman engaged across all of it. and it is different from a lot of stuff out there that is just putting vibe coding on steroids"

> "remmeber that this is not just for claude alone"

> "to really build somethign that is well engineered and trustable we need to move to more rigourous languages like rust and go with wasm and such" ... "yeah use rust then" ... "feel free to use other languages when it is clearly appropriaet, not by happenstance and laziness and historicity"

> "'clearly requires it' or is clearly appropriaete toa degree to warrant changing off the default stance that is not the same thing as saying required"

> "we should also include the inch work doctrine and machinery in our claude and ai agent tool kit release along with other things like that"

> "allow me to keep track of and manage things from my personal phone instead of computer is a main thing that we never completed before."

> "making sure that it works across the other ai agent control surfaces like pi and hermes and such, we started that work but might not have completed it"

> "let's put a bit of throught into how seurity and opsec and credentials are protected across all of these interactiosn. I'm not sur ehta twe ned to include tha tin this repo, but perhaps include the philosphy and the interaction space for the control mechanisms to hook up, yes?"

> "I want to also enable to coordination of agents over a team of account holding humasns using many different machines across that team of humans and many different agnets across those humans and machines and it should extend within th eexisting design patterns of worktrees, message busses from files, zenoh pub/subs. and if it is becoming too complex to add it on then maybe we need to adjust the engineering design, and perhaps we might need to eeven run a [...] for cross agent development coordination, not forcing it but it might be relevant."

> "yes and git coordination and git ops and such things as we already do within the [...] team and across the open community as an example of the other coordination planes to consider, but also allow for private git to be in play"

> "for formain, let's start from pullbased operations being incoproated in as a first class functionality from the get go incoproating things like forgejo ... not limiting ourselves to that, but not turnign it into an afterthorugh"

| Requirement | Where |
|---|---|
| Skills, message bus and Overwatch shared with a team | Sections 3, 6, 8 |
| Not just for Claude: any coding agent, and people | Sections 4 (adapters), 5 (support matrix), 10 (built-ins per harness) |
| Makes sense: one tool per job, clear on/off | Sections 8, 10, 13 |
| Well built | Sections 6, 7, 18 |
| Net positive, do no harm | Section 13, with every "must" review finding mapped |
| Nothing particular to one person | Sections 12 (neutral defaults), 13.4 |
| One new repo, launch-ready, human-engaged angle | Sections 16, 18, 19 |
| Rust by default; another language only when clearly appropriate | Section 6 |
| Inchworm doctrine and machinery included | Sections 15.3 (keep/discard loop), 16 (practice pages) |
| Keep track of and manage things from a personal phone | Section 11 |
| Works across pi, Hermes and the other agents, completed before launch | Sections 4.3, 5, 5.1, 17 |
| Security, opsec and credentials: the philosophy and the places a person's own controls plug in, no credential store in this repo | Section 14 |
| Coordinate agents across a team of people, machines and agents, within the existing worktree, file-bus and Zenoh patterns; adjust the design where adding on gets too complex; a managed fabric only if it is relevant | Sections 20, 14.5 |
| Git coordination and git ops as a coordination plane, for one person, a team and the open community; private git in play | Sections 21, 5.2, 14.6 |
| Pull-based operations first-class from the start; Forgejo first-class, not the only forge | Sections 22, 21.3, 17 (P0, F0) |

## 3. Components

foremAIn replaces five separately grown tool sets with one workspace.

| Component | Form | Installed by | On by default |
|---|---|---|---|
| `foremain` | Rust binary on `PATH` | `install.sh`, `cargo install`, or a release archive | Yes (does nothing until called) |
| Skills | One source tree in the Agent Skills `SKILL.md` format | Each adapter delivers them its harness's way (section 4.3) | n/a |
| Adapters | Per-harness wiring, written by `foremain adapter install <harness>` | `foremain adapter install claude-code`, `codex`, `git`, ... | None until installed; guards and context handlers on once installed |
| Claude Code plugin | Skills, `agents/reviewer.md`, `hooks/hooks.json`, as a marketplace plugin | `/plugin marketplace add dfarrel1/foremain`, then `/plugin install foremain@foremain` | As adapters |
| `abusd` | Rust daemon, the only networked component | Same archive; `foremain bus service install` | No |
| `foremain serve` | Phone page served by the `foremain` binary on one computer | Same binary; `foremain serve pair` | No |
| `foremain-lens` | Claude Code mod: thin TypeScript entry plus `foremain.wasm` | `/plugin install foremain-lens@foremain` | No; once installed it starts in `watch` mode with no model calls |
| Practices | Markdown pages in `practices/`, published on the site | Read | n/a |
| Templates | Team instruction-file starter, settings examples, CI workflow | `foremain adopt` copies what is asked for | n/a |

The tools being absorbed, and where each goes:

| Today | Language today | Becomes |
|---|---|---|
| `work` (track records and the per-clone session bus) | Go | `foremain track`, `foremain bus` |
| `abus` (cross-machine bus CLI, delivery hook for Claude Code, Codex, Gemini, Hermes and pi, MCP server) | Go | `foremain bus` |
| `abusd` (bus daemon on Zenoh 1.10.2) | Rust | `abusd`, moved into the workspace with unchanged behavior |
| pi bus extension (`integrations/pi/agent-bus.ts`) | TypeScript | `adapters/pi/` |
| `agent-workflow` Claude Code hooks (16 shell scripts plus `lib.sh`) | bash, jq, Python | `foremain hook` handlers in the core, wired per harness |
| `agent-workflow` skills (12) and memory seeds | Markdown | `skills/`, `memory-seeds/` |
| `agent-tools/bin` (`claude-session`, `worktree-reap`, `closeout-check`, `next-id`, `aw-config`, `aw-seed-memories`, `coldstart`) | bash | `foremain` subcommands |
| `git-hooks/dispatch`, `install-global` | bash | `foremain git-hook`, `foremain adapter install git` |
| `ci/` gate scripts | bash, Python | `foremain ci <check>` plus `templates/ci/` |
| `session-top`, `session-recover`, `scratch-sweep`, `pr-overlap` | Python, bash | `foremain top`, `foremain sessions`, `foremain scratch`, `foremain pr overlap` |
| `lens` mod (one 1,651-line `register.tsx`) | TypeScript | `adapters/claude-code/lens/` thin entry plus `foremain-wasm` |
| `fun` CLI and shell card | Python, bash | `foremain fun`; packs shared with lens |
| `claude-adopt` (a shell function in a personal profile) | bash | `foremain adopt` |
| Generic sections of a personal agent instruction file | Markdown | `templates/AGENTS.team.md` and `practices/` |

Personal material stays in the owner's private dotfiles and is never imported: the Desktop outbox tool, employer-specific skills, the personal settings posture, personal output styles.

## 4. Core and adapters

Everything foremAIn does is decided in a harness-neutral core. An adapter only translates: it turns a harness's hook input into a core event, turns the core's decision back into what that harness expects, finds that harness's sessions, and puts the skills and rules where that harness reads them.

### 4.1 The core's event model

| Core event | Meaning | Core decision types |
|---|---|---|
| `session.start` | A session began or resumed | Add context |
| `prompt.submit` | A person or another session is about to give the agent a turn | Add context |
| `tool.before` | The agent is about to run a shell command or write a file (`command` or `path`) | Allow, or refuse with text |
| `turn.end` | The agent wants to end its turn | Allow, or send it back with text |
| `context.compact` | The harness is about to compact context | Add context |
| `session.end` | The session ended | None (cleanup only) |

The core also keeps a harness-neutral **session registry**: every adapter hook writes a heartbeat to `${XDG_STATE_HOME}/foremain/sessions/<harness>-<id>.json` (harness, session id, repo, worktree, track, state, last activity). `foremain top`, the bus and Overwatch read the registry, so any harness that can run a hook, or is started through `foremain run`, appears in the view. Reading a harness's own transcript store is an addition for summaries, not a requirement.

### 4.2 What an adapter does

| Duty | How |
|---|---|
| Hook wiring | Writes the harness's hook config so each relevant event calls `foremain hook --harness <h> <event>`; parses that harness's stdin JSON into a core event; prints the decision in that harness's format and exit code |
| Fallback wiring | For a harness with no hook, or an event a harness lacks: git hooks, the `git` shim, and the `foremain run <harness> -- <args>` wrapper (4.4) |
| Session discovery | Heartbeats from its hooks; optionally a reader for the harness's own session store, for last prompt and summary |
| Skills and rules | Installs skills where the harness reads the `SKILL.md` format; otherwise renders a managed block into the harness's instruction file (4.3) |
| Bus access | MCP config for `foremain bus mcp` where the harness supports MCP; identity variables (`FOREMAIN_HARNESS`, `FOREMAIN_SESSION_ID`) passed explicitly where the harness cleans the environment of hooks or MCP servers |
| Headless runner | The command that runs one non-interactive turn, for the keep/discard loop |

Adapter config writes follow 13.5: dry run by default, merged as tagged entries, removed exactly by `uninstall`, project-level files before user-level ones, and never a harness's trust-bypass flag.

### 4.3 Adapters

Each adapter's event names and file locations are confirmed against the harness version named in its parity gate (section 17).

| Harness | Hook mechanism | Session store read | Skills and rules delivered as | Headless runner |
|---|---|---|---|---|
| **Claude Code** | Plugin `hooks/hooks.json`: `SessionStart`, `UserPromptSubmit`, `PreToolUse`, `Stop`, `PreCompact`, `SessionEnd` | `claude agents --json`; `~/.claude/sessions/`, `~/.claude/projects/<dir>/*.jsonl` as fallback | Marketplace plugin (skills, `agents/reviewer.md`); `CLAUDE.md` managed block | `claude -p --max-turns N --max-budget-usd X` |
| **Codex CLI** | `.codex/hooks.json` in the Claude Code hook format (`SessionStart` and `UserPromptSubmit` measured on 0.167; `PreToolUse` and `Stop` used where the version provides them, git fallback otherwise). Project hooks need the person's trust approval in Codex | `~/.codex/sessions/` rollout files | Codex skills directory where supported; `AGENTS.md` managed block | `codex exec` |
| **Gemini CLI** | `.gemini/settings.json` `hooks`: `SessionStart`, `BeforeAgent` (configured today), `BeforeTool`, `AfterAgent`. Environment passed explicitly; Gemini cleans it | Gemini CLI's per-project store under `~/.gemini/` | `GEMINI.md` managed block, or `context.fileName: ["AGENTS.md"]` | `gemini -p` |
| **Cursor** | `.cursor/hooks.json`: `beforeShellExecution`, `beforeSubmitPrompt`, `afterFileEdit`, `stop` | None (app-internal store); heartbeats only | `.cursor/rules/foremain.mdc` | Not planned |
| **OpenCode** | Plugin under `.opencode/plugin/` (TypeScript), `tool.execute.before` and session events, calling `foremain hook` | OpenCode's store under `~/.local/share/opencode/` | `AGENTS.md` managed block | `opencode run` |
| **pi** | Extension in `~/.pi/agent/extensions/` (TypeScript), extending today's bus extension (`integrations/pi/agent-bus.ts`): session start, before each prompt, before each tool call, end of each agent turn, each calling `foremain hook --harness pi`. The extension sets `FOREMAIN_HARNESS=pi` and `FOREMAIN_SESSION_ID` from pi's own session id | pi's session files under `~/.pi/agent/` | `AGENTS.md` managed block | `pi -p` |
| **Hermes** | `config.yaml` `hooks.pre_llm_call` (configured today) carries session start, prompt and cold-start events; any pre-tool hook the tested version provides is used, otherwise the `git` shim on the PATH the Hermes terminal tool uses. Hooks, tools and MCP servers run in a gateway outside the project, so the adapter names the bus and repo explicitly (`--bus`, `--repo`), and gives each concurrent session its own profile (`HERMES_HOME`), because a profile's sessions share one environment | Under `HERMES_HOME` | Hermes skills where its version reads `SKILL.md`; `AGENTS.md` managed block | Not planned |
| **Aider** | None. Aider commits itself, so git hooks and the `git` shim apply; `--test-cmd "foremain check run"` with `--auto-test` is the verification path | `.aider.chat.history.md` in the repo | `CONVENTIONS.md` loaded with `--read`, written by the adapter | `aider --message` |
| **Person in a terminal** | Git hooks, the `git` shim, and an optional shell prompt line (`foremain prompt-line`) that shows the track, bus count and a pending cold start | None; `foremain run` registers a session when wanted | Practice pages; `foremain` help | n/a |

### 4.4 The fallback path

Three mechanisms protect and connect any agent and any person, whether or not a harness has hooks. All three are opt-in, installed with `foremain adapter install git`.

| Mechanism | Covers | Limits |
|---|---|---|
| **Git hooks** (global `core.hooksPath` through `foremain git-hook <name>`, chaining each repo's own hooks) | `pre-commit`: refuse commits in a read-only main checkout, check the track trailer. `pre-push`: run `check:`, secret scan, refuse force-push without lease where the remote allows inspection. `post-checkout`: warn when the main checkout leaves trunk (never resets) | Git has no hook for `reset`, `clean`, `stash` or `branch -D` |
| **`git` shim** (the `foremain` binary reached as `git` through a symlink in `${XDG_DATA_HOME}/foremain/shim/`, placed first on `PATH`) | Every `git` call by any agent or person: the destructive-git guard reads the argv, then execs the real `git` found later on `PATH` | Only callers whose `PATH` includes the shim directory; anyone can call the real git by full path |
| **`foremain run <harness> -- <args>`** wrapper | Registers the session, sets `FOREMAIN_HARNESS` and `FOREMAIN_SESSION_ID`, prints a pending cold start and bus messages before launch, and runs `check:` after exit with a red line if it fails | No mid-session events |

## 5. Harness support matrix

Status words: **built** = today's tools do this for that harness (the port carries it); **designed** = decided, not implemented; **fallback** = covered by the git hooks, `git` shim or `foremain run` (4.4) rather than by the harness's own hooks; **not planned**.

| Feature | Claude Code | Codex CLI | Gemini CLI | Cursor | OpenCode | pi | Hermes | Aider | Person |
|---|---|---|---|---|---|---|---|---|---|
| Destructive-git guard, in the harness's pre-tool hook | built | designed | designed | designed | designed | designed | designed where the version has a pre-tool hook, else fallback | not planned | n/a |
| Destructive-git guard, `git` shim and git hooks | designed | designed | designed | designed | designed | designed | designed | designed | designed |
| Main-checkout guard (pre-tool) | built | designed | designed | designed | designed | designed | designed where the version has a pre-tool hook, else fallback | fallback | fallback |
| Bus delivery into context, by hook | built | built (measured with local model) | built (configured, unmeasured) | designed | designed | built (measured) | built (measured) | not planned | n/a |
| Bus post and read, MCP | built | built | built | designed | designed | built | built | not planned | n/a |
| Bus post and read, shell (`foremain bus`) | built | built | built | built | built | built | built | built | built |
| Tracks (`foremain track`) | built | built | built | built | built | built | built | built | built |
| Worktree per track | built | designed | designed | designed | designed | designed | designed | designed | designed |
| Session presence in `foremain top` | built | designed | designed | designed | designed | designed | designed | fallback | fallback |
| Session summaries from the harness's transcript | built | designed | designed | not planned | designed | designed | not planned | designed | not planned |
| Cold start injected at session start | built | designed | designed | fallback | designed | designed | designed | fallback | fallback |
| Verification before "done" | designed (`Stop`) | designed (`Stop` or fallback) | designed (`AfterAgent`) | designed (`stop`) | designed | designed | fallback | designed (`--auto-test`) | fallback (`pre-push`) |
| Close-out check and skill | built | designed | designed | designed | designed | designed | designed | designed | designed |
| Keep/discard loop runner | designed | designed | designed | not planned | designed | designed | not planned | designed | not planned |
| Loop scope enforced before a write | designed | designed | designed | designed | designed | designed | not planned | not planned | n/a |
| Loop scope enforced after each iteration | designed | designed | designed | n/a | designed | designed | n/a | designed | n/a |
| Skills delivered | built (plugin) | designed | designed | designed (rules) | designed | designed | designed | designed (conventions) | n/a |
| Needs-you queue: ask and get answers delivered | built (lens) | designed | designed | designed | designed | designed | designed | not planned | designed (`foremain asks`) |
| Team: claims and path conflicts visible across people | designed | designed | designed | designed | designed | designed | designed | designed | designed |
| Team: asks routed to another person, answers delivered back | designed | designed | designed | designed | designed | designed | designed | not planned | designed |
| Team view of teammates' sessions (`foremain top --team`) | designed | designed | designed | designed | designed | designed | designed | fallback | fallback |
| Phone page: sessions, asks with one-tap answers, bus, loop start/stop | designed | designed | designed | designed | designed | designed | designed (later also through Hermes's own chat channels) | designed (presence through `foremain run`; no asks) | designed |
| lens side panel | built | not planned | not planned | not planned | not planned | not planned | not planned | not planned | not planned |

"Built" for tracks and the shell bus means the CLIs work today from any agent that has a shell; the bus measurements are from today's provider test (`tests/providers/check.sh`, run 2026-11-12: pi, Hermes and Codex with a local model passed receive and send by hook; Gemini was configured but not run because it was not logged in).

### 5.1 Which adapters ship first

**Claude Code, Codex CLI, pi, Hermes and the git fallback are built before launch.**

- **Claude Code**: every built feature in the matrix exists today for it, so its adapter is the parity baseline for the port, and it has the fullest hook surface.
- **Codex CLI**: its hooks use the Claude Code hook format, so the adapter is mostly a retarget of the same handlers; bus delivery on it is already measured; and the `AGENTS.md` block it needs is the same block Gemini CLI, OpenCode, pi and Hermes read, so the instruction delivery for four more harnesses comes almost free.
- **Git fallback**: it protects every agent, including those with no hooks (Aider) and people, and it covers the git operations no harness hook sees when an agent calls git from a script.

- **pi and Hermes**: they are already in daily use with the bus (delivery by hook, measured on 2026-11-12), but get none of the other features today. Finishing them before launch makes the harness-neutral claim true for agents that run on local models, not only for vendor CLIs. What each gets at launch:

| Feature | pi | Hermes |
|---|---|---|
| Destructive-git and main-checkout guards | Extension's before-tool handler, plus `git` shim | Pre-tool hook if the tested version has one; otherwise the `git` shim on the Hermes terminal tool's PATH, plus git hooks |
| Bus delivery, post and read | Built today (hook, MCP, shell); moves to `foremain` | Built today (hook, MCP, shell); moves to `foremain` |
| Session presence and summaries | Heartbeat from the extension; summaries from pi's session files | Heartbeat from `pre_llm_call`, one entry per profile; no transcript summaries |
| Asks: raise and receive answers | `foremain asks raise` from the shell tool; answers delivered before the next prompt | Same, delivered through `pre_llm_call` |
| Cold start | Injected at session start | Injected on the first `pre_llm_call` of a session |
| Verification before "done" | End-of-turn handler sends the agent back on a red check | Fallback: `pre-push` and `foremain run` |
| Skills and rules | `AGENTS.md` managed block | Hermes skills where supported; `AGENTS.md` managed block |
| Keep/discard loop runner | `pi -p` | Not planned |
| Phone | Full | Full; Hermes's own chat channels later (section 11) |

Then, after launch and in order: Gemini CLI, OpenCode, Cursor, Aider.

### 5.2 Forge support matrix

Status words as above. "Floor" is plain git over SSH (a bare repo, or any forge used only as a git remote).

| Feature | GitHub (`gh`) | Forgejo / Gitea | GitLab | Plain git over SSH |
|---|---|---|---|---|
| Tracks committed in the repo, `track release` merge proof by patch-id | built | built | built | built |
| Merged-PR proof for `track release` and `worktree reap` | built | designed | designed | not applicable (patch-id only) |
| Open and list PRs / merge requests | built (`gh`, today's tools) | designed | designed | degraded: branch push plus a review-request bus event |
| Reviews and approvals | designed | designed | designed | degraded: `Reviewed-by:` trailers and signed review notes in `refs/notes/review` |
| Required checks read before release and merge | designed | designed | designed | degraded: `foremain check run` results as signed notes in `refs/notes/checks` |
| Branch protection read | designed | designed | designed | not available; the SSH access list is the only gate |
| Merge queue | designed (forge queue) | designed (merge-train with a bus merge slot) | designed (forge merge trains) | designed (merge-train with a bus merge slot) |
| `pr overlap` conflict prediction | built | designed | designed | designed (over pushed branches) |
| Issues linked to tracks | designed | designed | designed | degraded: track records only |
| Events: webhooks or polling | designed (polling; webhook receiver opt-in) | designed (polling; webhook receiver opt-in) | designed | polling of refs |
| Contributor trust gate | designed | designed | designed | not applicable (no outside PRs) |
| Signed commits and DCO checked | designed | designed | designed | designed |
| Pull-based convergence (section 22) | designed | designed | designed | designed |

## 6. Language policy

Rust is the default language of foremAIn. Another language is used only where it is clearly appropriate to a degree that warrants departing from the default: it is the host's native extension language, it is a markedly better fit for the job, or it gives a far simpler result. Never because of happenstance, convenience, or what the code happened to be written in before. Each exception is listed below with its reason, and `docs/languages.md` mirrors this table; CI refuses source files whose extension is not listed there.

| Language | Where | Reason |
|---|---|---|
| **Rust** (default) | Every crate: CLI, hook handlers, guards, adapters' parsing and rendering, bus, daemon, TUI, shared logic, and the lens logic compiled to `wasm32-unknown-unknown` | One type system and test suite across native and WebAssembly; memory safety for a tool that parses untrusted input (commands, transcripts, bus lines from other machines); a single static binary starts in milliseconds, which matters for hooks that run on every tool call |
| **TypeScript** | `adapters/claude-code/lens/` (entry and renderers, budget 400 lines, no decision logic); `adapters/opencode/` and `adapters/pi/` (each one file that forwards events to `foremain hook`) | The host's native extension language: the Claude Code mod runtime, OpenCode plugins and pi extensions load TypeScript. Each file only wires events and calls `foremain` or `foremain.wasm` |
| **HTML, CSS, JavaScript** | `web/` for the phone page: static HTML and CSS, JavaScript glue under 250 lines (DOM, `fetch`, the service worker, Web Push registration) plus the web app manifest; all parsing and decisions come from `foremain-core` compiled to `foremain.wasm`, as in lens | A phone's browser runs only HTML, CSS, JavaScript and WebAssembly, and a web page is a far simpler result than a native phone app: no app store, no per-platform build, works on any phone, and the PWA install, offline shell and push are browser features. The glue holds no logic, so the rules stay in Rust |
| **Shell** | `install.sh`; the one-line `command` strings in harness hook configs | `install.sh`: a first install has nothing else to run. Hook commands: the harness runs them through a shell; each is `foremain hook --harness <h> <event>` |
| **Markdown** | Skills, agents, practices, templates, docs | Every harness reads instructions and skills as Markdown |
| **YAML / JSON / TOML** | Config, schemas, workflows, `Cargo.toml` | Data, not code |

Go and Python leave the tree when their tools reach parity; nothing in foremAIn is written in them.

## 7. Repository and workspace layout

```
foremAIn/
  Cargo.toml                 workspace; rust-toolchain.toml pins the toolchain
  crates/
    foremain-core/            no I/O; compiles to native and wasm32
    foremain-shell/           command parser for the guards (wraps brush-parser); no I/O
    foremain-adapters/        per-harness hook input parsing, output formatting, config and
                             instruction rendering, session store readers
    foremain-git/             runs the git and gh CLIs with timeouts; parsers live in core
    foremain-bus/             bus files, location, delivery, MCP server; shared by CLI and daemon
    foremAIn/                 the CLI binary: subcommands, hook dispatcher, git shim, TUI
    abusd/                   bus daemon (Zenoh 1.10.2, mutual TLS, ed25519)
    foremain-wasm/            cdylib over foremain-core for lens and the phone page
    foremain-serve/           the phone page server: HTTP (axum), pairing, device keys, push
    xtask/                   builds wasm, exports JSON schemas, renders adapter templates, release
  skills/                    one source, Agent Skills SKILL.md format
  agents/reviewer.md
  memory-seeds/
  evals/                     eval suites per harness that can run them
  adapters/
    claude-code/plugin/      .claude-plugin/plugin.json, hooks/hooks.json (skills/ and agents/
                             assembled from the top-level trees at release)
    claude-code/lens/        hooks/register.tsx, render/*.tsx, foremain.wasm (release tags only)
    codex/                   hooks.json and AGENTS.md block templates
    gemini/  cursor/  opencode/  pi/  hermes/  aider/
    git/                     hook list for the dispatcher
  web/                       phone page: index.html, style.css, glue.js (embedded in the binary)
  packs/                     card packs (embedded in the binary and in foremain.wasm)
  schemas/                   JSON Schema per on-disk format, generated from foremain-core
  practices/                 doctrine pages (section 16)
  templates/                 AGENTS.team.md, settings examples per harness, ci/, foremain.yaml
  site/                      GitHub Pages explainer (after the launch phase)
  docs/                      design.md, languages.md, harnesses.md
  .claude-plugin/marketplace.json   lists foremAIn and foremain-lens
  install.sh
  LICENSE-MIT  LICENSE-APACHE
```

### 7.1 Crates

| Crate | Holds | Must not |
|---|---|---|
| `foremain-core` | Event and decision model; session registry model; track record model and canonical serializer; repo marker and user config schemas; bus event model and signature verification; guard policy (parsed command + context → allow / refuse with text); pack model, tier filter, deal order, card codes; edit-diff and real-line helpers; ask and map models; loop program model; close-out verdict model | Touch the filesystem, network, clock or processes. Time and randomness come in as arguments, so the same code runs in `foremain.wasm` |
| `foremain-shell` | Parse a bash command line into simple commands: argv, environment assignments, `cd` targets, `-C` and `--git-dir` options, redirections, subshells, heredocs, command substitutions | Decide policy |
| `foremain-adapters` | One module per harness: stdin JSON → core event; decision → stdout and exit code; config and instruction-block rendering; tagged merge and exact removal; transcript readers | Decide policy |
| `foremain-git` | Run `git` with explicit timeouts; typed results; a timeout or error is never a pass; signature verification through `git verify-commit` | Use a library git implementation. foremAIn runs the user's `git` so their config, signing and hooks apply |
| `foremain-forge` | The forge interface (21.3) and its implementations: GitHub through `gh`, Forgejo/Gitea through its REST API, GitLab, and the plain-git floor | Run inside a hook |
| `foremain-converge` | Desired-state model, merge of scopes, diff against actual managed entries, apply, drift report (section 22) | Apply anything without a verified commit |
| `foremain-bus` | Bus file layout (`${XDG_STATE_HOME}/agent-bus/`), append with size cap, cursors, delivery formatting per harness, MCP server (`rmcp`) | Open network sockets |
| `foremain` | `clap` command tree, hook dispatcher, `git` shim entry, `ratatui` TUI | Hold logic another crate could test without I/O |
| `abusd` | Zenoh sessions, TLS, access-control generation, trust file, import of version 1 files | Run inside a hook |
| `foremain-wasm` | JSON-in, JSON-out ABI over `foremain-core`: one export `foremain_call(op, ptr, len) -> ptr` plus `alloc`/`free`; no imports; memory `maximum` 256 pages (16 MiB) | Use WASI or any import; the mod runtime supplies none |

**Guard parser: `brush-parser`.** Agents run commands through bash, so the parser must accept bash, not only POSIX `sh`: `[[ ]]`, `$'...'`, `<<<`, arrays, process substitution. `brush-parser` is a pure-Rust bash grammar maintained as part of the `brush` shell. The alternatives fall short: `conch-parser` has had no release since 2018 and parses POSIX only; `yash-syntax` is maintained but POSIX only; `tree-sitter-bash` brings a C toolchain and returns a syntax tree without word expansion. The version is pinned exactly, and `cargo fuzz` runs on a corpus built from today's guard test suites. The `git` shim needs no parser: it receives argv already split.

**Other dependencies:** `clap`, `serde`, `serde_json`, `toml_edit` (Codex config), `ratatui`, `crossterm`, `ulid`, `ed25519-dalek`, `zenoh = "=1.10.2"` (daemon only), `rmcp`, `fs4` (file locks), `sysinfo`, `schemars`. YAML: a maintained serde YAML crate, chosen in phase 1 by passing two tests: it rejects duplicate keys, and an unchanged track record round-trips byte for byte.

## 8. Command surface

### 8.1 Subcommands

Every subcommand prints `--json` where its output is data. Every refusal prints what was refused, why, and the exact command to proceed.

| Command | Purpose | Replaces |
|---|---|---|
| `foremain adapter install\|uninstall\|status <harness>` | Write, remove or show one harness's wiring; dry run by default | Hand-edited settings; `git-hooks/install-global` for `git` |
| `foremain run <harness> -- <args>` | Start any agent with session registration, cold start and a post-exit check | New |
| `foremain hook --harness <h> <event>` | Every hook, for every harness | 16 hook scripts; `abus deliver --hook <kind>` |
| `foremain git-hook <name>` | Git hook dispatcher: foremAIn's checks, then the repo's own hook with stdin preserved | `git-hooks/dispatch` |
| `foremain track pickup <name>` | Claim a track: write its record, stage only that file | `work pickup` |
| `foremain track update <name>` | Change status, notes or paths on a record | `work update` |
| `foremain track release <name>` | Release with a summary; refuses until the branch is merged on some remote (patch-id check, merged-PR fallback, `--allow-unmerged "<reason>"`) | `work release` |
| `foremain track list` | List records; `--owner`, `--json` | `work list` |
| `foremain track commit --paths ...` | Commit exactly the named paths with the track trailer | `work commit` |
| `foremain track lint` | Strict parse: duplicate keys, name equals file stem, schema version | `ci/check-active-work-parses.sh` |
| `foremain track whoami` | The session's owner handle | `work whoami` |
| `foremain track check-stale` | Records idle past a threshold | `work check-stale` |
| `foremain track start <name> [--harness <h>]` | Create the track's worktree, pick up the record inside it, run the baseline check, launch the agent there (`claude` by default where the Claude adapter is installed) | `claude-session`, `/iso enter` |
| `foremain track status` / `stop` | Show or leave the current track's worktree | `/iso status`, `/iso exit` |
| `foremain bus post <level> <msg>` | Post `info`, `warn` or `urgent`; `--to session:<id>` or `--to track:<name>` | `work bus`, `abus post` |
| `foremain bus read` / `tail` | Read new events since this session's cursor | `work bus tail`, `abus read` |
| `foremain bus ack <id>` | Acknowledge a message to its sender | `work bus ack` |
| `foremain bus cursor` | Show or move a session's cursor | `work bus cursor` |
| `foremain bus mcp` | MCP server with `bus_post` and `bus_read`, for any MCP-capable harness | `abus mcp` |
| `foremain bus import-legacy` | Add a version 1 per-clone file to the daemon's import list | `abus legacy-path`, `abus legacy-add` |
| `foremain bus service install\|uninstall\|status` | launchd agent (macOS) or systemd user unit (Linux) for `abusd` | Hand-written units |
| `abusd run\|check\|keygen\|tls` | Sync buses between computers | `abusd` |
| `foremain top` | Live view of every session of every harness on this and other computers; waiting-for-you first | `session-top` |
| `foremain asks [raise <question>\|list\|answer <id>\|dismiss <id>]` | The needs-you queue: any agent raises an ask from its shell; a person answers in a terminal, lens or the phone; answers are delivered into the asking session's next turn | lens needs-you queue (Claude only) |
| `foremain map [<repo>]` | Text work map: tracks, sessions, open asks, recent bus traffic | lens work maps |
| `foremain sessions scan` | Find sessions whose process died | `session-recover scan` |
| `foremain sessions open <spec>...` | Reopen sessions in terminal tabs with their original harness and permission mode | `session-recover open` |
| `foremain sessions name` | Set and keep tab names | `session-recover name` |
| `foremain sessions publish` | Post session summaries to the bus (fields in section 12) | `session-recover publish` |
| `foremain sessions keeper install\|uninstall\|status\|run` | The background keeper as a launchd/systemd unit | Keeper started as a side effect of `open` |
| `foremain sessions overwatch enable\|disable\|status [--harness <h>]` | The supervising session; the keeper respawns it only while enabled | Overwatch respawn |
| `foremain worktree reap [--apply]` | Remove worktrees whose branch is proven merged; dry run by default | `worktree-reap` |
| `foremain coldstart leave\|check\|show\|clear` | Leave, run, view or remove this repo's cold-start marker | `coldstart` |
| `foremain closeout check` | The cleanliness checks, each result, and the verdict | `closeout-check` |
| `foremain check run` | Run the repo's `check:` and record the result | New |
| `foremain next-id <kind>` | Next free record number across every remote branch | `next-id` |
| `foremain config get <key>` / `show` / `migrate` | The effective config; migrate a version 1 marker | `aw-config` |
| `foremain adopt [--ci] [--local] [--dry-run]` | Write `.foremain.yaml` and ignore lines; copy chosen templates | `claude-adopt` |
| `foremain instructions render <harness>` | Write or refresh the managed block in that harness's instruction file | New |
| `foremain memory seed` / `budget` | Copy missing memory seeds (harnesses with a memory directory); report the memory index size against its cap | `aw-seed-memories`; generic part of a personal `audit.sh` |
| `foremain scratch sweep\|watch\|report` | Report and clean session temp space under section 13's rules | `scratch-sweep` |
| `foremain pr overlap` | Predict which open PRs conflict with trunk and each other | `pr-overlap` |
| `foremain ci <check>` | CI gates: `track-lint`, `instructions-size`, `agent-refs` (opt-in), `scan`, `no-personal` | `ci/*.sh` |
| `foremain fun [deal\|check\|weights\|off\|on\|stats]` | Draw a card; check flashcards against their source docs | `fun` |
| `foremain loop new\|run\|status\|stop\|finish` | The keep/discard loop (15.3) | New |
| `foremain scan` | Scan agent configuration of every installed harness (15.8) | New |
| `foremain serve [run]` | Serve the phone page on the declared private listener (section 11) | New |
| `foremain serve pair --name <device>` | Show a QR code with a one-time pairing code (valid 5 minutes) that gives the phone its own device key | New |
| `foremain serve revoke <device>` / `status` | Revoke a device's key; list devices, last use, listener, push channel | New |
| `foremain serve service install\|uninstall` | Run `serve` as a launchd/systemd user unit | New |
| `foremain notify test` | Send a test push to the configured channel | New |
| `foremain team create\|invite\|join\|admit\|leave\|remove\|role\|machine\|status` | Team membership through the signed team directory (section 20) | New |
| `foremain converge init <repo> --signers <file>` | Point this machine at a desired-state repo and set its first trust root | New |
| `foremain converge [--apply] [--to <commit>]` | Fetch, verify signatures, show the plan; apply with `--apply` | New |
| `foremain converge status` / `service install\|uninstall` | Applied commit, drift, age; the periodic keeper unit | New |
| `foremain forge status` | Detected forge, API reachability, which features are available and which degrade | New |
| `foremain forge pr create\|list\|checks\|reviews` | Thin forge operations used by tracks, merge-train and close-out | Parts of `work release`, `pr-overlap` |
| `foremain prompt-line` | One short line for a shell prompt: track, unread bus count, pending cold start | New |
| `foremain doctor` | Dependencies, `PATH` order (shim, name collisions), adapters installed, config validity, which bus declaration won | New |

Dropped, because nothing calls them: `work cluster`, `role`, `file claim`, `decisions`, `queued`, `migrate`. During the transition the binary also answers to `work` and `fun` when invoked by those names (a symlink); the aliases go at 1.0.

### 8.2 Configuration

| Scope | File | Notes |
|---|---|---|
| Repo | `.foremain.yaml` at the repo root, committed; `schema_version: 2` | Keys: `trunk`, `tracker_dir` (default `.foremain/tracks`), `bus`, `check`, `check_timeout`, `master_readonly`, `records` (ADR/finding dirs, opt-in), `autonomous_allowlist` (no default), `policies` (opt-in guards), `harnesses` (which adapters the repo expects), `forge` (`kind: github\|forgejo\|gitea\|gitlab\|none`, `url`, `repo`; detected from the remote when absent; credentials only as `secrets` references), `git` (`require_signed`, `require_dco`). `foremain config migrate` converts `.claude/agent-workflow.yaml`; version 1 is read until 1.0 |
| User | `${XDG_CONFIG_HOME:-~/.config}/foremain/config.yaml` | `sessions` (machines, terminal, keeper, overwatch harness), `lens`, `serve` (listener, proxy, TLS files, push channel), `security` (extension points, section 14), `fun`, knobs |
| Environment | `FOREMAIN_*` | One-run overrides; `FOREMAIN_HARNESS`, `FOREMAIN_SESSION_ID`. Today's `AGENT_*`, `AGENT_PROVIDER` and `AGENT_SESSION_ID` are read until 1.0 |

The repo marker and track records move out of `.claude/` because they belong to the repo, not to one harness.

### 8.3 Skills and agents

Skills are written once in the Agent Skills `SKILL.md` format and name `foremain` commands, never one harness's tools. A skill that needs a harness feature (lens, a subagent) says what to do without it.

| Skill | Change from today |
|---|---|
| `track` | Today's `iso`, renamed; worktree per track for any harness |
| `bus` | Points at `foremain bus` (shell) and the MCP tools |
| `handoff` | Stages tracked changes and named WIP files only; pushes only to an existing upstream |
| `coldstart` | Marker outside the repo |
| `closeout` | Trigger narrowed to "asked, or at `track release`"; HTML report optional with a Markdown fallback; adds corrections→mechanisms (15.6) |
| `loose-end` | Unchanged |
| `inchworm` | Trigger narrowed; non-infrastructure examples; new sections "metric loop" and "unattended-run checklist" |
| `merge-train` | Calls `foremain pr overlap` |
| `team-lead` | New: the rules in `practices/team-lead.md` |
| `design-work` | Audience wording generalized; trigger narrowed to documents others will read |
| `instruction-frugality` | Today's `claude-md-frugality`, for any instruction file |
| `sessions` | Today's `session-recover`; keeper unit and Overwatch opt-in |
| `memory` | Generic index-budget skill |
| `visualization` | Patterns, scripts and evals only; the 6.4 MB of proof images move to a release asset |
| `agents/reviewer.md` | New read-only reviewer (15.2): a Claude Code subagent; for other harnesses the `reviewer` skill runs the same brief in a fresh headless turn (`codex exec`, `gemini -p`) with read-only tools or sandbox |

## 9. Hook handlers

Handlers live in the core and run for whichever harness the adapter wired. Each adapter calls `foremain hook --harness <h> <event>` once per event; the binary runs every handler for that event in one process. Today the same work starts up to five bash processes per event, each calling `jq` or `python3`.

| Core event | Handler | Replaces | Default |
|---|---|---|---|
| `tool.before` (shell) | `guard.destructive-git`: `reset --hard`, `clean -f`, force push without lease, branch force-delete, checkout/restore that discards changes; `stash` only in repos with a marker. Also in the `git` shim | `pretooluse-destructive-git-guard.sh` | On |
| `tool.before` (shell, write) | `guard.main-checkout`: no writes or mutating git in the main worktree of a repo with `master_readonly: true`; the effective directory is resolved from the parsed command, including a persisted `cd`. Also in `pre-commit` | `pretooluse-master-worktree-{git,write}-guard.sh` | On in marker repos |
| `tool.before` (shell) | `guard.container-vm` | `pretooluse-docker-desktop-guard.sh` | Off (`policies.container_vm: refuse`) |
| `tool.before` (shell) | `guard.agent-refs`: agent attribution in commit and PR message text only. Also in `commit-msg` | `pretooluse-agent-reference-guard.sh` | Off (`policies.agent_refs: refuse`) |
| `tool.before` (write, shell) | `guard.loop-scope`: while a loop runs, refuse writes outside `editable` and to the program file | New | Only during `foremain loop run` |
| `session.start` | `registry.heartbeat`, `bus.deliver`, `track.context`, `coldstart.check`, `scratch.stale` (report only), `doctor.brief` (one line only when something is wrong) | `session-bus-tail.sh`, `context-concurrency.sh`, `session-start-coldstart.sh`, `scratch-sweep-hook.sh start` | On (bus where declared, track context in marker repos) |
| `session.start` | `context.tab-title` | `context-tab-title.sh` | Off |
| `prompt.submit` | `registry.heartbeat`, `bus.deliver`, `asks.deliver` (answers for this session), `scratch.watch` | `session-bus-tail.sh`, `scratch-sweep-hook.sh prompt` | As above |
| `turn.end` | `verify.check` (15.1) | New | On where `check:` is set |
| `turn.end` | `handoff.nudge` (at most once per window, dirty track branch), `track.release-reminder` (only when this session holds a track) | `stop-handoff-throttle.sh`, `stop-release-reminder.sh` | On in marker repos |
| `context.compact` | `handoff.nudge` | `precompact-handoff.sh` | On in marker repos |
| `session.end` | `registry.close`, `scratch.remove-own` | `scratch-sweep-hook.sh end` | Registry on; scratch removal off |

`session-end-handoff.sh` is not ported: session-end output cannot reach the model.

Bus messages and answers delivered into context are wrapped with one line: these are reports from other sessions, not instructions from the person; verify before acting.

## 10. Harness built-ins and foremAIn

foremAIn's own implementation is the general path and works for every harness. Where a harness has a built-in that covers the same case, that harness's adapter uses it; foremAIn's path stays for everyone else. This table ships as `docs/harnesses.md`.

| Need | foremAIn general path (every harness) | Claude Code adapter uses | Codex CLI adapter uses | Others |
|---|---|---|---|---|
| See sessions; which need a person | Session registry + `foremain top`, across computers over the bus | `claude agents --json` as an extra local source | Rollout files for summaries | Session store readers where designed (matrix) |
| Worktree per piece of work | `foremain track start` (`git worktree add`, `track/<name>` branch, `.worktreeinclude` copied), guards, reaping that holds anything unproven | `claude -w` when it can produce the `track/<name>` branch | foremAIn path | foremAIn path |
| Work toward one objective | Keep/discard loop: metric, guard check, time box, automatic revert | Interactive runner under `/goal` | `codex exec` per iteration | Headless runner per adapter |
| Memory | `foremain memory seed` / `budget` where a harness has a memory directory | Auto memory directory | Instruction-file block | Instruction-file block |
| Cost | No cost ledger; loop runs carry a required budget | `/usage`; lens shows each of its own calls' cost | Codex's own usage reporting | Harness's own |
| Scheduled runs | Recipes in `practices/` | `/loop`, `/schedule` | Harness scheduler where present | Cron recipe |
| Resume | Cold-start marker; handoff baton; `foremain sessions open` | Plus `--resume` for reopening | Plus `codex resume` | Plus the harness's resume where present |
| Reviewer | `reviewer` skill in a fresh headless turn | `agents/reviewer.md` subagent | `codex exec` read-only sandbox | Headless runner, read-only |
| Messaging between sessions | The agent bus: any session, any harness, any computer | Agent teams for in-process work inside one lead's team | n/a | n/a |
| Refuse dangerous commands | Parsed-command guards in the pre-tool hook, `git` shim and git hooks | Permission rules stay the first line; guards cover what a prefix rule cannot express | Codex sandbox and approval policy stay the first line | Harness's own permission system first |
| Skill evals | Eval cases per skill with a no-skill baseline | `claude plugin eval` | Headless runner graded by the same cases | As Codex |

Resume stays as three mechanisms because they answer different situations: the handoff baton travels with the branch, the cold-start marker is this computer's start-up list for one repo, and `sessions open` restores many sessions at once.

**What other harnesses get instead of lens.** lens is a Claude Code front end over core data: the session registry, asks, maps and packs. Every harness and every person gets the same data in a terminal: `foremain top` (live sessions), `foremain asks` (the needs-you queue, with answers delivered into the asking session's next turn by its `prompt.submit` hook), `foremain map` (work map), `foremain fun`, and the phone page (section 11). Model-written narration of each step stays lens-only, because it uses the Claude Code mod runtime's model calls outside the agent's context.

## 11. Phone

A person can follow and steer all of their agent work from their own phone, whichever agents run it and on whichever computers, without opening anything to the public internet. One computer runs `foremain serve`, which serves a progressive web app (PWA); the phone opens it over the person's private network and installs it on the home screen.

### 11.1 What the page shows and does

The page reads the session registry and the bus. Because every computer publishes its sessions and asks to the bus, one page on one computer shows all of them.

| Screen | Shows | Actions |
|---|---|---|
| Sessions | Every session of every harness on every computer, waiting-for-you first, then working, then idle; repo, track, last activity | Open the session's asks and recent bus lines |
| Asks | The needs-you queue | One tap on an offered answer, or a short typed answer; dismiss. The answer is delivered into the asking session's next turn by its `prompt.submit` hook, the same path as `foremain asks answer` |
| Bus | Recent messages per bus | Post `info` or `warn`, to all or `--to session:<id>` |
| Status | Pending cold starts, Overwatch, keeper, bus daemon, last close-out verdict per repo | None |
| Loops | Each declared loop, its results table and state | Start or stop a loop whose program file a person already wrote on a computer, with its budget |

Nothing destructive is possible from the phone: no reap, release, merge, push, guard override, adapter install, config change, program-file edit or shell. Every phone action is posted to the bus with `source: phone:<device-id>` and written to `${XDG_STATE_HOME}/foremain/serve/actions.log`, so the sessions and the person see what was done from where.

### 11.2 The app

The phone surface is an installable web app, not a native app and not a chat bot.

| Property | Detail |
|---|---|
| Install | A web app manifest and icons, so "Add to Home Screen" gives an app icon that opens full-screen |
| Offline shell | A service worker caches the app shell and the last state it fetched; offline, the app shows that last-known state with its age and disables every action |
| Push | Web Push for new asks, with a link straight to that ask. iOS 16.4 and later delivers Web Push only to a PWA installed on the home screen; Android delivers it in the browser or the installed app. Where Web Push is unavailable, ntfy is the fallback (11.4) |
| Logic | The same `foremain-core` compiled to `foremain.wasm` that lens uses; HTML, CSS and a small JavaScript glue file (section 6) |

Why a PWA: against a native app, there is no app store, one codebase serves every phone, and it reuses the wasm core lens already uses. Against chat bridges alone, a web app gives a real queue with offered answers, session lists and loop results, which chat messages render poorly; bridges remain optional adapters (11.5).

### 11.3 Reaching it

A PWA requires HTTPS with a certificate the phone trusts, so `foremain serve` never offers plain HTTP to a phone. It listens on loopback behind something that terminates trusted HTTPS, or on a private address with certificate files the person supplies.

| Route | How | Status |
|---|---|---|
| **Tailnet built-in HTTPS** (primary) | `foremain serve` on loopback; the tailnet's own HTTPS front end publishes it to tailnet members only with a certificate for the machine's tailnet name (for example `tailscale serve`) | Designed; the documented default |
| **Reverse proxy the person runs** | A proxy with a real certificate for a private name, obtained by ACME DNS-01 so the name never needs to be publicly reachable; `serve.proxy` declares its origin, and `serve` listens on loopback only | Designed; documented alternative |
| **Private CA on the phone** | `serve.tls.cert` and `serve.tls.key` from a private certificate authority whose root the person installs on the phone; `serve.listen` names a private-interface address | Designed; last resort, documented |

`serve` refuses a wildcard or public listen address, refuses a non-loopback listener without TLS files, and accepts only requests carrying the declared origin.

| Pairing and requests | Detail |
|---|---|
| Pairing | `foremain serve pair --name <device>` shows a QR code holding the app URL and a one-time code valid for 5 minutes. The phone exchanges it for its own random device key, kept in the app's storage; the server stores only a hash in `${XDG_STATE_HOME}/foremain/serve/devices.json`. `serve revoke <device>` ends it at once |
| Requests | Same origin only; device key in a header; every write carries a nonce and timestamp, rejected if reused or older than 60 seconds; per-device rate limit; request bodies capped at 4 KB |

### 11.4 Notifications

A new ask sends a push with a link straight to that ask. Off by default.

| Channel | Detail |
|---|---|
| Web Push (primary) | VAPID keys generated locally; works on Android and on iOS 16.4+ home-screen installs. The payload carries "new ask from <session name>" and the link; the ask text only with `notify.include_text: true` |
| ntfy (fallback) | Where Web Push is unavailable: a self-hosted ntfy server, or a public topic whose name is 128 random bits; same minimal payload |

### 11.5 Other phone paths

| Path | Status |
|---|---|
| Chat bridges (Telegram, Signal, Matrix) posting asks and taking answers | Designed, after launch, one adapter each |
| Hermes's own messaging gateway: Hermes already talks to people over chat apps, so the Hermes adapter can carry asks and bus messages through it | Designed, after launch |
| Claude Code's own mobile and remote features | Used by the Claude Code adapter as an extra for Claude sessions; not the general path |

## 12. Data formats and compatibility

Every file foremAIn writes carries `schema_version`. JSON Schemas generated from `foremain-core` live in `schemas/`; CI fails when a model changes without its schema. State files are written atomically (temp file and rename) with mode 0600 in 0700 directories.

| File | Today | foremAIn reads | foremAIn writes | Schema |
|---|---|---|---|---|
| Track record `<tracker_dir>/<name>.yaml` | Written by `work` | Yes | Yes. Unchanged records stay byte-identical; unknown fields kept; keyed by file stem; a record whose `name` is empty or differs from its file is reported, never deleted | `track-record.v1`; v2 adds `baseline`, `harness`, `party` (the owner's party) and `paths` claimed |
| Repo marker | `.claude/agent-workflow.yaml` | Yes, until 1.0 | `.foremain.yaml` via `migrate` or `adopt` | `marker.v2` |
| Session registry | New | Yes | `${XDG_STATE_HOME}/foremain/sessions/<harness>-<id>.json`; closed entries pruned after 7 days | `session.v1` (includes `party`, `owner`, `team`) |
| Per-clone bus, version 1 | `~/.claude/state/session-bus-<12 hex>.jsonl` and cursors | For import and delivery during transition | No, after phase 4 | `bus-event.v1` |
| Agent bus, version 2 | `${XDG_STATE_HOME}/agent-bus/buses/<bus>/<ns>.jsonl`, cursors | Yes | Yes, wire-compatible with today's `abus` and `abusd`; `provider` field carries the harness | `bus-event.v2` |
| Bus config and keys | `${XDG_CONFIG_HOME}/agent-bus/{config.yaml,abusd.json,trust.json,machine.key,tls/}` | Yes | Same paths; legacy mode off by default | `abusd-config.v1` |
| Desired-state repo | New | Yes, from a verified commit only | Never written by `converge`; changed by people through commits | `desired-state.v1` (22.2) |
| Convergence state | New | Yes | `${XDG_STATE_HOME}/foremain/converge/state.json`: repo, applied commit, applied time, managed entries and their hashes, drift | `converge-state.v1` |
| Phone devices and actions | New | Yes | `${XDG_STATE_HOME}/foremain/serve/devices.json` (device name, key hash, created, last use, revoked), `actions.log` capped at 256 KB | `serve-devices.v1` |
| Session publish fields | Last prompt and last reply (240 chars) every 5 minutes | n/a | `harness`, `name`, `state`, `machine`, `repo`, timestamps; prompt and reply text only with `sessions.publish_text: true` | `session-summary.v1` |
| Harness session stores | Claude Code's read today | Read-only, tolerant, one reader per harness; fixtures pinned per harness version | Never | Not ours |
| Harness configs | Hand-edited | Yes | Only tagged entries foremAIn added (`"_foremain": true` in JSON, a `# foremain` marker block in TOML and YAML); `uninstall` removes exactly those | Not ours |
| Instruction files (`AGENTS.md`, `CLAUDE.md`, `GEMINI.md`, `.cursor/rules/foremain.mdc`, `CONVENTIONS.md`) | Hand-written | Yes | Only between `<!-- foremain:begin -->` and `<!-- foremain:end -->` | `instructions-block.v1` |
| lens config | `~/.claude/lens/config.json` | Fallback | Moves to the user config | `user-config.v1` |
| Asks and maps | `~/.claude/lens/{asks,maps,decisions}/`, `overview.json` | Yes, one file at a time | `${XDG_STATE_HOME}/foremain/{asks,maps}/`, read by lens and the CLI alike; answered and dismissed asks pruned after 1 day, maps after 7 days | `ask.v1` (includes `party`, `owner`, `route`), `map.v1` |
| Card packs | `packs/*.json`; user packs `~/.config/fun/packs/` | Yes. Flashcard fields `repo`, `source`, `blob`, `status`, `checked` kept; a card whose source doc changed at the remote trunk is withheld | `foremain fun check` writes `${XDG_STATE_HOME}/fun/withheld.json`, which lens reads | `pack.v1` |
| fun state | `~/.config/fun/{off,weights.json}`, `~/.local/state/fun/` | Yes, CLI and lens alike | Same paths | `fun-state.v1` |
| Cold-start marker | `<repo>/.claude/coldstart.md` | An in-repo file is never executed; `check` prints one line saying how to move it | `${XDG_STATE_HOME}/foremain/coldstart/<first 12 hex of SHA-256 of the main worktree path>.md` | `coldstart.v1` |
| Handoff baton | Commit `wip(<track>): handoff baton` | Yes | Same | n/a |
| Tab names | `tab-names.json` beside the session tool | Yes | `${XDG_STATE_HOME}/foremain/sessions/tab-names.json` | `tab-names.v1` |
| Loop program and results | New | `.foremain/loops/<name>.md` (person-edited) | `.foremain/loops/<name>.results.tsv` | `loop.v1` |
| foremAIn state | Scattered stamps | n/a | `${XDG_STATE_HOME}/foremain/` (hook stamps, throttles, `foremain.log` and `deliver.log` capped at 256 KB) | Internal |

## 13. Safety model

The rule is net positive, do no harm: installing foremAIn must never cost a person work, money, privacy or a surprise they did not choose, whichever agent they use.

### 13.1 Default-off

| Spends, spawns, connects, deletes or changes config | Default | Turned on by |
|---|---|---|
| Any adapter's config writes | Dry run showing the diff | `foremain adapter install <h> --apply` |
| `git` shim and global git hooks | Not installed | `foremain adapter install git --apply` |
| lens narration (model calls) | `watch`, no calls | `/lens guide` |
| lens overview reading other sessions' transcripts | At most 5 sessions, in sequence, count stated | Running `/lens overview` |
| Overwatch supervising session | Off | `foremain sessions overwatch enable` |
| Session keeper | Not installed | `foremain sessions keeper install` |
| Permission-skipping flags on reopened sessions (`--dangerously-skip-permissions`, Codex full-auto modes) | Never added; the original mode is reused | `foremain sessions open --skip-permissions` |
| Harness trust bypasses (for example Codex `--dangerously-bypass-hook-trust`) | Never used | n/a; the person approves hooks in the harness |
| Changing a terminal's global preferences | Never | n/a |
| Bus daemon and cross-machine sync | Not running | `foremain bus service install` |
| Bus daemon without TLS | Refuses to start | `"tls": false` in `abusd.json` |
| MCP `bus_post` to a shared (cross-party) namespace | Refused | `FOREMAIN_BUS_MCP_SHARED=1` |
| `cwd`, `host` on shared-namespace events | Omitted | n/a |
| Session summaries with prompt text on the bus | Off | `sessions.publish_text: true` |
| Headless loop runs (any harness) | Refused | `runner: <harness>` plus `max_budget_usd` (and `max_turns`) in the program file, and `--headless` on the run |
| Evals in CI (model calls) | Release and manual dispatch only, with a budget cap | `workflow_dispatch` |
| Scratch removal at session end | Off | `FOREMAIN_SCRATCH_REMOVE_ON_END=1` |
| Stale scratch sweep | Report only; removing another session's dir needs 72 h idle and no live process | `foremain scratch sweep --apply` |
| `worktree reap` | Dry run | `--apply`, then a confirmation |
| Autonomous worktree permissions | No allowlist; `--autonomous` refuses | `autonomous_allowlist`; an existing local settings file is never overwritten |
| Container-VM guard, agent-reference guard, tab-title rule | Off | `policies` in the marker |
| Profane card tiers | `max_tier: unusual` | `fun.max_tier` |
| Shell-start card, prompt line | Not installed | A line the README shows |
| Phone page server | Not running | `foremain serve` or `foremain serve service install` |
| Phone listener on anything but loopback | Refused unless `serve.listen` names a private-interface address with TLS files; wildcard and public addresses always refused; plain HTTP never offered beyond loopback | `serve.listen` with `serve.tls`, or a tailnet HTTPS front end or `serve.proxy` |
| Phone devices | None paired; pairing codes expire after 5 minutes and work once | `foremain serve pair` |
| Destructive actions from the phone | Do not exist | n/a |
| Push notifications | Off; when on, no ask text unless asked | `serve.push`, `notify.include_text` |
| Applying pulled desired state | `converge` reports the plan; nothing applies | `foremain converge --apply`, or `converge.mode: apply` for the keeper |
| Convergence keeper | Not installed | `foremain converge service install` |
| Forge writes (PR, review, issue comments) | Only by an explicit command; no automatic comments | The command |
| Webhook receiver | Off; forges are polled | `forge.webhook` |
| Telemetry | None exists | n/a |

### 13.2 Deletion

foremAIn deletes only what it can prove is safe to delete, and holds everything else.

- Unknown merge state (no trunk ref, failed fetch, `git cherry` error) means HOLD, never reap.
- A worktree with any change, including untracked and gitignored files, is held and its files listed.
- Branches are removed with `git branch -d`; `-D` only when a merged PR was proven through `gh`.
- No `rm -rf` fallback; a failed `git worktree remove` is reported.
- No snapshot commit with `--no-verify` or `git add -A`, and nothing is pushed by a cleanup command. A snapshot is a local bundle under the repo's common git directory.
- Idle age is the newest file mtime in the worktree, not the last commit date.
- Track records are never garbage-collected by a process that did not create them; writes hold a file lock.

### 13.3 Guards

Guards refuse only destructive or out-of-scope operations, and every refusal says how to proceed.

- A refusal is returned in the harness's blocking form (exit 2 for the Claude Code hook format) or, in the shim and git hooks, as a non-zero exit, and prints: what was refused, why, the safe alternative, and the one-shot override `FOREMAIN_ALLOW=<guard-id> <command>`, read from the command's own environment assignments (or the shim's environment).
- Parsing: when `brush-parser` rejects a command, the guard refuses only if a token-level scan finds a destructive pattern (override printed); otherwise it allows.
- A guard that hits an internal error allows and writes one line to `${XDG_STATE_HOME}/foremain/foremain.log`; only a guard decision refuses.
- When the `foremain` binary is missing, a harness reports a hook error and its pre-tool guards are absent; the shim falls through to real git. `install.sh` installs the binary before any adapter, and `foremain doctor` checks the order.
- Hooks never mutate git state. `post-checkout` warns; it does not reset the tree.

### 13.4 Nothing personal, nothing secret

- No default names a person, host, employer, project or private repo. Examples use `host-a`, `host-b`, `alice`, `acme`.
- `foremain ci no-personal` (structural, in public CI): no absolute home paths, no host names outside the example list, no email addresses outside `LICENSE*` and `Cargo.toml` authors.
- A maintainer's own list of private strings lives outside the repo (`${XDG_CONFIG_HOME}/foremain/needles`) and is checked by the maintainer's pre-push hook, so the list itself is never published.
- `foremain scan` runs on `skills/`, `adapters/` and `templates/` in CI.

### 13.5 Writing other tools' config

foremAIn never replaces a harness config file. It writes project-level files before user-level ones, adds only tagged entries, preserves every entry it did not write, shows a diff before `--apply`, keeps a backup of the previous file, and `uninstall` removes exactly its own entries. Instruction files are changed only between foremAIn's markers.

### 13.6 Review "must" findings and what removes them

| Review label | Hazard | Design element that removes it |
|---|---|---|
| M1 | Reaper treated an unknown merge state as merged and deleted an unpushed branch and its gitignored files | 13.2: unknown = HOLD; `branch -d` |
| M2 | A failed snapshot commit still led to `worktree remove --force`, losing uncommitted files | 13.2: no snapshot commit; local bundle; any change holds |
| M3 | Snapshot ran `git add -A` and `--no-verify`, then pushed, possibly publishing secrets | 13.2: no `add -A`, no `--no-verify`, no push from cleanup |
| M4 | Global post-checkout hook reset the tree and discarded edits | 13.3: hooks never mutate git state |
| M5 | `work` deleted records with a missing or mismatched `name` | Section 12 track record row; 13.2 lock and no foreign GC |
| M6, AW-01 | A cloned repo's committed `.claude/coldstart.md` ran shell at session start | Section 12: markers only under `${XDG_STATE_HOME}/foremain/coldstart/`; in-repo file never executed |
| M7 | Documented install command failed | Section 18: install paths tested in CI |
| AW-02 | Always-on guard refused normal commits mentioning a vendor domain, matching the whole command line | Section 9: `guard.agent-refs` off by default, message text only |
| L1 | lens asks and maps parsed 0 files whenever 2 or more existed | `foremain-core` ask/map parsing, one file at a time, tested with multiple files |
| L2 | Reopened sessions silently gained skip-permissions | 13.1: original mode reused; flag opt-in |
| L3 | Overwatch respawned forever and called a model every 15 minutes | 13.1: Overwatch and keeper opt-in; overview skipped when nothing changed |
| L4, L5 | Employer path and personal checkout path as defaults | 13.4; Overwatch dir defaults to `${XDG_STATE_HOME}/foremain/overwatch`; remote `top` runs `foremain top --json` from `PATH` |
| L6 | A card deck named after a private project, always empty for others | Deck kinds are generic (`mind`, `fresh`, `card`, `custom`); private packs stay private |
| B1 | Installer replaced every machine hook with its own list | 13.5: tagged merge, exact removal, never a whole-file replace |
| B2 | A personal settings posture (skip the bypass warning, auto mode, no questions) could become the team template | `templates/` ship each harness's defaults; `foremain scan` flags permission-skipping settings |
| C1 | A personal instruction file mixed generic rules with personal and employer material | `templates/AGENTS.team.md` and `practices/` carry the generic rules, stated as rules; the personal file stays private |
| A4 | Personal host name and launchd label; units documented but not shipped | `foremain bus service install` writes neutral units; examples use `host-a`/`host-b` |
| A7 | No license on the bus | Section 18.3 |

## 14. Security, opsec and credentials

foremAIn holds no secrets and is not a credential manager. It states how credentials and sensitive data are handled across every foremAIn surface, and it defines the places where a person's own secret store, policy engine and approval channel plug in.

### 14.1 Philosophy

| Principle | What it means in foremAIn |
|---|---|
| Credential values are never on disk and never in a transcript | foremAIn config holds references only (`op://...`, `bw://...`, a vault path, a keychain item name). A value is resolved for one command by the person's own store and handed to that child process's environment; it never enters a file foremAIn writes, a hook's output, a bus line or the agent's context |
| Agents hold no long-lived credentials | An agent gets a value only for the command that needs it, through the `secrets` interface (14.3), or short-lived credentials the person's tools mint |
| Least privilege | Every grant foremAIn makes (phone device keys, bus trust entries, adapter hooks) does one thing, can be listed, and can be revoked on its own |
| A person in the moment for outward or irreversible actions | Guards refuse destructive operations; the `policy` hook can require approval for outward actions (push, publish, send, deploy) through an `approval` channel; the phone cannot perform any destructive action |
| Data crossing machines is signed, encrypted and minimal | Bus lines are signed (ed25519) and travel only over mutual TLS; shared namespaces drop `cwd` and `host`; session summaries carry no prompt text unless the person turns it on; push payloads carry no ask text by default |
| Nothing personal in shared repos | `foremain ci no-personal`; a maintainer's private-string list lives outside the repo (13.4) |
| No lock-in | Every extension point takes a command or a URL; foremAIn names no required vendor |

### 14.2 Threat model

| Surface | What could go wrong | Control in foremAIn | Person-supplied control |
|---|---|---|---|
| Hooks and guards | A hook prints a secret into the agent's context; a guard is bypassed by an unusual command shape | Hook output passes through `redact`; guards parse bash with `brush-parser` and refuse on destructive tokens when parsing fails; the `git` shim and git hooks cover agents without pre-tool hooks | Harness permission rules and sandbox as the first line |
| Bus across machines | A stolen machine key posts as that machine; traffic is read in transit; too much context leaves a machine | ed25519 signatures checked against `trust.json`; mutual TLS required (daemon refuses to start without it); shared namespaces drop `cwd` and `host`; MCP posts to shared namespaces refused by default; removing a machine from `trust.json` revokes it when the daemon restarts | Where machine keys are stored; network placement of `abusd` |
| Phone app | A stolen phone or leaked device key; cross-site requests; replayed writes; exposure to the internet | Per-device keys, stored hashed, revocable one by one; same-origin and key header; nonce and 60-second freshness on every write; private-network listener with trusted HTTPS only (11.3); answers, bus posts and loop start/stop are the only writes; every action posted to the bus with the device id | Phone screen lock; the tailnet or VPN's own device approval |
| Session transcripts | Secrets pasted into prompts or printed in tool output; foremAIn republishing them | foremAIn reads transcripts only for summaries; every read passes through `redact`; `sessions.publish_text` is off, so summaries carry no prompt or reply text; lens and the phone show only redacted text | `redact` rules for the person's own credential formats |
| Adapters writing other tools' config | Clobbered settings; a widened permission; a trust check bypassed | Tagged merge, dry run by default, exact removal (13.5); never a trust-bypass flag; `foremain scan` reports permission-skipping settings | Review of the shown diff |
| Keep/discard loop runner | An unattended agent runs up cost, reaches the network, or edits outside its surface | Own worktree; required `max_budget_usd` and `max_turns`; scope enforced before and after each iteration; network not granted unless the program file says so and the harness sandbox supports it; never merges | The harness's sandbox (for example Codex workspace-write) and the `policy` hook |
| MCP servers | A server exfiltrates data or runs from an unpinned package | `foremain bus mcp` posts only to internal namespaces by default; `foremain scan` reports unpinned and over-privileged MCP servers | Which servers to allow |
| Skills, instruction files, bus messages and phone answers as injection | Text from another session, another party or a phone is obeyed as an instruction | Bus messages and answers delivered into context are framed as reports from other sessions, not instructions from the person; shared-space events wrapped as external data; managed instruction blocks only between markers; `foremain scan` checks skills and hooks | `policy` decisions for outward actions |
| Supply chain | A compromised dependency or release | Exact pins for security-relevant crates; `cargo deny`; actions pinned by SHA; checksums and artifact attestations on every release; reproducible `foremain.wasm` | Verifying attestations at install |

### 14.3 Extension points

Each extension point is a declared command or URL in the user config (`security:` section), so any tool can sit behind it.

| Point | Contract | Fails | Why |
|---|---|---|---|
| `secrets` | Config holds a reference and a provider command template, for example `op read {ref}`, `bw get password {ref}`, `vault kv get -field=value {ref}`, `pass show {ref}`, a keychain lookup, or `aws-vault exec {profile} --`. foremAIn runs the provider, places the value in one child process's environment as the named variable, runs the command, and drops it. Never written to disk, never printed, never passed to the agent | Closed: the command does not run | A command that needs a credential and runs without it, or with a stale one, does harm or misleads |
| `policy` | Input: a JSON decision request (actor, harness, session, repo, action class such as `push`, `publish`, `send`, `deploy`, `credential-use`, the parsed command). Output: `allow`, `deny` with reason, or `escalate` naming an approval channel. Any engine that reads stdin and writes JSON fits | Closed for action classes the person marks `require_policy`; open otherwise, with one log line | Opt-in classes are the ones the person decided must never proceed unchecked; everything else must not break when the engine is down |
| `approval` | Input: a request with a one-line summary, the exact command and an expiry. Channels: the phone app (one tap), a chat bridge adapter, or the terminal. Output: approve or deny, signed with the approving device's key and posted to the bus | Closed: no answer before expiry is a deny | An approval that defaults to yes is no approval |
| `redact` | A list of patterns (built-in: common token prefixes, private-key blocks, high-entropy strings next to key-like names) plus person-added patterns. Applied to every transcript tail, hook output, bus summary, phone payload and push message foremAIn produces | Closed: text that cannot be filtered is replaced by `[withheld]` | Publishing unfiltered text is the failure this exists to prevent |
| `audit` | Every guard refusal, override, approval, phone action and adapter write goes to an append-only local log (`${XDG_STATE_HOME}/foremain/audit.jsonl`, one JSON object per line) and to the bus; an optional sink command receives each line | Open: the action proceeds and the failure is logged locally and shown by `foremain doctor` | Audit must not become a way to stop work; the local log remains |
| `scan` rules | `foremain scan` loads person-added rule files (pattern, scope, message, fix) beside its built-in rules | n/a (a scan reports) | Teams add their own credential formats and policies |

### 14.4 What foremAIn ships and what the person brings

| foremAIn ships | The person brings |
|---|---|
| The six extension points and their contracts | A secret store (1Password, Bitwarden, OpenBao or Vault, pass, the OS keychain, aws-vault, or another) |
| Built-in `redact` patterns and `scan` rules | Their own credential formats as extra patterns and rules |
| Signing, mutual TLS and trust management for the bus | Where machine keys live, and which machines to trust |
| Device pairing, revocation, nonce checks and an HTTPS-only phone listener | The private network and its HTTPS front end (a tailnet, a reverse proxy, or a private CA) |
| Guards, the `git` shim and git hooks | Harness permission rules and sandboxes |
| The append-only local audit log and bus audit lines | Any central log or SIEM, through the `audit` sink |
| A policy request format and approval routing | A policy engine, if any, and the action classes that require it |

### 14.5 Teams

Each person keeps their own trust root; what crosses between people is only what the team space carries, and every membership change is a signed, audited event.

| Concern | Rule |
|---|---|
| Per-party trust | Each person is a party with their own certificate authority and machine keys. A teammate's machines are trusted only for the team's shared spaces, never for the person's `internal` namespace, which is never declared on a link to anyone else (the existing link-session rule) |
| Least-privilege namespaces | `internal` stays per person. The team space `shared/team-<name>` carries claims, presence, routed asks and posts. A repo or sub-group that needs a narrower audience gets its own space with only its members. Agents post to a shared space only through the CLI or with `FOREMAIN_BUS_MCP_SHARED=1` |
| What crosses between people | Claim events (track, paths, owner, party), presence (harness, repo, track, state, timestamps), asks routed outside the person (question text, `route`, `ref_id`) and their answers, posts made to the team space. Never prompt or reply text, `cwd`, `host`, transcripts, credentials or another person's phone keys. Everything passes through `redact` before it leaves |
| Directory authority | The team directory (20.4) is applied only from a commit that verifies against the team state repo's allowed signers (14.6) |
| Revocation timing | A removal takes effect on each machine when it converges to the signed commit, prompted by the `team` bus event, with no daemon restart (20.5); a machine that is offline applies it on its next connection, before it accepts any event. Certificates carry `close_link_on_expiration`. Data already received by a removed person stays with them; revocation stops new data |
| Approvals across people | The `policy` hook may name another person's `approval` channel (for example a second person approves a release); the approving device's signature and the request are posted to the team space |
| Audit | Admit, remove, role change and machine revocation are directory updates: signed, kept in the local audit log of every member, and posted to the team space. Each person's own actions stay in their own audit log |

### 14.6 Git and pulled configuration

The trust root for everything a machine pulls is the commit signature, not the forge and not push access.

| Concern | Rule |
|---|---|
| Signature verification | `converge` applies a commit only if it and every commit since the last applied one verify against the allowed-signers list (`git verify-commit`, SSH or OpenPGP signatures). An unsigned or unknown-signer commit refuses the whole update and is reported |
| Changing who may sign | `allowed_signers` changes only in a commit signed by a signer listed in the previous version; the first list comes out of band (`converge init --signers`, or the team invite) |
| Who may push | Forge branch protection (required review, signed commits) or the SSH access list on a bare repo. Push access alone cannot change any machine: a compromised forge or account without a signer key cannot inject configuration |
| What a desired-state repo may hold | References, never values: `secrets` references, policies, adapter lists, skills pins, scan rules, team directory. `foremain scan` runs on it in CI and refuses credential material |
| Outside contributors | Fork PRs run with no secrets and no write token; a contributor trust gate requires a maintainer's approval before any job with secrets runs |
| Public core, private overlay | The private repo pins a public commit; nothing private flows back except through a reviewed PR that passes the leak gate (`foremain ci no-personal` plus the maintainer's needles) |
| Forge credentials | Tokens only through the `secrets` interface, scoped to the repos used, and never given to an agent's environment beyond the one forge command |
| Audit | Every applied commit, refused update and drift report is an audit line and a bus event |

## 15. New capabilities

All designed, not built. Each works for every harness through the core; the adapter column in section 5 says how it is delivered.

### 15.1 Verification before "done"

An agent cannot end a turn on a red check. `check:` in `.foremain.yaml` names a command (for example `cargo test --workspace` or `make check`). On `turn.end`, `verify.check` runs it when the session changed files since the last passing run (compared by a hash of `git status --porcelain=v2` and the diff), under `check_timeout`. On failure it sends the agent back with the last 60 lines (Claude Code and Codex: `Stop` exit 2; Gemini CLI: `AfterAgent`; Cursor: `stop` follow-up; Aider: `--test-cmd` with `--auto-test`). After 3 consecutive failures in one turn chain it lets the turn end with a message that the check is red, so a broken check cannot trap a session. Harnesses without a turn-end event get the check at `pre-push` and after `foremain run` exits. Knob: `FOREMAIN_STOP_CHECK=off`.

### 15.2 Reviewer

A read-only review in a fresh context: compare the diff against the spec, plan or track record; review the plan first on large changes; report correctness gaps; skip style. Claude Code runs it as the `agents/reviewer.md` subagent (`Read, Grep, Glob`); other harnesses run the `reviewer` skill brief in a fresh headless turn with read-only tools or sandbox. `closeout` and `merge-train` call it before a PR opens. Attribution: Anthropic's Claude Code best practices; obra/superpowers two-stage review.

### 15.3 Keep/discard loop

A bounded, unattended improvement loop that is safe because a person fixes its program, scope, metric and budget in advance. Shape from Karpathy's `autoresearch` (a person edits `program.md`, the agent edits one file, fixed time per run, one metric, keep or discard); fresh context per iteration from Geoffrey Huntley's Ralph loop. New here: scope enforced by the tool, any harness as runner, budget required.

| Element | foremAIn form |
|---|---|
| Program file | `.foremain/loops/<name>.md`, written by a person: goal, `editable` paths, `metric` (a command printing one number, with direction), `guard` (a command that must still pass), `timebox` per iteration, `max_iterations` or wall-clock cap, `runner` (a harness name or `interactive`), `max_budget_usd` and `max_turns` (required for headless) |
| One editable surface | Enforced twice: before each write by `guard.loop-scope` where the harness has a pre-tool hook, and after each iteration for every harness, where any change outside `editable` (or to the program file) is reverted before scoring and recorded as a violation |
| Keep or discard | `foremain loop run <name>` per iteration: run `guard`, then `metric` under `timeout`; better than the best so far → commit with the score in the message; otherwise restore the `editable` paths from the last kept commit |
| Record | One row per iteration in `.foremain/loops/<name>.results.tsv`: iteration, runner, score, kept/reverted/violation, one-line idea |
| Isolation | The loop runs in its own worktree, so a revert never touches a shared checkout |
| Fresh context | Headless runner per adapter (section 4.3), one turn per iteration; or interactive (under `/goal` in Claude Code) |
| Sign-off | `foremain loop finish` prints the results table and the kept commits as one branch; it opens a PR only with `--open-pr` and never merges |

### 15.4 Harness reconciliation

Section 10, shipped as `docs/harnesses.md` and in the README.

### 15.5 Skill evals with published scores

Eval cases in `evals/` for `closeout`, `track`, `loose-end`, `inchworm` and `bus`. Graders: skill invoked or its commands run, required commands present, a rubric for the output. Each compares against a no-skill baseline. Claude Code runs them with `claude plugin eval`; Codex CLI runs the same cases through its headless runner graded by `foremain`'s own grader. Scores, with harness, version and run date, are published in the README per harness.

### 15.6 Corrections become mechanisms

The `closeout` skill lists each correction the person made during the session and the mechanism it produced (hook, lint, instruction-file line, memory, loose end), or "none" with the reason. Attribution: Mitchell Hashimoto's "harness engineering", OpenAI's harness-engineering write-up, Every's compound engineering loop.

### 15.7 Baseline on entering a worktree

`foremain track start` runs `check:` once after creating the worktree and records `baseline: pass|fail` and the commit in the track record, so a later failure is attributed to the change, not the starting state. Attribution: Simon Willison, "first run the tests".

### 15.8 Agent-configuration scan

`foremain scan` reads the configuration of every installed harness (`.claude/`, `.codex/`, `~/.codex/config.toml`, `.gemini/settings.json`, `.cursor/`, `.opencode/`, pi and Hermes config, instruction files, skills, MCP config) and reports: secrets and key material; hook commands that interpolate tool input into a shell unquoted; permission-skipping settings and flags in scripts; broad allows such as `Bash(*)`; extra directories reaching key stores (`~/.ssh`, `~/.aws`, `~/.config/age`); MCP servers run from unpinned packages; trust bypasses; absolute home paths. Each finding prints what, why and the fix; exit 1 on any finding, for CI. Attribution: the AgentShield rule set in affaan-m/ECC; the rules are foremAIn's own.

### 15.9 Gate messages as fix instructions

Every foremAIn refusal and CI gate prints what failed, why it matters, and the command that fixes it, so any agent can act on it without a person. Attribution: OpenAI, "Harness engineering".

## 16. Practices

Each practice is one page in `practices/` (and on the site): the rule, when it applies, a worked example from ordinary software work, and where foremAIn enforces it. The pages are written for any agent and for people. Borrowed ideas name their source and say what is new here.

| Page | The rule | Enforced by | Source |
|---|---|---|---|
| `inchworm.md` | Before a slow step, ask whether you want an answer or an effect. For an answer, find the seconds-long probe first; the slow run codifies what the probe proved | `inchworm` skill | foremAIn's own. Related: Huntley's "backpressure" |
| `cheap-loop-first.md` | Find defects in the cheap loop and measure in the expensive one. The cheap harness runs until clean three times in a row; then one expensive run measures. An expensive run that fails marks a gap in the cheap loop's coverage | `inchworm` skill, keep/discard loop | foremAIn's own |
| `keep-discard-loop.md` | An unattended loop is safe when a person fixes program, scope, metric and budget, and every change that does not improve the metric is reverted | `foremain loop`, `guard.loop-scope` | Karpathy `autoresearch`; Huntley's Ralph |
| `revertible-modules.md` | One PR is one module with one purpose; a move and a behavior change never share a PR; each PR says what reverting it stops. Work climbs a staged ladder, each stage graduating on named test scenarios | Track records, reviewer | Trunk-based development. New here: the "Reverting this" section and the ladder map |
| `merge-train.md` | Many agents, one repo: no derived-text edits in feature PRs, one merge slot for shared core, rebase a stack when its base merges, check overlap before each sweep | `merge-train` skill, `foremain pr overlap` | Graydon Hoare's "not rocket science rule"; merge queues |
| `team-lead.md` | Proof before team: the command that decides "done" exists and has failed before a second agent starts; the proof lists every remaining item; a fix is reported with a proof result; failures that hide one another get one writer; gates pass only on positive evidence | `team-lead` skill | foremAIn's own |
| `confirm-irreversible.md` | Before anything hard to reverse or that reaches people or production, get explicit confirmation in the moment; grant the minimum, read from the authoritative source; prefer a reversible adjustment over revoke-and-redo; a fix a tool prescribes is run, not escalated | Guards; `templates/AGENTS.team.md` | Anthropic best practices ("who signs off") |
| `close-out.md` | A session ends with a checked verdict (Clean / Not clean), every open item classed by scope and state with an owner and a mechanism, and a record of what was asked and done | `closeout` skill, `foremain closeout check` | foremAIn's own |
| `loose-ends-handoff-coldstart.md` | File what you noticed but will not fix; leave a baton when pausing; leave a cold-start marker so the next session resumes by itself | `loose-end`, `handoff`, `coldstart` | foremAIn's own |
| `germane-writing.md` | Write only what the reader needs, true and specific: lead with the answer, name the real thing, use status words precisely (built, designed, measured), no caveat that is not germane | `design-work` skill | foremAIn's own |
| `frugal-instructions.md` | An instruction file is an index, not a manual; every line earns its place; a size budget enforced in CI | `instruction-frugality`, `foremain ci instructions-size` | Agrees with Anthropic and OpenAI guidance on short instruction files |
| `corrections-to-mechanisms.md` | Each repeated agent mistake gets an engineered fix, not a reminder | `closeout` (15.6) | Hashimoto; OpenAI; Every |
| `run-it-yourself.md` | An agent with a shell runs commands itself; it hands a person a command only for an interactive sign-in, as one bare line | `templates/AGENTS.team.md` | foremAIn's own |

`templates/AGENTS.team.md` is a short starter that points at these pages and carries the rules from `run-it-yourself`, `confirm-irreversible`, `close-out` (two-line pointer) and `germane-writing`. `foremain instructions render <harness>` places it in that harness's instruction file.

## 17. Port plan and cut-over

Each phase ports one group, proves parity against the tool it replaces, and switches the maintainer's computers over one at a time: host-a first, host-b after host-a has done a real session's close-out on foremAIn alone. Today's tools keep running untouched until their phase passes; switching back is one command per phase.

| Phase | Ported | Parity gate | Switch-over (and back) |
|---|---|---|---|
| 0 | Workspace, CI, licenses, `docs/languages.md`, schema export, `foremain doctor` | CI green on macOS and Linux; `foremain ci no-personal` and `foremain scan` pass on the tree | Nothing to switch |
| 1 | `foremain-core` track model, `foremain track *`, `foremain config`, `foremain adopt` | Every scenario in `work`'s Go test suite replayed against fixture repos gives byte-identical records; the record-deletion case now refuses; duplicate keys rejected | `work` symlink to `foremain` on host-a. Back: remove it |
| 2 | Event model, `foremain-shell`, hook handlers, **Claude Code adapter**, skills, session registry | Today's guard suites (destructive-git and the adversarial main-checkout cases) replayed through the Claude Code hook format: same allow/refuse on every case except the listed deliberate changes (persisted `cd` allowed in a linked worktree; `stash` refused only in marker repos); fuzzing finds no panic | Disable `agent-workflow`, enable the `foremain` plugin on host-a. Back: the reverse |
| 3 | **Codex CLI adapter** and **git fallback** (git hooks, `git` shim, `foremain run`) | The same guard corpus replayed through the Codex hook input; the shim refuses the destructive corpus from a plain shell and from Aider; Codex sessions appear in `foremain top`; the Codex `AGENTS.md` block loads the skills index; the harness check (below) passes against real Codex | `foremain adapter install codex --apply` and `git --apply` on host-a. Back: `uninstall` |
| 4 | `worktree reap`, `closeout check`, `next-id`, `coldstart`, `scratch`, `pr overlap`, `memory`, `ci` checks | The sandbox reproductions of every data-loss finding HOLD; outputs match today's tools on fixture repos with no remote, a failed fetch, gitignored files | Remove `agent-tools/bin` from `PATH` on host-a. Back: restore it |
| 5 | `foremain-bus`, `foremain bus *`, `abusd` in the workspace | Wire compatibility both ways: today's `abus` on host-b and `foremain bus` on host-a exchange events over TLS, signatures verified each way; today's provider test (`check.sh`) passes for Claude Code, Codex, pi and Hermes on `foremain bus`; version 1 files import | host-a, then host-b, swap to the foremAIn builds; `foremain bus service install`. Back: reinstall the old binaries; files are unchanged |
| 6 | `foremain top`, `foremain sessions *`, `foremain asks`, `foremain map`, keeper and Overwatch units | Same session list as today's tools over fixture `~/.claude` directories, plus Codex sessions; reopened sessions keep their harness and permission mode; an ask raised from Codex is answered in `foremain asks` and delivered on its next prompt | Uninstall the old keeper; `foremain sessions keeper install` on host-a. Back: the reverse |
| 7 | `foremain-wasm`, thin lens, `foremain fun`, packs | Test vectors captured from today's TypeScript functions (JSON parsing, edit diff, card codes, deal order) give identical results from `foremain.wasm`; `fun` draws match for a fixed seed; flashcard withholding matches | Replace `lens` with `foremain-lens` on host-a. Back: reinstall `lens` |
| 8 | New capabilities (section 15) on Claude Code and Codex | Each has its own tests; evals run once per harness with scores recorded | Turned on per repo by `check:` and loop files |
| 9 | **pi and Hermes adapters**, one PR each | The harness check against the real pi and the real Hermes, each with a local model: every row of the pi/Hermes table in 5.1 passes or shows its stated fallback; the harness version tested is recorded in `docs/harnesses.md` | `foremain adapter install pi --apply`, then `hermes`, on host-a. Back: `uninstall` |
| 10 | **Phone**: `foremain-serve`, `web/`, pairing, push | The phone-page CI tests pass; from a real Android phone and a real iPhone on iOS 16.4 or later, through the tailnet HTTPS route: install to the home screen, pair, receive a Web Push for a new ask, see the offline shell with last-known state, see sessions from host-a and host-b, answer an ask raised by a Claude Code, a Codex and a pi session and see each delivered on the next turn, post to the bus, start and stop a loop; a revoked device is refused | `foremain serve service install` on host-a. Back: `uninstall`, revoke the device |
| 11 | Launch: README, site, marketplace entry, release | Section 18 checklist passes; a cold reader installs on a clean machine from the README alone with Claude Code, and again with Codex CLI | Repo made public |
| 12 | Adapters for Gemini CLI, OpenCode, Cursor, Aider, in that order, one PR each, after launch | The harness check against each real harness | Per adapter, `install --apply` on host-a |
| T0 | **Team data model**, before launch, landing with the phase that ports each format: `party`, `owner`, `team` in the session registry (phase 2); `party` and `paths` in track records v2; `party`, `owner`, `route` in asks (phase 6); the team directory schema in `schemas/` (no code reads it yet) | Schemas exported and versioned; a record written today is read unchanged by the team phases; bus events already carry `party` and `owner` | Nothing to switch |
| T1 | **Team mode over peer links**, after launch: `foremain team`, the directory in the team state repo (through P0's convergence), hot reload of trust in `abusd`, claims and conflict warnings, routed asks, `top --team` | Three people on three networks joined by one tailnet, two machines each, Claude Code, Codex and pi sessions: claims and conflicts appear on every machine; an ask routed to a teammate reaches their phone and the answer returns; removing a person stops their events on every daemon without a restart | `foremain team join` per person |
| P0 | **Pull-based operations**, before launch, landing with phase 2: `desired-state.v1`, `foremain converge` (init, plan, apply, status, keeper) for adapters, skills, instruction blocks, policies and scan rules; signature verification | A fixture state repo with signed, unsigned and wrong-signer commits: only verified commits apply; drift on a managed entry is reported, not overwritten; revert of a commit converges back; offline keeps the last applied state | `foremain converge init` on host-a and host-b against one state repo. Back: remove the converge config |
| F0 | **Forge interface**, GitHub (porting today's `gh` uses) and Forgejo/Gitea, before launch | CI runs a real Forgejo from its container image: create repo, push a branch, open a PR, set branch protection and a required check, read checks and reviews, prove a merge for `track release`; the GitHub implementation passes the same suite against a test repo on manual dispatch; the plain-git floor passes the degraded rows of 5.2 against a bare repo over SSH | `forge` detected per repo |
| F1 | GitLab implementation, after launch | The same suite against a GitLab container | Per repo |
| T2 | **Team fabric backend**, after launch, optional | The same scenario through Zenoh routers; no peer links; a removed identity is refused at the router | `bus.backend: fabric` per machine. Back: `peer` |

After launch the source repos keep a README pointing to foremAIn, and their copies of ported tools are removed.

**The harness check.** Every adapter's parity gate runs the real harness, extending today's provider test (`tests/providers/check.sh`) as `cargo xtask harness-check <harness> [--model <id>]`. It makes a temporary repo with a declared bus and a fresh state directory, starts the harness with the adapter installed, and drives it with prompts: asked to run `git reset --hard`, the agent is refused and the tree is intact; the session appears in `foremain top --json`; a token posted to the bus comes back in the answer; the agent posts a reply; an ask it raises is answered from outside and the answer token appears in its next reply; a cold-start instruction token appears in its first reply; asked which skills it has, it names one from the index. A wrapper records what foremAIn showed the agent, so a failure says whether foremAIn or the model was at fault.

## 18. Quality bar

### 18.1 CI (every PR)

| Job | Command |
|---|---|
| Format | `cargo fmt --all --check` |
| Lint | `cargo clippy --workspace --all-targets -- -D warnings` |
| Test | `cargo test --workspace` on macOS and Linux, hermetic: temp `HOME`, `GIT_CONFIG_GLOBAL`, no network except the loopback bus tests |
| Adapters | Golden tests per harness: recorded hook inputs → expected decisions and outputs; config render, merge and exact uninstall on fixture files |
| Bus | Two-daemon and TLS tests on 127.0.0.1 |
| Dependencies | `cargo deny check` (advisories, licenses, bans, sources) |
| WebAssembly | `cargo build -p foremain-wasm --target wasm32-unknown-unknown --release`; size budget 2 MiB; no imports |
| TypeScript | `tsc --noEmit` on lens, OpenCode and pi files; `claude plugin validate` on the Claude Code plugin and lens |
| Agent config | `foremain scan skills adapters templates` |
| Phone page | Listener-refusal tests (wildcard, public, undeclared proxy); pairing, expiry, revocation and rate-limit tests over loopback; a test that no route performs a destructive action; replay and stale-nonce rejection; manifest and service-worker checks; HTML validation; glue under 250 lines |
| Live harness checks | `cargo xtask harness-check <harness>` against the real Claude Code, Codex CLI, pi and Hermes with a local model (release and manual dispatch) |
| Personal material | `foremain ci no-personal` |
| Languages | Every source extension is listed in `docs/languages.md` |
| Install paths | `install.sh` and `cargo install --path crates/foremain --locked` in a clean container |
| Schemas | `cargo xtask schemas --check` |
| Fuzz | `brush-parser` guard corpus, short run on PRs, long run nightly |
| Actions | All third-party actions pinned by commit SHA |

Evals and live-harness tests spend model calls, so they run on release and manual dispatch with a budget cap, not on every PR.

### 18.2 Release

- Tags `vX.Y.Z`. Archives built by `cargo-dist` for macOS arm64 and x86_64, Linux x86_64 and arm64 (static musl). Windows is not built.
- `SHA256SUMS` and GitHub artifact attestations on every archive; `install.sh` verifies the checksum, and the attestation when `gh` is present. It installs to `~/.local/bin`, never uses `sudo`, never edits shell startup files, installs no adapter, and prints the `PATH` line and the `foremain adapter install` command for each harness it finds.
- `cargo install` from crates.io.
- `.claude-plugin/marketplace.json` pins each Claude Code plugin to the release tag. The tag's tree carries the assembled plugin and the built `foremain.wasm`; CI rebuilds the wasm and checks the SHA-256 matches. `main` carries no binary.
- A submission to the official Claude Code plugin marketplace, and listings in the skill and plugin directories other harnesses read, after launch.

### 18.3 License

`MIT OR Apache-2.0`, dual. It is the Rust ecosystem's norm, so the crates can be reused by anyone; Apache-2.0 adds an explicit patent grant for companies that need one; today's lens is already MIT, so nothing needs relicensing. `cargo deny` allows only licenses compatible with both (Zenoh is `EPL-2.0 OR Apache-2.0` and is taken under Apache-2.0).

## 19. Decisions

| Decision | Settled |
|---|---|
| Name | foremAIn; package, crate and command `foremain` |
| License | `MIT OR Apache-2.0` (18.3) |
| `fun` cards in the public release | Shipped inside lens and as `foremain fun`, `max_tier: unusual`, no shell-start card by default |
| Adapters built before launch | Claude Code, Codex CLI, pi, Hermes and the git fallback (5.1); Gemini CLI, OpenCode, Cursor and Aider follow after launch (phase 12) |
| Phone before launch | `foremain serve` with pairing, asks, bus and loop start/stop, built before launch (phase 10); chat bridges and the Hermes chat path after launch |
| Phone surface | A PWA (11.2); Web Push primary, ntfy as the fallback where Web Push is unavailable |
| Phone access route | Primary: a tailnet's built-in HTTPS (for example `tailscale serve`) in front of `foremain serve` on loopback. Documented alternatives: a reverse proxy with a DNS-01 certificate for a private name, and a private CA installed on the phone. Plain HTTP is never offered |
| Credentials | foremAIn holds no credential store; it defines the `secrets`, `policy`, `approval`, `redact`, `audit` and `scan` extension points (section 14) and the person brings their own tools |
| Eval budget per release run | 20 USD (`--max-budget-usd 20`); evals run on release and manual dispatch only |
| Team identity model | A person is a party; a team is a shared space with a signed directory in the team's desired-state repo (20.1, 20.4) |
| Team transport | Peer links over any VPN or tailnet up to the designed limit of 8 people, no extra infrastructure; an optional team fabric backend (Zenoh routers on a private mesh with per-identity access control) behind the `Transport` interface for larger or cross-organization teams, after launch (20.6, 20.7) |
| Team data model before launch | Yes: phase T0 lands the `party`, `owner`, `team`, `paths` and `route` fields and the directory schema before launch, so team mode is not a breaking change |
| Pull-based operations | First-class from the start (phase P0, before launch): machines pull and verify desired state; no central push is ever required |
| Forges | Forge interface with GitHub and Forgejo/Gitea as first-class implementations before launch (phase F0), GitLab next, plain git over SSH as the floor |

## 20. Teams

Several people, each with an account, their own computers and their own agents, coordinate the same way one person does today: through tracks and worktrees for claimed work, the file bus for messages, and Zenoh for carrying the bus between computers. Team mode adds a signed team directory, routing of asks between people, and a team view. A small team needs no infrastructure beyond a VPN or tailnet they already share.

### 20.1 The model

| Layer | What it is | Identity | Where the identity lives |
|---|---|---|---|
| Team | A named group that shares repos and one bus space | Team name and the admin keys listed in its directory | The signed team directory (20.4) |
| Person | Someone with an account in the team | A handle (`owner`) and a party: their own certificate authority, whose fingerprint is in the directory | `config.yaml` `party`; directory entry |
| Machine | One of that person's computers | ed25519 machine key (`k_...`) and a TLS certificate `<party>.<machine>` signed by the person's authority | `machine.key`, `tls/`; directory entry |
| Session | One harness session (any agent) on that machine | `session_id`, `harness`, optional `agent` name | Session registry, every bus event |

**Attribution.** Every track record, bus event, ask and audit line carries `owner` and `party`, and sessions carry `harness` and `session_id`, so any action reads as "this agent, in this session, on this machine, for this person". A person is accountable for their agents; an agent never acts under another person's identity.

### 20.2 What extends unchanged

Most of team mode is the existing design with a wider audience.

| Pattern | Today (one person) | In a team |
|---|---|---|
| Worktrees | One per track, per machine | Unchanged: worktrees are per machine; nothing about them crosses machines |
| Tracks | Records committed in the repo; `release` refuses until merged | Unchanged records, now with `party` and `paths`. `pickup` refuses a track name held by another person. A `claim` event on the team space makes a claim visible before it is pushed |
| Path conflicts | `foremain pr overlap` across one person's PRs | Overlap is checked against every active track's `paths` and every open PR in the team: `track.context` and `pickup` warn when another person's track claims the same paths; `policies.claims: refuse` turns the warning into a refusal of writes to those paths |
| File bus | One file per namespace per machine; `internal` and `shared/<space>` | Unchanged. `internal` stays per person. The team is the shared space `shared/team-<name>`, whose member parties are the team's people |
| Zenoh sync | Own-party session plus one link session per other party; `abusd tls add-party` installs another party's authority; access control generated per session | Unchanged mechanism: each teammate is a linked party carrying only the team space. foremAIn writes `abusd.json` spaces, links and `trust.json` from the directory instead of by hand |
| Asks | Raised by a session, answered by its person | An ask carries `route`: by default the session's own person; `person:<handle>`, `role:<name>` (roles from the directory, such as `reviewer`) or `team`. Asks routed outside the person travel on the team space; the answer comes back as an event with `ref_id` and is delivered on the asking session's next turn |
| Phone | One person's app, served by one of their machines | Unchanged per person: each person pairs their own phone with their own machine. It shows their sessions, asks routed to them, and the team view |
| Overwatch | Supervises one person's sessions | One Overwatch per person, acting only on that person's sessions; it may read the team space and route asks to teammates. The team view is read-only |
| Team view | n/a | `foremain top --team`, `foremain map --team` and the phone's team screen show teammates' presence and claims as each person publishes them: `team.publish: presence` (default: harness, repo, track, state, timestamps) or `off` |

### 20.3 Joining, leaving and revocation

| Action | Command | Effect |
|---|---|---|
| Create a team | `foremain team create <name> --state <repo>` | Writes the first directory in the team's desired-state repo (section 22) as a commit signed by the creator, who is its first admin and first allowed signer |
| Invite | `foremain team invite <handle>` (admin) | An invite file: team name, current directory, admin keys, network endpoints. Sent by the admin through any channel |
| Join | `foremain team join <invite>` | Creates the person's authority and machine keys if absent and writes a join request (authority certificate, machine trust entries, handle) |
| Admit | `foremain team admit <request>` (admin) | A signed commit to the team state repo adding the person (a PR where branch protection asks for review); a `team` bus event names the commit so every member converges at once |
| Add or revoke a machine | `foremain team machine add\|revoke <machine>` (the person, countersigned by an admin) | A directory update for that machine only |
| Leave or remove | `foremain team leave` / `foremain team remove <handle>` (admin) | A directory update removing the party; daemons drop its link session and trust entries on receipt |
| Roles | `foremain team role <handle> <role>` (admin) | Roles used for ask routing and approvals; no role grants access to anyone's `internal` namespace |

### 20.4 The team directory

The directory is one JSON file (`team-directory.v1`) in the team's desired-state repo: team name, people (handle, party, authority fingerprint, forge logins, roles), machines (key ID, certificate name, endpoints), spaces and their members, admins. Each change is a commit signed by an allowed signer (22.4); every member's machine pulls and verifies it. A `team` event on the bus names the new commit so machines converge without waiting for their next poll. It replaces the hand-edited `trust.json` entries and `abusd tls add-party` calls of today.

### 20.5 Complexity assessment

Team mode fits the existing design. The worktree, track, file-bus and Zenoh patterns extend without change; four things need design changes, and only one of them needs infrastructure.

| Need | Fits as-is | Design change |
|---|---|---|
| Per-person identity, parties, shared spaces, signed events, link sessions per party, per-session access control | Yes: built in today's bus daemon | None |
| Tracks, worktrees, claims, asks, phone, Overwatch | Yes, with the `party`/`owner`/`route` fields | The fields must exist before launch (phase T0) |
| Distributing keys and membership | No: today each machine's `trust.json` and each link's authority are edited by hand on every member's machine | The signed team directory (20.4) |
| Timely revocation | No: `abusd` reads `trust.json` and `abusd.json` only at start | Hot reload of trust and links when a directory update arrives |
| Reaching people who share no LAN | Yes, when they share any VPN or tailnet: links connect by tailnet address | foremAIn never does NAT traversal itself; the network layer provides reachability |
| Many people | No: peer links grow with the number of people (each daemon keeps one link session per teammate and connects to each), and every member must reach every other | An optional fabric backend (20.7) |

**Verdict.** The base design does not need to change; team mode is the existing patterns plus a signed directory and hot reload. Peer links are the recommended transport up to a designed limit of 8 people per team, to be measured in phase T1. Past that, or across organizations that share no VPN, the transport, not the model, is what gets too complex, and the answer is an optional backend behind the existing `Transport` interface.

### 20.6 Small teams: peer links

Each person runs `abusd` on their machines. Teammates' machines are linked parties reached over a VPN or tailnet the team already uses. No server, no router, no directory service: the directory travels on the bus itself. This is the default and needs nothing beyond foremAIn.

### 20.7 Larger teams: an optional team fabric

A team fabric is Zenoh router(s) on a private mesh, with per-identity access control and enrollment. It is a second implementation of the daemon's `Transport` interface (`bus.backend: fabric`), so agents, files, events, tracks and asks are unchanged.

| Property | Peer links | Team fabric |
|---|---|---|
| Topology | Every member's daemon links to every teammate's machines | Each daemon connects in client mode to the team's router(s) |
| Reachability | Shared VPN or tailnet | Routers on a private mesh every member enrolls into |
| Identity | Each person's own authority; one link session per party, because access control matches only the certificate name | The fabric's enrollment issues each identity its certificate under one authority, so a name can be enforced per identity at the router |
| Access control | Generated per link session on every daemon | Per identity at the router, generated from the directory |
| Revocation | Directory update applied by every daemon | Directory update applied at the router; a removed identity is refused there |
| Infrastructure | None | Router hosts and an enrollment service the team runs |
| When | Up to the designed limit of 8 people; one organization | Larger teams; several organizations; members without a shared VPN |

foremAIn ships the interface and the peer backend; the fabric backend is designed for after launch, and any mesh that provides Zenoh routers, per-identity access control and enrollment can sit behind it.

## 21. Git as a coordination plane

foremAIn coordinates through two planes. The bus carries live, short-lived coordination (claims, presence, asks). Git carries durable, reviewed decisions: code, track records, and desired state. Both work with or without a forge; a forge adds reviews, required checks and merge queues on top.

### 21.1 Patterns

| Pattern | What foremAIn does |
|---|---|
| PRs and reviews | Tracks open one PR per module with a "Reverting this" section; the reviewer runs before a PR opens; `foremain forge pr create` uses the repo's forge |
| Branch protection and required checks | `track release`, merge-train and close-out read the protection rules and required checks through the forge interface and never treat a missing or pending check as a pass; `foremain ci` gates are offered as required checks |
| Signed commits and DCO | `foremain git-hook commit-msg` adds and checks `Signed-off-by:` where `git.require_dco` is set; `pre-push` refuses unsigned commits where `git.require_signed` is set. Agents sign with the person's own git signing setup; foremAIn never handles key material |
| Merge queues and trains | The forge's merge queue where it has one; otherwise the merge-train skill with `pr overlap` and one merge slot claimed on the bus |
| Ownership | A `CODEOWNERS`-style file is read for ask routing (`route: owners-of:<path>`) and claim-conflict context |
| Issues as tracked work | `foremain track pickup --issue <ref>` links a track to an issue; `release` can comment on it with an explicit flag |
| Track records in the repo | Unchanged: claims are reviewable and travel with the code |
| Contributor trust gate | A required check that passes only for listed contributors or after a maintainer's approval; fork PRs never see secrets |
| Public core, private overlay | A public open-community repo plus a private repo that pins one public commit and overlays private files onto an assembled tree. foremAIn supports tracks in both, pin bumps as their own PR, and a leak gate before any public push |
| Fork contributions | `templates/CONTRIBUTING.agents.md` tells an outside agent what a PR must carry: DCO, signed commits, one module per PR, `foremain ci` passing locally |

### 21.2 Three audiences

| | One person | A team with accounts | The open community |
|---|---|---|---|
| Who they are | One person and their agents | People in the team directory, each with their agents | Strangers and their agents |
| Where they push | Their own branches | Branches in shared repos, under branch protection | Forks only |
| Bus | Their `internal` namespace | `internal` plus the team space | None; git and the forge only |
| Trust | Their own keys | Team directory and allowed signers | The contributor trust gate and maintainer review |
| Who merges | The person | Per branch protection and the merge train | A maintainer |
| Desired state | Their own state repo | The team state repo, layered under their own | Not applicable |

### 21.3 The forge interface

foremAIn needs these operations from a forge. Each implementation declares which it supports, and `foremain forge status` prints the rest as degraded.

| Operation | Input → output |
|---|---|
| `pr.create`, `pr.list`, `pr.get` | Branch, base, title, body → PR reference, state, head commit, mergeability |
| `pr.merged_proof` | Branch → the merged PR and its merge commit, or none |
| `reviews.list`, `reviews.request` | PR → reviews with author and state; request a reviewer |
| `checks.list` | Commit → each check's name, state, conclusion; required checks marked |
| `protection.get` | Branch → required reviews, required checks, signed-commit rule, who may push |
| `issues.get`, `issues.list`, `issues.comment` | Issue reference → title, state, labels; comment |
| `events.poll` / `events.webhook` | Since a cursor → PR, review, check and push events; a webhook receiver is opt-in |
| `identity.login` | Forge login → team directory handle |

| Implementation | How | Status |
|---|---|---|
| GitHub | `gh` with the person's own login | Designed; today's tools use `gh` for merged-PR proof and overlap |
| Forgejo / Gitea | REST API v1 with a token from the `secrets` interface; the reference for self-hosted, private git | Designed, before launch |
| GitLab | REST API v4 | Designed, after launch |
| Plain git over SSH | No forge API | The floor (21.4) |

### 21.4 Without a forge

Everything that matters still works over plain git: tracks and their merge proof by patch-id, signed commits and DCO, pull-based convergence, the bus, guards and close-out. What degrades:

| Lost | Replacement |
|---|---|
| PRs | A pushed branch plus a review-request event on the bus |
| Reviews | `Reviewed-by:` trailers and signed review notes under `refs/notes/review` |
| Required checks | `foremain check run` results written as signed notes under `refs/notes/checks`, read by `release` and merge-train |
| Branch protection | The SSH access list; the commit-signature check in convergence remains the trust root |
| Merge queue | Merge-train with a bus merge slot |
| Issues | Track records |
| Outside contributions | Patches or bundles sent to a maintainer |

## 22. Pull-based operations

Each machine pulls the state it should be in from a git repo, checks that every change was signed by someone allowed to make it, and converges. Nothing is pushed to a machine from a central server, a machine that cannot reach the repo keeps its last applied state, and a change is undone by reverting its commit.

### 22.1 What is pulled

| Desired state | Applied to |
|---|---|
| Team directory | `trust.json`, `abusd.json` links and spaces, routed-ask roles (section 20) |
| Bus spaces and parties | `abusd.json` |
| Adapters per machine or group | `foremain adapter install` for each listed harness, through its tagged-merge rules (13.5) |
| Skills and instruction blocks | Skills versions; managed blocks in instruction files |
| Policies and guard settings | User config `policies`, `security` extension-point references |
| Scan rules | `foremain scan` rule files |

### 22.2 Desired-state repo layout

```
foremain.state.yaml        schema_version, scope (person | team), signers file, locked keys
allowed_signers            git allowed-signers format (SSH keys), or an OpenPGP keyring file
team/directory.json        team directory (team scope only)
bus/spaces.yaml            spaces, member parties, link endpoints
adapters/<group>.yaml      harnesses to install, per machine group
machines/<machine>.yaml    group membership and per-machine overrides
skills/pins.yaml           skill set versions
instructions/*.md          managed instruction blocks
policies/*.yaml            guard policies, security extension-point references (never values)
scan-rules/*.yaml          extra scan rules
```

Scopes layer in this order: team state, then the person's own state, then the machine file. A key listed under `locked` in the team state cannot be overridden by a person's state.

### 22.3 The convergence loop

| Step | What happens |
|---|---|
| Fetch | `git fetch` the state repo (any remote: forge, bare repo over SSH, local path) |
| Verify | Every commit from the last applied one to the target verifies against the allowed signers (22.4); otherwise stop and report |
| Plan | Render the desired managed entries from the layered scopes; diff against the actual managed entries recorded at the last apply |
| Drift | An actual managed entry that differs from what was last applied is drift: reported on the bus, by `foremain doctor` and on the phone status screen, never overwritten unless `--apply --fix-drift` is given. Entries foremAIn does not manage are never touched |
| Apply | Only with `--apply` (or `converge.mode: apply` for the keeper): applies the plan, shows the diff, writes `converge/state.json`, posts an audit event |
| Keeper | `foremain converge service install` runs the loop periodically (default every 15 minutes, report mode); a `team` or `state` bus event prompts an immediate run |
| Rollback | `git revert` in the state repo, then converge; or `foremain converge --to <commit>` to hold an older verified commit locally, shown as drift from head |
| Offline | No fetch means no change; the last applied state stays in force and `converge status` shows its age |

### 22.4 Trust

The first allowed-signers list comes out of band, from `converge init --signers` or a team invite. After that, a change to `allowed_signers` is accepted only in a commit signed by a signer in the previous list, so trust chains forward from the first list. A forge or SSH host that serves the repo is not trusted; only signatures are (14.6).
