# work parity scenarios

`scenarios.json` records what today's `work` tool (Go, at the commit of its
source dated 2026-11-29, `ee8d5c2`) leaves behind for 37 scenarios: the setup
steps, the command, and afterwards every file under the watched paths byte for
byte, the paths it removed, its exit status, and where marked its standard
output, the commit message it wrote and `git status`. `tests/work_parity.rs`
replays each one through `foremain track` invoked as `work` and requires the
same result.

Recording conditions: a fresh `HOME`, `GIT_CONFIG_GLOBAL=/dev/null`, a `gh`
that always fails first on `PATH` (so nothing asks a hosting service), the
host name written as `host-a`, and the time each command used read back from
the timestamps it wrote.

The recorder is Go and lives outside this repository, which carries no Go
(`docs/languages.md`); its source is in the pull request that added this file.
