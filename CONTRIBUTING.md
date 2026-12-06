# Contributing to foremAIn

foremAIn is a Rust workspace: the `foremain` command, the `abusd` bus daemon, and the libraries under `crates/`. A change reaches `main` through a pull request whose CI checks pass. This page says how to build and test it, which checks CI runs and how to run each one on your machine, and how commits and pull requests are written.

## Build and test

Install Rust with [rustup](https://rustup.rs). `rust-toolchain.toml` pins the toolchain version, its components (rustfmt, clippy) and the `wasm32-unknown-unknown` target; `rustup toolchain install` in the repository installs them. The tests need `git` on `PATH`, and the signature tests skip unless `ssh-keygen` and `gpg` are there too.

```bash
cargo build --workspace
cargo test --workspace --locked
```

The binaries land in `target/debug/foremain` and `target/debug/abusd`. `cargo run -p foremain -- <command>` runs the command from the tree without installing it.

## The checks CI runs

`.github/workflows/ci.yml` runs every check below on each pull request. Each one runs the same way on your machine; run the ones that cover what you changed before you push.

| Check | Run it with | When it matters |
|---|---|---|
| Formatting | `cargo fmt --all --check` | Every Rust change |
| Lints | `cargo clippy --workspace --all-targets -- -D warnings` | Every Rust change |
| Tests | `cargo test --workspace --locked` | Every change; CI also sets `FOREMAIN_REQUIRE_SIGNATURE_TESTS=1`, so a missing `ssh-keygen` or `gpg` fails instead of skipping |
| The committed lens module | `cargo xtask wasm-build`, commit `adapters/claude-code/lens/foremain.wasm` and its SHA-256 file, then `cargo xtask wasm-build --check` | Any change under `crates/foremain-core` |
| Source languages | `cargo xtask languages` | A file with an extension not yet listed in `docs/languages.md` |
| No personal material | `cargo run --quiet --locked -p foremain -- ci no-personal` | Every change; it fails on home paths, email addresses and host names that identify people |
| Agent configuration | `cargo run --quiet --locked -p foremain -- scan skills adapters templates` | Changes to `skills/`, `adapters/` or `templates/` |
| Command reference and doc links | `cargo xtask docs-check`; `cargo xtask docs-check --write` regenerates the tables in `docs/commands.md` | A changed command or help text, and any Markdown change |
| Schemas | `git archive origin/main schemas \| tar -x -C /tmp/schemas-base --strip-components=1`, then `cargo xtask schemas --check --base /tmp/schemas-base` (create the directory first; `cargo xtask schemas` rewrites `schemas/`) | A change to `schemas/` or to a type a schema is generated from |
| Dependencies | `cargo deny check advisories licenses bans sources` | A new or updated dependency |
| The pi extension | `tsc --noEmit --strict` on `adapters/pi/foremain.ts`, with the versions and flags in the `typescript` job | A change to `adapters/pi/foremain.ts` |

CI also fuzzes the guard parser for two minutes, runs the forge tests against a Forgejo container, runs the team scenarios across containers, and installs the release archives in clean containers. Those jobs need Docker; their steps in `ci.yml` show how to run them.

## Commits and pull requests

Take an issue before you start on it, so no two people or agents work on the same one. `foremain issue take <number>` assigns the issue to you, comments on it, and starts a track tied to it; when someone else holds it, the command names them and starts nothing. `foremain issue list --free` shows the issues nobody holds. Without foremAIn installed, check that the issue has no assignee, then assign it to yourself or comment that you are taking it.

Each commit message follows [Conventional Commits](https://www.conventionalcommits.org) with a scope, and its subject is 100 characters or fewer: `fix(top): ...`, `feat(abusd): ...`, `docs(commands): ...`. Sign off every commit with `git commit -s`; the sign-off certifies the [Developer Certificate of Origin](https://developercertificate.org). <!-- no-personal: allow (public specifications) -->

A pull request carries one change. A behavior change carries a test that fails without it. The description says what changed for a user and why, then how it was tested: the commands run and their result.

## Where the design lives

[docs/design.md](docs/design.md) is the design. Its first lines define the status words built, written and designed, and each section says which applies. A pull request that builds a designed part, or changes how a built one behaves, updates that section and its status word. [docs/commands.md](docs/commands.md) lists every command, and [SECURITY.md](SECURITY.md) says how to report a vulnerability privately.

Everyone who takes part follows the [code of conduct](CODE_OF_CONDUCT.md).
