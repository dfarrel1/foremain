# Setting foremAIn up for real

foremAIn is a single binary with no accounts, no servers and no credential store of its own. Everything it works with comes from you: the computers your agents run on, your sign-ins to the agent tools, your GitHub access, your password manager, and the private network between your machines. This folder covers each of those: what it is, the smallest setup that works, the exact steps, the least access to grant, where each secret lives, how to rotate and revoke it, and why the risk of handing it to an agent is acceptable.

The project page summarizes the same material: [foremAIn setup](https://dfarrel1.github.io/foremain/setup/).

## Your first day: one machine, under an hour

This setup gives you guards, tracks, worktrees and the session view on the computer you already use. It needs no cloud, no second machine and no new account.

| Step | Do | Check |
|---|---|---|
| 1 | Install foremAIn: `curl -fsSL https://raw.githubusercontent.com/dfarrel1/foremain/main/install.sh \| sh` ([docs/install.md](../install.md)) | `foremain --version` prints `foremain 0.1.0` or later |
| 2 | `foremain doctor`, and fix every `FAIL` line with the `fix:` it prints | No `FAIL` lines |
| 3 | Use the agent tool you already have, signed in with its subscription. Unset any metered API key in that shell (`ANTHROPIC_API_KEY`, `OPENAI_API_KEY`, `GEMINI_API_KEY`) | The tool's own status command shows your plan, not an API key |
| 4 | Wire foremAIn into it. Claude Code: `/plugin marketplace add dfarrel1/foremain`, then `/plugin install foremain@foremain`. Codex CLI: `foremain adapter install codex --apply`, then approve the hooks with `/hooks` in `codex`. Gemini CLI, Antigravity, pi, Hermes: `foremain adapter install <name> --apply`. Plain git and any other agent: `foremain adapter install git --apply`. Without `--apply` you see the change and nothing is written | `foremain adapter status <name>` |
| 5 | In the repository: `foremain adopt`, then commit `.foremain.yaml` and `.gitignore` | Ask the agent to run `git reset --hard`; foremAIn refuses it and says what to do instead |
| 6 | Make a fine-grained GitHub token for that one repository, 30 days, Contents and Pull requests read and write, and give it to `gh` from your password manager ([github.md](github.md)) | `gh auth status` |
| 7 | Start a piece of work: `foremain track start <name>` | `foremain top` shows the session |

Everything foremAIn can do that spends money, starts sessions, opens network connections, deletes data or changes another tool's config is off until you turn it on (design 13.1). Day one turns none of it on.

## When you need more

Add each piece when you have the reason in the right column, and not before.

| Area | Page | Add it when |
|---|---|---|
| Machines | [machines.md](machines.md) | Sessions must keep running with your laptop closed, or one machine is full |
| Agent accounts and subscriptions | [agent-accounts.md](agent-accounts.md) | One account's usage limit stops your work, or you want a second agent tool |
| GitHub | [github.md](github.md) | More repositories or owners; branch protection before agents open real pull requests; self-hosted CI runners |
| Password manager | [secrets.md](secrets.md) | From day one for the GitHub token; a service account when a machine must restart work while you are away |
| Private network and the bus | [network-and-bus.md](network-and-bus.md) | A second machine |
| Telemetry | [telemetry.md](telemetry.md) | You want to know where tokens and hours go |
| The services you run | [services.md](services.md) | Every long-running service beside foremAIn, one section each: the bus daemon, telemetry, session restore, account rotation, scheduled reviews and watchers, the long-job relay and build hosts, the CI runner pool, a shared inbox folder, the specialist browser, a self-hosted forge |
| Working with other people | [team.md](team.md) | A second person joins: a dedicated OS user or VM per person for agent work, the team's organization on GitHub or Forgejo, and an organization plan for each agent tool |
| Phone page, specialist tools, desired-state repo, team mode | [optional.md](optional.md) | You want to answer agents from your phone, use a non-coding AI tool, keep several machines alike, or work with other people |

## How the risk is kept small

Giving an agent a token feels like giving a stranger a key. The arrangement in these pages keeps three properties, and each page shows how its credential keeps them:

1. **Every credential is narrow.** It reaches listed repositories, one vault, one machine or one phone, and it expires or can be revoked on its own without touching the others.
2. **The irreversible step stays with a person.** An agent can propose: push a branch, open a pull request, raise an ask. Merging to main, deleting work, paying for anything and connecting a new machine take your action.
3. **Secrets stay in stores, not in files.** Secrets are read from your password manager for one command and never written to a file you or an agent makes, a transcript or the bus. The only values at rest are in tools' own credential stores (`gh`, the agent tools) and, if you choose, one read-only restore token; each holds one narrow credential.

What foremAIn itself contributes, and its status in this release (status words as in [docs/design.md](../design.md): built, written, designed):

| Control | What it limits | Status |
|---|---|---|
| Guards in every harness's pre-tool hook, git hooks and a `git` shim | Refuse `git reset --hard`, force-push without lease, `git branch -D`, `git clean -f`, discarding checkouts, `rm -rf .git`, forced worktree removal, and edits in the shared main checkout; each refusal says the safe alternative | Built |
| One worktree and branch per track | An agent's edits stay on its own branch; main is never edited in place | Built |
| Default-off for anything that spends, connects, deletes or rewrites config | Adapter installs, worktree reaping, the bus daemon, the phone server and the convergence keeper all show a dry run until you add `--apply` | Built |
| Local audit log | Every guard refusal is a line in `${XDG_STATE_HOME}/foremain/audit.jsonl`; every phone action in `serve/actions.log` and on the bus | Built (refusals), written (phone) |
| Signed bus over mutual TLS | A message from a machine you did not sign for is refused; nothing travels unencrypted | Built |
| No credential store | foremAIn holds references, never values; a stolen foremAIn config holds nothing to steal | Built (by absence) |
| Redaction of bus messages, phone output and push notifications | Common token shapes are replaced before text leaves a machine | Written, on main after v0.1.0 |
| `secrets`, `policy` and `approval` extension points | Plug your secret store and an approval step into outward actions | Designed; today you wrap commands yourself ([secrets.md](secrets.md)) |

Guards stop accidents and confused agents. They are not a sandbox against a hostile one: an agent that can run shell commands can do what your user account can do. That is why the credentials on each machine are narrow, and why the controls that matter most sit outside the machine, on GitHub (branch protection) and in your password manager (what is in the agent vault).
