# Changelog

## 0.1.0

The first release of foremAIn: one Rust binary (`foremain`, with the bus daemon `abusd`) that guards destructive
git before it runs, puts each piece of work on its own track (branch and worktree), carries messages between
sessions and computers on the bus, and shows every session in one view. It installs with `install.sh`, which checks
each archive against `SHA256SUMS`, or `cargo install --path crates/foremain --locked`; the Claude Code plugin
installs from this repository's marketplace at `v0.1.0`.

Proven: one operator running Claude Code day to day with the guards, tracks, bus, session view and skills.

Experimental, built but not yet proven in daily use:

- teams (more than one person on one bus and forge);
- the other harnesses: Codex CLI, Gemini CLI, Antigravity, pi and Hermes;
- the phone page (`foremain serve`).

Formats on disk and on the bus are versioned (`schemas/`), but in 0.x a version may change incompatibly between
releases; such a change is listed here.
