# foremAIn

foremAIn runs coding agents on engineering work with a person in charge. It is one Rust binary, wired into the agent's harness through hooks. It refuses destructive git before it runs, puts each piece of work on its own branch and worktree, passes messages between sessions and computers, and shows every session in one view.

**Status: 0.x, so formats may change.** Command output, configuration files and record formats can change between releases.

| | |
|---|---|
| **Proven** | One operator, every day, on Claude Code: the guards, tracks, the bus, sessions and the tools below |
| **Experimental** | Teams; harnesses other than Claude Code (Codex CLI, Gemini CLI, Antigravity, pi, Hermes, plain git); the phone page |

Experimental means not in daily use yet: expect rough edges and changes. The table below says which parts are built and which are only written.

Work in progress: what is proven, and at what scale. [site/wip/index.html](site/wip/index.html) rates each capability by its evidence, as of 5 December 2026.

The project page is in [site/](site/index.html); it is served on GitHub Pages once the repository is public. The design is in [docs/design.md](docs/design.md); its first lines say what is built and what is designed.

What is in the binary today. Each row is built unless it says written (code and tests on fixture input, not yet measured against the real tool); how far each harness adapter has been checked is in [docs/harnesses.md](docs/harnesses.md).

| Area | Commands |
|---|---|
| Guards and hooks | `foremain hook --harness <h> <event>` for Claude Code (plugin), Codex CLI, Gemini CLI, Antigravity, pi and Hermes; `foremain adapter install\|uninstall\|status <harness>`; the git fallback (`foremain git-hook`, the `git` shim, `foremain run`) |
| Tracks | `foremain track start\|status\|stop\|pickup\|update\|release\|list\|commit\|lint\|whoami\|check-stale`; the binary also answers as `work` for the track verbs |
| Bus | `foremain bus post\|read\|tail\|ack\|cursor\|mcp\|...`, the `abusd` daemon |
| Sessions | `foremain top`, `lens`, `map`, `asks raise\|list\|answer\|dismiss`, `sessions scan\|open\|name\|publish\|keeper\|overwatch` |
| Tools | `foremain worktree reap`, `closeout check`, `next-id`, `coldstart leave\|check\|show\|clear`, `scratch sweep\|watch\|report`, `pr overlap`, `memory seed\|budget` |
| Audit | `foremain audit [--since 7d] [--json] [--explain]`: a receipt of the time and money agents spent on waste foremAIn removes, read from Claude Code, Codex and pi logs on this computer; read-only, no network (design 35) |
| Repo and CI | `foremain doctor`, `adopt`, `config get\|show\|migrate`, `ci no-personal\|track-lint\|instructions-size\|agent-refs` |
| Peripheral awareness (written) | `foremain peripheral fingerprint` (alias `foremain context`): what sessions on this machine start with (instructions, memory, skills, plugins, hooks, MCP servers, model, effort, harness versions), as JSON |
| Forge and convergence | `foremain forge status\|pr\|note`, `foremain converge`, `converge init\|status` |
| Phone page (written) | `foremain serve`, `serve pair\|revoke\|status\|service`; new asks notified by ntfy or Web Push |
| Team mode, first part (written) | `abusd` reads the team directory and applies a changed one without a restart |
| Release | `install.sh`, release archives built by cargo-dist with `SHA256SUMS`, the release workflow on `vX.Y.Z` tags, the Claude Code marketplace entry pinned to the tag |

Every other command prints "designed, not built" and exits 2. No release has been published yet; the release workflow has run end to end on a private test tag.

## Install

Each release carries archives for macOS (Apple silicon and Intel) and Linux (x86_64 and arm64, static). Windows is not built. No release has been published yet, so until the first one, install from source: start at **From source** below, then continue at step 2. You need `curl` (or `wget`) and `git` 2.25 or newer.

**1. Install the binaries.** This puts `foremain` and `abusd` (the bus daemon) in `~/.local/bin`:

```sh
curl -fsSL https://raw.githubusercontent.com/dfarrel1/foremain/main/install.sh | sh
```

The script checks each archive against the release's `SHA256SUMS` and stops on a mismatch. When the GitHub CLI (`gh`) is installed it also checks each archive's build attestation with `gh attestation verify`. It never uses `sudo`, never edits your shell startup files and wires no harness. Two settings, as environment variables before `sh`:

| Variable | Use |
|---|---|
| `FOREMAIN_VERSION=v0.1.0` | Install that release instead of the latest |
| `FOREMAIN_BASE_URL=<url>` | Download from a mirror or a local directory (`https://`, `http://` or `file://`) holding the archives and `SHA256SUMS` |

**From source.** You need a C compiler and linker (on Debian and Ubuntu: `sudo apt-get install build-essential`) and Rust from [rustup](https://rustup.rs); the clone's `rust-toolchain.toml` makes rustup fetch the pinned Rust 1.100.0 on the first build. While the repository is private, the clone needs a GitHub account with access to it (`gh auth login`, or an SSH key). This puts `foremain` and `abusd` in `~/.cargo/bin`, which rustup adds to your PATH, and takes a few minutes:

```sh
git clone https://github.com/dfarrel1/foremain.git
cd foremain
cargo install --path crates/foremain --locked
cargo install --path crates/abusd --locked
```

The binary answers as `work` for the track verbs when it is called by that name: `ln -s foremain ~/.cargo/bin/work` (or `~/.local/bin/work`).

**2. Put the install directory on your PATH** if it is not already: `~/.local/bin` for the script (it says when it is missing), `~/.cargo/bin` from source. Add the line to your shell's startup file and open a new shell:

```sh
export PATH="$HOME/.local/bin:$PATH"
```

**3. Check the install.** `foremain doctor` prints one line per check and a fix for each one that fails:

```sh
foremain --version
foremain doctor
```

**4. Wire foremAIn into your harness.** The install script prints the line for each harness it found on your PATH. Run `adapter install` inside the repository you work in (or pass `--user` for user-level config, where the harness has one). It shows the change and writes nothing until you add `--apply`. Install and sign in to the harness itself first; foremAIn does not install it.

| Harness | Command |
|---|---|
| Claude Code | From a release: in Claude Code, `/plugin marketplace add dfarrel1/foremain`, then `/plugin install foremain@foremain`. From source, before the first release (the marketplace entry names a release tag): start Claude Code with `claude --plugin-dir <path to your clone>` |
| Codex CLI | `foremain adapter install codex`, then the same with `--apply`. Then start `codex` and approve the hooks with `/hooks`; Codex runs a project's hooks only once you trust the project and its hooks |
| Gemini CLI, Antigravity, pi, Hermes | `foremain adapter install gemini` (or `antigravity`, `pi`, `hermes`), then with `--apply` |
| Any other agent, plain git | `foremain adapter install git`, then with `--apply` |

In the repository, `adapter install codex --apply` writes `.codex/hooks.json` and a managed block in `AGENTS.md`, and it installs the skills in `~/.agents/skills`. Commit the two repository files or ignore them as your project prefers. `foremain adapter status <harness>` (for example `foremain adapter status codex`) shows what is wired.

**5. Adopt each repository you work in.** `foremain adopt` writes `.foremain.yaml` (tracks, the bus and the main-checkout guards on) and adds `.foremain/worktrees/` to `.gitignore`; commit both. Without it, track worktrees show as untracked files in the repository. `foremain adopt --local` adds only the ignore line to `.git/info/exclude` and commits nothing.

```sh
foremain adopt
git add .foremain.yaml .gitignore && git commit -m "adopt foremAIn"
```

### Run the audit without installing

From the first release on, either of these prints the `foremain audit` receipt and leaves nothing installed (design 35.10):

```sh
npx foremain audit
curl -fsSL https://raw.githubusercontent.com/dfarrel1/foremain/main/install.sh | sh -s -- --audit
```

## Skill evals

Each skill is scored on cases in [evals/](evals/) (design 15.5), with the skill and without it. A case scores the weight of its passed graders over their total: commands the skill calls for, required content, and a rubric judged by Claude Haiku. Each skill has one over-application case where the right behaviour is to leave the skill unused; those count toward the score the same way.

| Skill | Cases | Codex CLI 0.172.0, with skill | Without | Delta |
|---|---|---|---|---|
| bus | 3 | 0.78 | 0.33 | +0.44 |
| closeout | 3 | 0.78 | 0.50 | +0.28 |
| loose-end | 3 | 0.56 | 0.33 | +0.22 |
| track | 3 | 0.78 | 0.56 | +0.22 |
| inchworm | 2 | 0.42 | 0.80 | -0.38 |
| All 14 | 14 | 0.68 | 0.48 | +0.20 |

Codex CLI: one run per case and arm, `cargo xtask eval-codex --tag published`, 4 December 2026; the three track cases 5 December 2026. Claude Code scores are added when its run completes.

## Contributing

Take an issue before you start on it, so no two people or agents work on the same one. `foremain issue take <number>` assigns it to you, comments on it, and starts a track tied to it; when someone else holds it, the command names them and starts nothing. `foremain issue list --free` shows the issues nobody holds. Open one pull request per change from the track's branch; the pull request that closes the issue releases it.

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.
