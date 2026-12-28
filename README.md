<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/readme/wordmark-dark.webp">
    <img src="docs/readme/wordmark-light.webp" alt="foremAIn: an inchworm in a hard hat, holding a wrench, beside the name" width="480">
  </picture>
</p>

<p align="center"><strong>Run many coding agents across people and computers, with a person in charge and security built in.</strong></p>

<p align="center">Destructive git is refused before it runs (<a href="crates/foremain/tests/parity_guards.rs">guard tests</a>); every link between machines requires mutual TLS (<a href="crates/abusd/tests/tls.rs#L29">test</a>); every message is signed, and a forged or tampered one is refused (<a href="https://github.com/dfarrel1/foremain/blob/main/crates/abusd/tests/tls.rs#L790">test</a>); a fresh install turns nothing on (<a href="crates/foremain/tests/secure_defaults.rs#L31">test</a>); a removed member is refused on every machine without a restart (<a href="crates/foremain/tests/team_e2e.rs#L860">test</a>). <a href="https://dfarrel1.github.io/foremain/security/">Security evidence</a>: <span data-security-count>18 of 18</span> controls met, each with a passing test.</p>

<p align="center">
  <a href="https://github.com/dfarrel1/foremain/actions/workflows/ci.yml"><img alt="CI" src="https://img.shields.io/github/actions/workflow/status/dfarrel1/foremain/ci.yml?branch=main&label=ci"></a><!-- no-personal: allow (badge service) -->
  <a href="https://github.com/dfarrel1/foremain/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/dfarrel1/foremain?label=release"></a><!-- no-personal: allow (badge service) -->
  <a href="#license"><img alt="License: MIT or Apache-2.0" src="https://img.shields.io/badge/license-MIT%20or%20Apache--2.0-blue"></a><!-- no-personal: allow (badge service) -->
  <a href="#install"><img alt="Claude Code plugin" src="https://img.shields.io/badge/Claude%20Code-plugin-d97757"></a><!-- no-personal: allow (badge service) -->
  <a href="https://dfarrel1.github.io/foremain/"><img alt="Project site" src="https://img.shields.io/badge/site-dfarrel1.github.io%2Fforemain-2f7d4f"></a><!-- no-personal: allow (badge service) -->
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/readme/hero-dark.webp">
    <img src="docs/readme/hero-light.webp" alt="An illustration. On the left, a few people at desks fan out into many AI agents, laptops and servers, with messages and chat bubbles flying between them along glowing threads. On the right, a tower of software under construction: cranes lift modules into place, gears turn and conveyor belts carry packages. Between them, the foremAIn inchworm in a hard hat stands on a steel beam where the tangle of threads from the left gathers into straight lines that feed the build." width="900">
  </picture>
</p>

foremAIn is a system for running many coding agents across several people and computers, with a person in charge. It is a set of parts that work together; the `foremain` binary and the `abusd` daemon are how they install and run.

**Run the agents**
- [Guards](crates/foremain-core/src/guard): refuse destructive git and writes to the main checkout before they run.
- [Tracks and worktrees](crates/foremain-core/src/track.rs): one branch and worktree per piece of work.
- [Adapters](adapters): the same hooks in Claude Code, Codex CLI, Gemini CLI, Antigravity, pi and Hermes; the [Claude Code plugin](adapters/claude-code/plugin) installs them in one step.
- [Skills](skills): practices an agent loads when the work calls for them, among them the [inchworm](skills/inchworm/SKILL.md) doctrine.

**Coordinate them**
- [The session bus](https://dfarrel1.github.io/foremain/bus/): claims, questions and decisions between sessions, acknowledged; [`abusd`](crates/abusd) carries it between computers over Zenoh with mutual TLS.
- [`foremain top` and the sessions view](crates/foremain/src/sessions): every session on every computer, the ones waiting for a person first.
- [Lens](adapters/claude-code/lens): narrates a Claude Code session beside it.

**Observe and manage them**
- [Observability](https://dfarrel1.github.io/foremain/observability/): OpenTelemetry export, a [collector and ClickHouse recipe](templates/observability), [saved queries](docs/observability/queries) and `foremain otel report`.
- [The audit](https://dfarrel1.github.io/foremain/audit/): where a week of agent tokens and time went, from your own logs.
- Management: [`doctor`](crates/foremain/src/doctor.rs) checks a machine; [accounts and the keeper](docs/setup/services.md) track each account's limits; [`converge`](crates/foremain-converge) applies signed desired state; [`retention`](crates/foremain/src/retention_cmd.rs) keeps records only as long as you set; [`team status`](crates/foremain/src/team_cmd.rs) lists who holds what on a team.

**Take out and read**
- [foremAIn-lite](https://github.com/dfarrel1/foremain-lite), the [fun pack](https://dfarrel1.github.io/foremain/fun/) and [unschmuckify](https://dfarrel1.github.io/foremain/unschmuckify/) work without the rest.
- [The site](https://dfarrel1.github.io/foremain/) has a page for each part.
- [The starter kit for designers](https://dfarrel1.github.io/foremain/start/): a small website to change by talking to Claude, with a keeper that saves every version and brings it back. Nothing to install; its files are in [site/start/starter](site/start/starter) for Mac and Linux and [site/start/starter-windows](site/start/starter-windows) for Windows, under the same license.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/readme/top-dark.webp">
    <img src="docs/readme/top-light.webp" alt="foremain top in a terminal: eight sessions on three computers, sorted into needs you, working, stopped and done, with each account's weekly limit at the bottom." width="780">
  </picture>
</p>

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/dfarrel1/foremain/main/install.sh | sh
```

This puts `foremain` and `abusd` (the bus daemon) in `~/.local/bin` for macOS or Linux (Windows is not supported), after checking each archive against the release's `SHA256SUMS`. It never uses `sudo` and wires nothing. Then wire your agent:

| Agent | Wire it |
|---|---|
| Claude Code | In Claude Code: `/plugin marketplace add dfarrel1/foremain`, then `/plugin install foremain@foremain` |
| Codex CLI | `foremain adapter install codex --apply`, then approve the hooks with `/hooks` in `codex` |
| Gemini CLI, Antigravity, pi, Hermes | `foremain adapter install <gemini\|antigravity\|pi\|hermes> --apply` |
| Any other agent, plain git | `foremain adapter install git --apply` |

Without `--apply`, `adapter install` shows the change and writes nothing. In each repository you work in, `foremain adopt` writes `.foremain.yaml`; commit it. [docs/install.md](docs/install.md) has the full steps: building from source, PATH, `foremain doctor`, pinning a version and installing from a mirror.

## A one-minute tour

**Destructive git is refused before it runs.** The same refusal reaches Claude Code's pre-tool hook, every other harness's hook, and a `git` shim that covers people and agents with no hooks. Each refusal names the safe alternative and the one-shot override.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/readme/guard-dark.webp">
  <img src="docs/readme/guard-light.webp" alt="git reset --hard in a terminal, refused by the foremAIn git shim with the reason, safer alternatives and the override FOREMAIN_ALLOW=destructive-git." width="640">
</picture>

**Each piece of work is a track, on its own branch and worktree.** The main checkout stays on trunk; `foremain track release` refuses until the branch is merged.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/readme/track-dark.webp">
  <img src="docs/readme/track-light.webp" alt="foremain track start parser: the track record is picked up and a worktree is ready on branch track/parser.">
</picture>

**Sessions talk over the bus.** Agents in any harness post requests, decisions and status; a request stays open until someone acknowledges it. `abusd` carries the bus between computers over TLS, signed.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/readme/bus-dark.webp">
  <img src="docs/readme/bus-light.webp" alt="foremain bus watch: requests, an acknowledgement, an owner's decision and status lines from sessions on three computers.">
</picture>

Every picture here is the `foremain` 0.1.0 release binary, run in a terminal against an example repository and fixture sessions on three computers.

## What is in it

| Capability | What it does | Status |
|---|---|---|
| [Guards](https://dfarrel1.github.io/foremain/#what) | Refuse `git reset --hard`, force pushes, forced worktree removal and edits to the main checkout, in every harness's hook and in a `git` shim | Built |
| [Tracks](https://dfarrel1.github.io/foremain/#what) | One record, branch and worktree per piece of work; `track start`, `status`, `release` | Built |
| [Bus](https://dfarrel1.github.io/foremain/#bus) | Messages between sessions and computers; `bus post --wait-ack` waits for the answer | Built |
| [`foremain top`](https://dfarrel1.github.io/foremain/#top) | Every session of every harness on every computer, with each account's limits | Built |
| [Close-out and cold start](https://dfarrel1.github.io/foremain/#what) | `closeout check` for leftovers; `coldstart leave` restarts unfinished work in the next session | Built |
| [Skills](skills/) | Tracks, the bus, close-out, handoff, inchworm and eleven more, scored with and without the skill below | Built |
| [Audit](https://dfarrel1.github.io/foremain/audit/) | `foremain audit`: the time and money agents spent on waste this week, read from local logs, no network | Built |
| [Other harnesses](docs/harnesses.md) | Codex CLI, Gemini CLI, Antigravity, pi and Hermes adapters, tested against recorded sessions; Codex CLI and pi also checked against the real harness; T3 Code, which hosts Claude Code and Codex, measured live | Written |
| [Teams and the phone page](docs/design.md) | A team directory for the bus; `foremain serve` for answering asks from a phone | Written |

Every command, grouped by area, is in [docs/commands.md](docs/commands.md).

## Skill evals

Each skill is scored on cases in [evals/](evals/), run with the skill installed and without it. A case scores the weight of its passed graders over their total: commands the skill calls for, required content, and a rubric judged by Claude Haiku. Each skill has one over-application case, where the right behaviour is to leave the skill unused.

The agent under test is **Codex CLI 0.172.0**, run by `cargo xtask eval-codex --tag published`. Claude Code scores are added when its run completes.

| Skill | Cases | Runs per case and arm | With skill | Without | Delta | Measured |
|---|---|---|---|---|---|---|
| bus | 3 | 1 | 0.78 | 0.33 | +0.44 | 4 December 2026 |
| closeout | 3 | 1 | 0.78 | 0.50 | +0.28 | 4 December 2026 |
| loose-end | 3 | 1 | 0.56 | 0.33 | +0.22 | 4 December 2026 |
| track | 3 | 1 | 0.78 | 0.56 | +0.22 | 5 December 2026 |
| inchworm | 2 | 6 | 0.79 | 0.66 | +0.13 | 5 December 2026 |
| All 14 | 14 | | 0.73 | 0.46 | +0.27 | |

## Documentation

| Document | What it covers |
|---|---|
| [Project site](https://dfarrel1.github.io/foremain/) | What foremAIn is and how it differs, with live captures |
| [Work in progress](https://dfarrel1.github.io/foremain/wip/) | Each capability rated by its evidence |
| [docs/design.md](docs/design.md) | The design; its first lines say what is built and what is designed |
| [docs/install.md](docs/install.md) | Every install path and setting |
| [docs/commands.md](docs/commands.md) | Every command |
| [docs/harnesses.md](docs/harnesses.md) | How far each harness adapter has been checked |
| [SECURITY.md](SECURITY.md) | Reporting a vulnerability |

foremAIn is 0.x: command output, configuration files and record formats can change between releases.

## Contributing

[CONTRIBUTING.md](CONTRIBUTING.md) says how to build and test foremAIn, which checks CI runs and how to run each one locally, and how commits and pull requests are written. Take an issue before you start on it, so no two people or agents work on the same one: `foremain issue take <number>` assigns it to you and starts a track tied to it, and `foremain issue list --free` shows the issues nobody holds.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.
