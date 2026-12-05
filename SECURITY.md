# Security policy

## Reporting a vulnerability

Report it privately through GitHub: on this repository's **Security** tab, choose **Report a vulnerability**. The report reaches the maintainers only. Do not open a public issue, pull request or discussion for it.

Include what you can of:

- the version (`foremain --version`) or commit, and the platform;
- the component (see the scope below) and the steps or input that show the problem;
- what an attacker gains, and anything you know about who is exposed.

The maintainers answer in the report's private thread, agree with you when the advisory is published, and credit you in it unless you ask them not to.

## Supported versions

foremAIn is at 0.x. Only the latest release gets security fixes; a fix ships as a new release, never as a patch to an older one.

| Version | Supported |
|---|---|
| Latest 0.x release | Yes |
| Any earlier release | No: upgrade to the latest |

## Scope

In scope: the code in this repository and the release archives built from it.

| Component | Examples of what to report |
|---|---|
| `foremain` binary: guards, hooks, adapters, tracks, the `git` shim | A command shape that slips past a guard; a hook that prints a secret into an agent's context; an adapter that widens a harness's permissions or bypasses its trust check |
| `abusd` and the agent bus | A forged or unsigned line accepted; a connection accepted without mutual TLS; `cwd`, `host` or other context leaking into a shared namespace |
| `foremain serve` (the phone page) | A write without a paired device key, a valid origin, a fresh nonce or time; a destructive action reachable from the page; a listener on a public address |
| Redaction and transcripts | Text that should be withheld reaching a summary, a bus line, the phone or a push message |
| `foremain.wasm` and the lens plugin | The module importing anything from its host, or the plugin making calls it says it does not make |
| `install.sh`, release archives, the npm runner | An install that skips the checksum, writes outside `~/.local/bin`, edits shell startup files or uses `sudo` |
| Workflows in `.github/` | A workflow that runs pull request code with secrets or on a self-hosted machine, or an action not pinned by commit SHA |

Out of scope:

- The harnesses foremAIn plugs into (Claude Code, Codex CLI, Gemini CLI, Antigravity, pi, Hermes), and the tools a person brings: their secret store, policy engine, VPN or tailnet, forge. Report those to their own projects.
- An agent or person that already runs code as the same user. foremAIn's guards make honest mistakes hard; they are not a sandbox, and a harness's own permission rules and sandbox come first (design section 14.2).
- Findings that need a stolen, unlocked device or a machine key the attacker already holds, beyond what revoking that device or key should stop.

The threat model is in [docs/design.md](docs/design.md), section 14.2; for use by more than one person, section 39, with each control's test and status on the [evidence page](https://dfarrel1.github.io/foremain/security/).
