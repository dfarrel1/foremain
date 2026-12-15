# Agent accounts and subscriptions

An agent account is your sign-in to an agent tool: Claude Code, Codex CLI, Gemini CLI, Antigravity, pi or Hermes. foremAIn has no account of its own and makes no model calls by default; each tool brings its own sign-in. Start with one flat-rate subscription signed in on one machine. Use subscriptions, not metered API keys: a subscription has a ceiling you have already paid for, and an API key has none, so a loop or a leaked key spends real money. The worst an agent can do with a subscription sign-in is use up that plan's usage until it resets, and foremAIn never buys more.

## What you can skip

| Stage | Accounts | Skip it until |
|---|---|---|
| 1 | One subscription for the tool you already use | Never |
| 2 | A second tool (for example Codex CLI beside Claude Code), each with its own subscription | You want a second model's view, or a review by a different model |
| 3 | Several accounts of one tool, and moving sessions between them at a usage limit | One account's weekly limit regularly stops your work |
| Local models | pi or Hermes against a local model server (for example Ollama): no account at all | You have a machine with enough memory and want free, private, slower runs |

## What each tool needs

| Tool | Sign in | Where the sign-in is kept |
|---|---|---|
| Claude Code | `claude`, then `/login` with a Claude subscription | macOS keychain, one item per config directory; on Linux `.credentials.json` in the config directory |
| Codex CLI | `codex login` with a ChatGPT plan | `~/.codex/auth.json` |
| Gemini CLI, Antigravity | Sign in with a Google account when the tool asks | The tool's config directory under your home |
| pi, Hermes | An account with a provider, or none when pointed at a local model | The tool's config directory |

Then keep metered keys out of the shell your agents run in. When `ANTHROPIC_API_KEY`, `OPENAI_API_KEY` or `GEMINI_API_KEY` is set, a tool may bill that API account instead of your plan. Check with the tool's status command (`/status` in Claude Code) that it reports your subscription.

## Several accounts and usage limits

Each subscription has usage limits per window (for example per five hours and per week). With several accounts you keep working when one is full. Each account must be a subscription paid for by you or your organization; read the provider's terms on account use before you run several.

| Step | Do |
|---|---|
| 1 | Keep each account in its own config directory: `foremain sessions accounts add <name>` makes `~/.claude-acct-<name>` and starts Claude Code in it; sign in there once with `/login`, then quit |
| 2 | Start or resume a session under an account: `CLAUDE_CONFIG_DIR=~/.claude-acct-<name> claude --resume <session id>` |
| 3 | `foremain sessions keeper install --apply`: when a session stops at a limit, the keeper ends it and resumes the same session under the account with the most room below 90 percent (written, design 31.3) |

On macOS, Claude Code keeps a separate keychain item for each config directory, so the keeper switches accounts there the same way once `capacity.sign_in: per-directory` is in `config.yaml`, for sessions started with flags only. The keeper reads a session's command line from `ps` on macOS, where a value with a space cannot be told from the next word, so it moves a session only when every word after `claude` is `--flag` or `--flag=value`; a session started with a prompt or a separate flag value (`claude --model opus "fix the build"`) is not moved, and you are asked instead. Write `--model=opus` to keep a session movable. `foremain sessions accounts keychain` lists those items by name (never a secret) and prints the setting that matches this Mac. Without the setting, macOS is treated as one shared sign-in: the keeper asks you once per full account to sign in to another, then sends each stopped session a continue message.

The keeper sends a stopped session only Escape, Enter, `/exit`, the resume command (with the flags the session was started with) and a fixed continue text, plus the arrows that answer the four dialogs a move between accounts shows: folder trust for the session's own folder, copy to the new account, its confirmation, and Stay when background work is running (the move then waits). `capacity::keys_are_free` refuses any keystroke that picks a menu option or text naming credits, funds, upgrades or purchases, and a dialog whose text names any of them is not answered, so it can never accept a paid add-on. A move that does not reach the prompt is put back on the old account and you are asked once. Each account directory must link `projects/` to the same directory as the others, or a resume there cannot find the session.

## GitHub identities

Several GitHub identities on one machine (your own account, an organization, a client) are set up by folder, not by switching: see [github.md](github.md#several-owners-and-identities-on-one-machine), after [MULTI-GIT-USERS.md](https://github.com/dfarrel1/dots/blob/main/MULTI-GIT-USERS.md) in the dots repository.

## Least privilege

| Grant | Why |
|---|---|
| A subscription sign-in, not an API key | Spending is capped by the plan |
| One sign-in per machine, made on that machine | Sign one machine out without the others. A copied sign-in shares its refresh token: signing out either copy signs out both |
| No organization admin role on the account agents use | The CLI cannot change billing or members anyway; the account should not be able to either |
| Headless loops only with `max_budget_usd` and `max_turns` in the program file | foremAIn refuses an unattended loop without both |

## Rotate and revoke

| Event | Do |
|---|---|
| A machine is lost | Change the account password and end its sessions from the provider's account settings where it offers that; delete the machine's config directory if you get it back |
| An account is no longer used | Sign out (`/logout`), delete its `~/.claude-acct-<name>` directory, cancel the subscription |
| You suspect a sign-in was copied | Sign out everywhere and sign in again on each machine |

## The risk, and why it is acceptable

**What an agent can do with a sign-in:** use the plan's usage: run more turns, start helper agents, read and edit files the session can reach.

**What it cannot do:** spend beyond the plan, change billing, add paid usage (the keeper refuses those keys), or use an account signed in on a different machine.

**What limits it:** the plan's own limits; foremAIn refuses headless loops without a budget; reopened sessions keep their original permission mode and never gain `--dangerously-skip-permissions` unless you pass `--skip-permissions`; `foremain top` shows every session on every machine, so an unexpected one is visible.

**What is left to you:** the permission mode you run each tool in. Running with permission prompts off is faster and gives the agent your user's full reach on that machine; foremAIn's guards and the narrow tokens on the machine are what then stand between a mistake and damage.
