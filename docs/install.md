# Install

Each release carries archives for macOS (Apple silicon and Intel) and Linux (x86_64 and arm64, static). Windows is not supported: foremAIn is Unix-only, and a build for a non-Unix target stops with a compile error. You need `curl` (or `wget`) and `git` 2.25 or newer.

**1. Install the binaries.** This puts `foremain` and `abusd` (the bus daemon) in `~/.local/bin`:

```sh
curl -fsSL https://raw.githubusercontent.com/dfarrel1/foremain/main/install.sh | sh
```

The script checks each archive against the release's `SHA256SUMS` and stops on a mismatch. When the GitHub CLI (`gh`) is installed and logged in it also checks each archive's build attestation with `gh attestation verify`. It never uses `sudo`, never edits your shell startup files and wires no harness. Two settings, as environment variables before `sh`:

| Variable | Use |
|---|---|
| `FOREMAIN_VERSION=v0.1.0` | Install that release instead of the latest |
| `FOREMAIN_BASE_URL=<url>` | Download from a mirror or a local directory (`https://`, `http://` or `file://`) holding the archives and `SHA256SUMS` |

**From source.** You need a C compiler and linker (on Debian and Ubuntu: `sudo apt-get install build-essential`) and Rust from [rustup](https://rustup.rs); the clone's `rust-toolchain.toml` makes rustup fetch the pinned Rust 1.100.0 on the first build. This puts `foremain` and `abusd` in `~/.cargo/bin`, which rustup adds to your PATH, and takes a few minutes:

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
| Claude Code | From a release: in Claude Code, `/plugin marketplace add dfarrel1/foremain`, then `/plugin install foremain@foremain`. From a clone instead: start Claude Code with `claude --plugin-dir <path to your clone>` |
| Codex CLI | `foremain adapter install codex`, then the same with `--apply`. Then start `codex` and approve the hooks with `/hooks`; Codex runs a project's hooks only once you trust the project and its hooks |
| Gemini CLI, Antigravity, pi, Hermes | `foremain adapter install gemini` (or `antigravity`, `pi`, `hermes`), then with `--apply` |
| Any other agent, plain git | `foremain adapter install git`, then with `--apply` |

In the repository, `adapter install codex --apply` writes `.codex/hooks.json` and a managed block in `AGENTS.md`, and it installs the skills in `~/.agents/skills`. Commit the two repository files or ignore them as your project prefers. `foremain adapter status <harness>` (for example `foremain adapter status codex`) shows what is wired.

**5. Adopt each repository you work in.** `foremain adopt` writes `.foremain.yaml` (tracks, the bus and the main-checkout guards on) and adds `.foremain/worktrees/` to `.gitignore`; commit both. Without it, track worktrees show as untracked files in the repository. `foremain adopt --local` adds only the ignore line to `.git/info/exclude` and commits nothing.

```sh
foremain adopt
git add .foremain.yaml .gitignore && git commit -m "adopt foremAIn"
```

## Run the audit without installing

This prints the `foremain audit` receipt and leaves nothing installed ([design 35.10](design.md)):

```sh
curl -fsSL https://raw.githubusercontent.com/dfarrel1/foremain/main/install.sh | sh -s -- --audit
```
